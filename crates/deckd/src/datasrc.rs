//! Data sources for own displays: a display names sources (a JSON or text document on the web or in a local
//! file) and fields in them; its SVG shows them as `{source.field}` placeholders.
//!
//! Deck Studio fetches a source only while something that shows it is rendered (the device page or the
//! editor preview), at most every `every` seconds, and keeps the last good value when a fetch fails.
//!
//! Safety, because displays are files from others: URLs may only contain `{setting.*}` placeholders (values
//! the user typed), never data of a source, so nothing read here can be sent anywhere. Local files are only
//! read from a path the user set. Values are XML-escaped before they go into the SVG.
//!
//! Local network: a display reaches devices in the user's own network (router, NAS, Home Assistant,
//! `localhost`) only if the user allowed it for that display (`Faces::local_allowed`). Otherwise the resolver
//! drops local addresses and URLs or redirects to a local IP are refused, so neither a host name that points
//! into the network nor a redirect from a public server gets around it.
//!
//! Three types read this computer instead of a document: `system` (load, sensors.rs), `media` (what is playing,
//! media.rs) and `game` (the running game, game.rs). By the first rule their values stay in the picture.

use std::collections::HashMap;
use std::io::Read;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use parking_lot::Mutex;
use serde_json::{Map, Value, json};

const MAX_BODY: u64 = 2 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);
const MIN_EVERY: u64 = 60;
const DEFAULT_EVERY: u64 = 300;
/// Local files: how often to look at the modification time.
const FILE_EVERY: u64 = 2;
/// `system`, `media`, `game`: cheap to read, and their values change every second.
const SENSOR_EVERY: u64 = 1;
/// A source nobody rendered for this long is not fetched any more.
const IDLE: Duration = Duration::from_secs(120);
/// ... and forgotten after this long.
const FORGET: Duration = Duration::from_secs(3600);

// ---------------------------------------------------------------------------------------------------------
// Field paths: `a.b`, `list[0]`, `list[-1]`, `list[key=Value]` (first element whose `key` is Value), and
// a trailing `#` for the length of a list or object.

#[derive(Debug, PartialEq)]
enum Step {
    Key(String),
    Index(i64),
    Find(String, String),
}

fn parse_path(p: &str) -> Option<(Vec<Step>, bool)> {
    let (p, len) = match p.trim().strip_suffix('#') {
        Some(r) => (r, true),
        None => (p.trim(), false),
    };
    let mut steps = Vec::new();
    let mut cur = String::new();
    let mut it = p.chars();
    while let Some(c) = it.next() {
        match c {
            '.' | '[' => {
                if !cur.is_empty() {
                    steps.push(Step::Key(std::mem::take(&mut cur)));
                }
                if c == '[' {
                    let mut inner = String::new();
                    loop {
                        match it.next()? {
                            ']' => break,
                            ch => inner.push(ch),
                        }
                    }
                    let inner = inner.trim();
                    steps.push(match inner.split_once('=') {
                        Some((k, v)) => {
                            let v = v.trim();
                            let v = v.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(v);
                            Step::Find(k.trim().to_string(), v.to_string())
                        }
                        None => Step::Index(inner.parse().ok()?),
                    });
                }
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        steps.push(Step::Key(cur));
    }
    Some((steps, len))
}

fn same(v: &Value, want: &str) -> bool {
    match v {
        Value::String(s) => s == want,
        Value::Number(_) | Value::Bool(_) => serde_json::from_str::<Value>(want).is_ok_and(|w| w == *v),
        _ => false,
    }
}

/// The value at `path` in `v` (None: not there or not a valid path).
pub fn lookup(v: &Value, path: &str) -> Option<Value> {
    let (steps, len) = parse_path(path)?;
    let mut cur = v;
    for s in &steps {
        cur = match s {
            Step::Key(k) => cur.get(k.as_str())?,
            Step::Index(i) => {
                let a = cur.as_array()?;
                let i = if *i < 0 { a.len().checked_sub(i.unsigned_abs() as usize)? } else { *i as usize };
                a.get(i)?
            }
            Step::Find(k, want) => cur.as_array()?.iter().find(|e| same(&e[k.as_str()], want))?,
        };
    }
    if len {
        Some(json!(cur.as_array().map(Vec::len).or_else(|| cur.as_object().map(Map::len))?))
    } else {
        Some(cur.clone())
    }
}

// ---------------------------------------------------------------------------------------------------------
// Formatting: `{x|1}` one decimal, `{x|k}` 1.2k / 3.4M / 5.6B, `{x|%}` times 100 with "%", `{x|.}` decimal
// point also in German (for SVG attributes). A choice by value instead of the number: `{x|sign:POS,NEG,ZERO}`,
// `{x|gt:N:A,B}` (A if x > N, else B), `{x|lt:N:A,B}`. `{x|path:WxH}`: a list of numbers as an SVG path in a
// W x H box. Anything else is the text shown while there is no value (default "–", or nothing for choices and
// paths; `{x|}` shows nothing). Parts can be combined: `{x|k|1|n/a}`.

fn compact(n: f64) -> (f64, &'static str) {
    let a = n.abs();
    if a >= 1e9 {
        (n / 1e9, "B")
    } else if a >= 1e6 {
        (n / 1e6, "M")
    } else if a >= 1e3 {
        (n / 1e3, "k")
    } else {
        (n, "")
    }
}

/// A choice by value (`sign:`, `gt:`, `lt:`).
enum Pick {
    Sign(Vec<String>),
    Gt(f64, String, String),
    Lt(f64, String, String),
}

fn parse_pick(p: &str) -> Option<Pick> {
    if let Some(r) = p.strip_prefix("sign:") {
        return Some(Pick::Sign(r.split(',').map(str::to_string).collect()));
    }
    let (gt, r) = match p.strip_prefix("gt:") {
        Some(r) => (true, r),
        None => (false, p.strip_prefix("lt:")?),
    };
    let (n, opts) = r.split_once(':')?;
    let n: f64 = n.trim().parse().ok().filter(|n: &f64| n.is_finite())?;
    let (a, b) = opts.split_once(',').unwrap_or((opts, ""));
    let (a, b) = (a.to_string(), b.to_string());
    Some(if gt { Pick::Gt(n, a, b) } else { Pick::Lt(n, a, b) })
}

impl Pick {
    fn choose(&self, n: f64) -> String {
        let o = |v: &[String], i: usize| v.get(i).cloned().unwrap_or_default();
        match self {
            Pick::Sign(v) if n > 0.0 => o(v, 0),
            Pick::Sign(v) if n < 0.0 => o(v, 1),
            Pick::Sign(v) => v.get(2).cloned().unwrap_or_else(|| o(v, 0)),
            Pick::Gt(t, a, b) => if n > *t { a } else { b }.clone(),
            Pick::Lt(t, a, b) => if n < *t { a } else { b }.clone(),
        }
    }
}

/// Short number for SVG attributes: decimal point, at most one decimal.
fn coord(f: f64) -> String {
    let s = format!("{:.1}", f);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

/// A list of numbers as an SVG path (`d`) in a w x h box: first value on the left, largest value at the top.
/// `null`s leave a gap in x, not in the line.
fn spark_path(v: &Value, w: f64, h: f64) -> Option<String> {
    let a = v.as_array()?;
    let pts: Vec<(usize, f64)> = a
        .iter()
        .enumerate()
        .filter_map(|(i, x)| Some((i, x.as_f64().or_else(|| x.as_str()?.trim().parse().ok())?)))
        .filter(|(_, x)| x.is_finite())
        .collect();
    let (lo, hi) = pts.iter().fold((f64::MAX, f64::MIN), |(lo, hi), (_, y)| (lo.min(*y), hi.max(*y)));
    let span = hi - lo;
    let y = |v: f64| if span > 0.0 { h - (v - lo) / span * h } else { h / 2.0 };
    match pts.as_slice() {
        [] => None,
        [(_, one)] => Some(format!("M0,{y} L{w},{y}", y = coord(y(*one)), w = coord(w))),
        _ => {
            let last = (a.len() - 1).max(1) as f64;
            let d: Vec<String> = pts
                .iter()
                .enumerate()
                .map(|(n, (i, v))| {
                    format!("{}{},{}", if n == 0 { "M" } else { "L" }, coord(*i as f64 / last * w), coord(y(*v)))
                })
                .collect();
            Some(d.join(" "))
        }
    }
}

/// `v` as text for the SVG (not yet escaped). `spec` is what follows the name, `|` included (`"|k|1"`, or ""
/// for none).
pub fn format(v: Option<&Value>, spec: &str, decimal_comma: bool) -> String {
    let (mut dec, mut k, mut pct, mut point, mut fallback, mut pick, mut path) =
        (None, false, false, false, None, None, None);
    for part in spec.split('|').skip(1) {
        match part {
            "k" => k = true,
            "%" => pct = true,
            "." => point = true,
            p if !p.is_empty() && p.len() <= 2 && p.bytes().all(|b| b.is_ascii_digit()) => dec = p.parse().ok(),
            p => {
                let wh = p.strip_prefix("path:").and_then(|r| r.split_once('x'));
                if let Some((w, h)) =
                    wh.and_then(|(w, h)| Some((w.trim().parse::<f64>().ok()?, h.trim().parse::<f64>().ok()?)))
                {
                    path = Some((w, h));
                } else if let Some(pk) = parse_pick(p) {
                    pick = Some(pk);
                } else {
                    fallback = Some(p);
                }
            }
        }
    }
    let shaped = pick.is_some() || path.is_some();
    let numeric = dec.is_some() || k || pct || pick.is_some();
    let v = match v {
        None | Some(Value::Null) => return fallback.unwrap_or(if shaped { "" } else { "–" }).to_string(),
        Some(v) => v,
    };
    if let Some((w, h)) = path {
        return spark_path(v, w, h).unwrap_or_else(|| fallback.unwrap_or("").to_string());
    }
    let num = match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) if numeric => s.trim().parse::<f64>().ok(),
        _ => None,
    };
    if let Some(pk) = &pick {
        return num.map_or_else(|| fallback.unwrap_or("").to_string(), |n| pk.choose(n));
    }
    let Some(mut n) = num else {
        return match v {
            Value::String(s) => s.clone(),
            Value::Array(_) | Value::Object(_) => v.to_string().chars().take(200).collect(),
            other => other.to_string(),
        };
    };
    if pct {
        n *= 100.0;
    }
    let suffix = if k {
        let (m, s) = compact(n);
        n = m;
        s
    } else {
        ""
    };
    let mut s = match dec {
        // round half away from zero (12.5 -> 13), format! alone rounds half to even
        Some(d) => format!("{:.d$}", (n * 10f64.powi(d as i32)).round() / 10f64.powi(d as i32)),
        None if k => format!("{n:.1}").trim_end_matches('0').trim_end_matches('.').to_string(),
        None => match v {
            Value::Number(raw) if !pct => raw.to_string(),
            _ => format!("{}", (n * 1e6).round() / 1e6),
        },
    };
    if decimal_comma && !point {
        s = s.replace('.', ",");
    }
    s + suffix + if pct { "%" } else { "" }
}

/// For text in SVG text nodes and attributes.
pub fn xml_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            c => o.push(c),
        }
    }
    o
}

// ---------------------------------------------------------------------------------------------------------
// Source definitions

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    HttpJson,
    HttpText,
    FileJson,
    FileText,
    System,
    Media,
    Game,
}

impl Kind {
    fn parse(s: &str) -> Option<Kind> {
        Some(match s {
            "http-json" => Kind::HttpJson,
            "http-text" => Kind::HttpText,
            "file-json" => Kind::FileJson,
            "file-text" => Kind::FileText,
            "system" => Kind::System,
            "media" => Kind::Media,
            "game" => Kind::Game,
            _ => return None,
        })
    }

    fn is_file(self) -> bool {
        matches!(self, Kind::FileJson | Kind::FileText)
    }

    fn is_http(self) -> bool {
        matches!(self, Kind::HttpJson | Kind::HttpText)
    }

    /// Reads this computer; the type's name.
    fn sensor(self) -> Option<&'static str> {
        match self {
            Kind::System => Some("system"),
            Kind::Media => Some("media"),
            Kind::Game => Some("game"),
            _ => None,
        }
    }

    fn is_json(self) -> bool {
        matches!(self, Kind::HttpJson | Kind::FileJson)
    }
}

#[derive(Debug, Clone)]
pub struct SourceDef {
    pub id: String,
    pub kind: Kind,
    /// URL (http-*), path (file-*, only `{setting.x}`) or program (game, "" = find it), placeholders not yet
    /// filled in
    target: String,
    every: u64,
    /// placeholder name -> field path (none for a sensor: all its values under their own names)
    fields: Vec<(String, String)>,
    /// http-*: request headers, values with `{setting.…}` placeholders not yet filled in
    headers: Vec<(String, String)>,
}

/// Request headers, name and value.
type Headers = Vec<(String, String)>;

/// Headers a display may not set: they belong to the connection or would carry this computer's data.
const BLOCKED_HEADERS: [&str; 7] =
    ["host", "cookie", "content-length", "connection", "transfer-encoding", "user-agent", "proxy-authorization"];

pub fn is_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 40 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

impl SourceDef {
    /// From a display's description: `{"id","type","url"|"path","every","fields":{name: path}}`.
    pub fn parse(v: &Value) -> Result<SourceDef, String> {
        let id = v["id"].as_str().unwrap_or("").to_string();
        if !is_name(&id) || id == "setting" {
            return Err(i18n::trf!("Ungültige Quellen-ID „{}“", id));
        }
        let ty = v["type"].as_str().unwrap_or("http-json");
        let kind = Kind::parse(ty).ok_or_else(|| i18n::trf!("{}: unbekannter Typ „{}“", id, ty))?;
        let from = match kind {
            Kind::HttpJson | Kind::HttpText => "url",
            Kind::FileJson | Kind::FileText => "path",
            Kind::System | Kind::Media | Kind::Game => "exe",
        };
        let target = v[from].as_str().unwrap_or("").trim().to_string();
        if target.is_empty() && kind.sensor().is_none() {
            return Err(i18n::trf!("{}: {} fehlt", id, from));
        }
        let (default, min) = match kind {
            Kind::HttpJson | Kind::HttpText => (DEFAULT_EVERY, MIN_EVERY),
            Kind::FileJson | Kind::FileText => (FILE_EVERY, 1),
            Kind::System | Kind::Media | Kind::Game => (SENSOR_EVERY, 1),
        };
        let every = v["every"].as_u64().unwrap_or(default).max(min);
        let mut fields = Vec::new();
        for (name, path) in v["fields"].as_object().into_iter().flatten() {
            let path = path.as_str().unwrap_or("");
            if !is_name(name) || name.starts_with('@') || parse_path(path).is_none() {
                return Err(i18n::trf!("{}: ungültiges Feld „{}“", id, name));
            }
            fields.push((name.clone(), path.to_string()));
        }
        let mut headers = Vec::new();
        if let Some(h) = v.get("headers").filter(|h| !h.is_null()) {
            let h = h.as_object().ok_or_else(|| i18n::trf!("{}: headers muss ein Objekt sein", id))?;
            if !kind.is_http() && !h.is_empty() {
                return Err(i18n::trf!("{}: headers gibt es nur bei http-*", id));
            }
            for (name, val) in h {
                let ok = !name.is_empty()
                    && name.len() <= 64
                    && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    && !BLOCKED_HEADERS.contains(&name.to_ascii_lowercase().as_str());
                let val = val.as_str().filter(|v| v.len() <= 2000);
                match val {
                    Some(val) if ok => headers.push((name.clone(), val.to_string())),
                    _ => return Err(i18n::trf!("{}: Header „{}“ nicht erlaubt", id, name)),
                }
            }
        }
        Ok(SourceDef { id, kind, target, every, fields, headers })
    }

    /// For `file-*`: the setting that holds the path (`{setting.x}` -> `x`).
    pub fn file_setting(&self) -> Option<&str> {
        self.kind.is_file().then(|| self.target.strip_prefix("{setting.")?.strip_suffix('}')).flatten()
    }

    /// For a source that reads this computer: `system`, `media` or `game`.
    pub fn sensor(&self) -> Option<&'static str> {
        self.kind.sensor()
    }

    /// For `http-*`: the host part of the URL as written (it may contain `{setting.…}`).
    pub fn host(&self) -> Option<&str> {
        let rest = self.target.split_once("://")?.1;
        let host = rest.split(['/', '?', '#']).next()?;
        Some(host.rsplit_once('@').map_or(host, |(_, h)| h)).filter(|h| !h.is_empty() && self.kind.is_http())
    }

    /// The URL or path with the settings filled in.
    fn resolve(&self, settings: &Map<String, Value>) -> Result<String, String> {
        let setting = |name: &str| setting_text(settings, name);
        if self.kind.sensor().is_some() {
            // an empty setting is fine: the game is found without it
            return Ok(fill_settings(&self.target, settings, false).unwrap_or_default());
        }
        if self.kind.is_file() {
            // the whole path must be one setting: a display can not pick files on its own
            let name = self
                .target
                .strip_prefix("{setting.")
                .and_then(|r| r.strip_suffix('}'))
                .filter(|n| is_name(n))
                .ok_or_else(|| i18n::trf!("{}: path muss genau {setting.…} sein", self.id))?;
            let p = setting(name)?;
            if p.trim().is_empty() {
                return Err(i18n::trf!("Einstellung „{}“ ist leer", name));
            }
            if !std::path::Path::new(&p).is_absolute() {
                return Err(i18n::trf!("{}: Pfad muss absolut sein", self.id));
            }
            return Ok(p);
        }
        let url = fill_settings(&self.target, settings, true)?;
        if url.contains('{') || url.contains('}') {
            return Err(i18n::trf!("{}: in URLs sind nur {setting.…}-Platzhalter erlaubt", self.id));
        }
        let u = url::Url::parse(&url).map_err(|e| i18n::trf!("{}: URL ungültig ({})", self.id, e))?;
        if !matches!(u.scheme(), "http" | "https") {
            return Err(i18n::trf!("{}: nur http(s)-URLs", self.id));
        }
        Ok(url)
    }

    /// The headers with the settings filled in.
    fn resolve_headers(&self, settings: &Map<String, Value>) -> Result<Vec<(String, String)>, String> {
        self.headers
            .iter()
            .map(|(n, v)| {
                let v = fill_settings(v, settings, false)?;
                if v.contains(['{', '}']) {
                    return Err(i18n::trf!("{}: in Headern sind nur {setting.…}-Platzhalter erlaubt", self.id));
                }
                if v.contains(['\r', '\n']) {
                    return Err(i18n::trf!("{}: Header „{}“ enthält einen Zeilenumbruch", self.id, n));
                }
                Ok((n.clone(), v))
            })
            .collect()
    }

    /// URL or path, headers, and the cache key: sources that would fetch the same thing share one entry
    /// (`local`: may reach the local network; a display without that permission never shares an entry with one
    /// that has it).
    fn resolve_all(&self, settings: &Map<String, Value>, local: bool) -> Result<(String, Headers, String), String> {
        let target = self.resolve(settings)?;
        let headers = self.resolve_headers(settings)?;
        let net = if local && self.kind.is_http() { "|lan" } else { "" };
        let key = if headers.is_empty() {
            format!("{:?}{net}|{target}", self.kind)
        } else {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            headers.hash(&mut h);
            format!("{:?}{net}|{target}|{:016x}", self.kind, h.finish())
        };
        Ok((target, headers, key))
    }
}

fn setting_text(settings: &Map<String, Value>, name: &str) -> Result<String, String> {
    match settings.get(name) {
        Some(Value::String(s)) => Ok(s.clone()),
        Some(Value::Null) | None => Err(i18n::trf!("Einstellung „{}“ ist leer", name)),
        Some(v) => Ok(v.to_string()),
    }
}

/// `{setting.x}` in `text` replaced by the values (percent-encoded for URLs).
fn fill_settings(text: &str, settings: &Map<String, Value>, encode: bool) -> Result<String, String> {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"\{setting\.([A-Za-z0-9_-]+)\}").expect("regex"));
    let mut err = None;
    let out = re.replace_all(text, |c: &regex::Captures| match setting_text(settings, &c[1]) {
        Ok(v) if encode => percent_encoding::utf8_percent_encode(&v, percent_encoding::NON_ALPHANUMERIC).to_string(),
        Ok(v) => v,
        Err(e) => {
            err.get_or_insert(e);
            String::new()
        }
    });
    match err {
        Some(e) => Err(e),
        None => Ok(out.into_owned()),
    }
}

/// A URL without query, user and password, for logs and the editor (a key or token may be in there).
fn redact(target: &str) -> String {
    match url::Url::parse(target) {
        Ok(u) if u.has_host() => {
            let port = u.port().map(|p| format!(":{p}")).unwrap_or_default();
            format!("{}://{}{port}{}", u.scheme(), u.host_str().unwrap_or(""), u.path())
        }
        _ => target.to_string(),
    }
}

/// The source definitions in a list (invalid ones are reported in the second part).
pub fn parse_sources(v: &Value) -> (Vec<SourceDef>, Vec<String>) {
    let mut ok = Vec::new();
    let mut bad = Vec::new();
    for s in v.as_array().into_iter().flatten() {
        match SourceDef::parse(s) {
            Ok(d) if ok.iter().any(|o: &SourceDef| o.id == d.id) => bad.push(i18n::trf!("Quelle „{}“ doppelt", d.id)),
            Ok(d) => ok.push(d),
            Err(e) => bad.push(e),
        }
    }
    (ok, bad)
}

// ---------------------------------------------------------------------------------------------------------
// Fetching and cache

struct Entry {
    kind: Kind,
    target: String,
    headers: Vec<(String, String)>,
    every: u64,
    data: Option<Value>,
    /// when `data` was fetched
    at: Option<SystemTime>,
    error: Option<String>,
    next: Instant,
    fails: u32,
    busy: bool,
    wanted: Instant,
    /// file sources: modification time of what `data` was read from
    mtime: Option<SystemTime>,
    /// may reach the local network
    local: bool,
}

pub struct Hub {
    map: Mutex<HashMap<String, Entry>>,
    version: AtomicU64,
}

// ---------------------------------------------------------------------------------------------------------
// Local network

/// An address that is not on the internet: loopback, private networks, link-local, carrier-grade NAT (used by
/// Tailscale and the like), unspecified, broadcast and reserved ranges.
pub fn is_local_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            v.is_loopback()
                || v.is_private()
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_broadcast()
                || o[0] == 0
                || (o[0] == 100 && (o[1] & 0xc0) == 64)
                || o[0] >= 240
        }
        IpAddr::V6(v) => {
            if let Some(v4) = v.to_ipv4_mapped() {
                return is_local_ip(IpAddr::V4(v4));
            }
            let s0 = v.segments()[0];
            v.is_loopback() || v.is_unspecified() || (s0 & 0xfe00) == 0xfc00 || (s0 & 0xffc0) == 0xfe80
        }
    }
}

/// The host of a URL without port and brackets.
fn bare_host(host: &str) -> &str {
    if let Some(r) = host.strip_prefix('[') {
        return r.split(']').next().unwrap_or(r);
    }
    match host.rsplit_once(':') {
        Some((h, port)) if port.chars().all(|c| c.is_ascii_digit()) => h,
        _ => host,
    }
}

/// A host as written in a display (`SourceDef::host`) that is surely in the local network: a local IP, or a
/// name like `localhost`, `nas`, `pi.local`, `router.lan`, `ha.home.arpa`. Hosts with `{setting.…}` are not
/// known yet (the fetch decides).
pub fn is_local_host(host: &str) -> bool {
    let h = bare_host(host).trim_end_matches('.').to_ascii_lowercase();
    if h.is_empty() || h.contains(['{', '}']) {
        return false;
    }
    if let Ok(ip) = h.parse::<IpAddr>() {
        return is_local_ip(ip);
    }
    !h.contains('.')
        || [".localhost", ".local", ".lan", ".home.arpa", ".internal", ".intranet", ".home"]
            .iter()
            .any(|s| h.ends_with(s))
}

/// The error a blocked connection carries, found again in `fetch` for a clear message.
#[derive(Debug)]
struct LocalBlocked;

impl std::fmt::Display for LocalBlocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("local address")
    }
}

impl std::error::Error for LocalBlocked {}

fn local_blocked_msg() -> String {
    i18n::tr("Lokale Adresse – für diese Anzeige nicht freigegeben").into()
}

/// DNS for displays without the permission: only internet addresses come back.
struct PublicOnly;

impl reqwest::dns::Resolve for PublicOnly {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let found: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            let public: Vec<SocketAddr> = found.iter().copied().filter(|a| !is_local_ip(a.ip())).collect();
            if public.is_empty() && !found.is_empty() {
                return Err(Box::new(LocalBlocked) as Box<dyn std::error::Error + Send + Sync>);
            }
            Ok(Box::new(public.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// A URL with a local IP literal (those skip the resolver).
fn local_literal(u: &url::Url) -> bool {
    match u.host() {
        Some(url::Host::Ipv4(ip)) => is_local_ip(IpAddr::V4(ip)),
        Some(url::Host::Ipv6(ip)) => is_local_ip(IpAddr::V6(ip)),
        _ => false,
    }
}

fn client(local: bool) -> &'static reqwest::blocking::Client {
    static LAN: OnceLock<reqwest::blocking::Client> = OnceLock::new();
    static WAN: OnceLock<reqwest::blocking::Client> = OnceLock::new();
    let build = |local: bool| {
        let b = reqwest::blocking::Client::builder()
            .user_agent(concat!("DeckStudio/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(TIMEOUT)
            .timeout(TIMEOUT);
        let b = if local {
            b.redirect(reqwest::redirect::Policy::limited(5))
        } else {
            b.dns_resolver(std::sync::Arc::new(PublicOnly)).redirect(reqwest::redirect::Policy::custom(|a| {
                if a.previous().len() >= 5 {
                    a.error("too many redirects")
                } else if local_literal(a.url()) {
                    a.error(LocalBlocked)
                } else {
                    a.follow()
                }
            }))
        };
        b.build().expect("http client")
    };
    if local { LAN.get_or_init(|| build(true)) } else { WAN.get_or_init(|| build(false)) }
}

/// Did a request fail because it would have reached the local network?
fn is_blocked(e: &reqwest::Error) -> bool {
    let mut src: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(x) = src {
        if x.is::<LocalBlocked>() {
            return true;
        }
        src = x.source();
    }
    false
}

fn read_limited(r: impl Read) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    r.take(MAX_BODY + 1).read_to_end(&mut buf).map_err(|e| e.to_string())?;
    if buf.len() as u64 > MAX_BODY {
        return Err(i18n::tr("Antwort größer als 2 MB").into());
    }
    Ok(buf)
}

fn decode(kind: Kind, body: &[u8]) -> Result<Value, String> {
    if kind.is_json() {
        let body = body.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(body);
        serde_json::from_slice(body).map_err(|e| i18n::trf!("kein JSON ({})", e))
    } else {
        let t = String::from_utf8_lossy(body);
        let t = t.trim_start_matches('\u{feff}').trim();
        Ok(json!({"text": t, "lines": t.lines().map(str::trim_end).collect::<Vec<_>>()}))
    }
}

/// Ok(None): file unchanged since `mtime`.
fn fetch(
    kind: Kind,
    target: &str,
    headers: &[(String, String)],
    mtime: Option<SystemTime>,
    local: bool,
) -> Result<Option<(Value, Option<SystemTime>)>, String> {
    match kind {
        Kind::System => return Ok(Some((crate::sensors::read(), None))),
        Kind::Media => return crate::media::read().map(|v| Some((v, None))),
        Kind::Game => return Ok(Some((crate::game::read(target), None))),
        _ => {}
    }
    if kind.is_file() {
        let meta = std::fs::metadata(target).map_err(|e| i18n::trf!("Datei nicht lesbar ({})", e))?;
        let m = meta.modified().ok();
        if m.is_some() && m == mtime {
            return Ok(None);
        }
        let f = std::fs::File::open(target).map_err(|e| i18n::trf!("Datei nicht lesbar ({})", e))?;
        return Ok(Some((decode(kind, &read_limited(f)?)?, m)));
    }
    if !local && url::Url::parse(target).is_ok_and(|u| local_literal(&u)) {
        return Err(local_blocked_msg());
    }
    let mut req = client(local).get(target);
    for (n, v) in headers {
        req = req.header(n.as_str(), v.as_str());
    }
    let r = req.send().map_err(|e| {
        if is_blocked(&e) {
            local_blocked_msg()
        } else if e.is_timeout() {
            i18n::tr("Zeitüberschreitung").to_string()
        } else {
            i18n::trf!("nicht erreichbar ({})", e.without_url())
        }
    })?;
    if !r.status().is_success() {
        return Err(format!("HTTP {}", r.status().as_u16()));
    }
    Ok(Some((decode(kind, &read_limited(r)?)?, None)))
}

fn age_minutes(at: SystemTime) -> u64 {
    SystemTime::now().duration_since(at).map_or(0, |d| d.as_secs() / 60)
}

impl Hub {
    pub fn new() -> Arc<Hub> {
        Arc::new(Hub { map: Mutex::new(HashMap::new()), version: AtomicU64::new(0) })
    }

    /// Changes whenever a source got new data or a new error: time to render again.
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Relaxed)
    }

    pub fn start(self: &Arc<Self>) {
        let hub = self.clone();
        crate::studio::spawn("datasrc", move || {
            loop {
                std::thread::sleep(Duration::from_secs(1));
                for key in hub.due() {
                    let h = hub.clone();
                    crate::studio::spawn("datasrc-fetch", move || h.fetch_key(&key));
                }
            }
        });
    }

    /// Keys to fetch now (marked busy).
    fn due(&self) -> Vec<String> {
        let now = Instant::now();
        let mut m = self.map.lock();
        m.retain(|_, e| now.duration_since(e.wanted) < FORGET || e.busy);
        m.iter_mut()
            .filter(|(_, e)| !e.busy && e.next <= now && now.duration_since(e.wanted) < IDLE)
            .map(|(k, e)| {
                e.busy = true;
                k.clone()
            })
            .collect()
    }

    fn fetch_key(&self, key: &str) {
        let Some((kind, target, headers, mtime, local)) =
            self.map.lock().get(key).map(|e| (e.kind, e.target.clone(), e.headers.clone(), e.mtime, e.local))
        else {
            return;
        };
        let start = Instant::now();
        let res = fetch(kind, &target, &headers, mtime, local);
        let mut m = self.map.lock();
        let Some(e) = m.get_mut(key) else { return };
        e.busy = false;
        let changed = match res {
            Ok(got) => {
                e.fails = 0;
                // a little early, so that `every` 1 meets each tick of `start` and not every other one
                e.next = start + Duration::from_millis(e.every * 1000 - 200);
                let had_error = e.error.take().is_some();
                match got {
                    Some((data, mt)) => {
                        e.mtime = mt;
                        e.at = Some(SystemTime::now());
                        let new = e.data.as_ref() != Some(&data);
                        e.data = Some(data);
                        new || had_error
                    }
                    None => had_error,
                }
            }
            Err(err) => {
                e.fails += 1;
                let wait = e.every * (1u64 << e.fails.min(3));
                e.next = Instant::now() + Duration::from_secs(wait);
                if e.error.as_deref() != Some(&err) {
                    tracing::warn!("data source {}: {err}", redact(&target));
                    e.error = Some(err);
                    true
                } else {
                    false
                }
            }
        };
        if changed {
            self.version.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// The placeholder values of these sources: `id.field`, plus `id.@ok` (1/0), `id.@age` (minutes since
    /// the data was fetched) and `id.@error`. Keeps the sources fetched while it is called. `local`: the display
    /// may reach the local network.
    pub fn values(&self, defs: &[SourceDef], settings: &Map<String, Value>, local: bool) -> HashMap<String, Value> {
        let mut out = HashMap::new();
        let now = Instant::now();
        let mut m = self.map.lock();
        for d in defs {
            let (target, headers, key) = match d.resolve_all(settings, local) {
                Ok(t) => t,
                Err(e) => {
                    out.insert(format!("{}.@ok", d.id), json!(0));
                    out.insert(format!("{}.@error", d.id), json!(e));
                    continue;
                }
            };
            let e = m.entry(key).or_insert_with(|| Entry {
                kind: d.kind,
                target,
                headers,
                every: d.every,
                data: None,
                at: None,
                error: None,
                next: now,
                fails: 0,
                busy: false,
                wanted: now,
                mtime: None,
                local,
            });
            e.wanted = now;
            // two displays with the same source: the shorter interval wins
            e.every = e.every.min(d.every);
            if let Some(data) = &e.data {
                if d.fields.is_empty() && d.kind.sensor().is_some() {
                    for (name, v) in data.as_object().into_iter().flatten() {
                        out.insert(format!("{}.{name}", d.id), v.clone());
                    }
                }
                for (name, path) in &d.fields {
                    if let Some(v) = lookup(data, path) {
                        out.insert(format!("{}.{name}", d.id), v);
                    }
                }
            }
            if let Some(at) = e.at {
                out.insert(format!("{}.@age", d.id), json!(age_minutes(at)));
            }
            out.insert(format!("{}.@ok", d.id), json!(u8::from(e.data.is_some() && e.error.is_none())));
            if let Some(err) = &e.error {
                out.insert(format!("{}.@error", d.id), json!(err));
            }
        }
        out
    }

    /// For the editor: the state of these sources with these settings, in their order. Does not keep them
    /// fetched (rendering does).
    pub fn status_of(&self, defs: &[SourceDef], settings: &Map<String, Value>, local: bool) -> Vec<Value> {
        let m = self.map.lock();
        defs.iter()
            .map(|d| {
                let host = d.host();
                let base = json!({"id": d.id, "host": host, "file": d.kind.is_file(), "sensor": d.kind.sensor(),
                    "local": host.is_some_and(is_local_host)});
                let e = d.resolve_all(settings, local).map(|(_, _, key)| m.get(&key));
                let mut v = base;
                match e {
                    Err(err) => v["error"] = json!(err),
                    Ok(None) => v["busy"] = json!(true),
                    Ok(Some(e)) => {
                        v["ok"] = json!(e.data.is_some() && e.error.is_none());
                        v["age"] = json!(e.at.map(age_minutes));
                        v["error"] = json!(e.error);
                        v["busy"] = json!(e.busy || e.data.is_none() && e.error.is_none());
                    }
                }
                v
            })
            .collect()
    }

    /// "Jetzt abrufen": fetch these sources on the next tick, whatever their interval says.
    pub fn refresh(&self, defs: &[SourceDef], settings: &Map<String, Value>, local: bool) {
        let now = Instant::now();
        let mut m = self.map.lock();
        for d in defs {
            if let Some(e) = d.resolve_all(settings, local).ok().and_then(|(_, _, key)| m.get_mut(&key)) {
                e.next = now;
                e.fails = 0;
                e.wanted = now;
                e.mtime = None;
            }
        }
    }

    /// For the editor: every known source with its state.
    pub fn status(&self) -> Value {
        let m = self.map.lock();
        let mut list: Vec<Value> = m
            .values()
            .map(|e| {
                json!({
                    "target": e.kind.sensor().map_or_else(|| redact(&e.target), str::to_string),
                    "ok": e.data.is_some() && e.error.is_none(),
                    "age": e.at.map(age_minutes),
                    "error": e.error,
                    "busy": e.busy,
                    "every": e.every,
                })
            })
            .collect();
        list.sort_by(|a, b| a["target"].as_str().cmp(&b["target"].as_str()));
        Value::Array(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ninja() -> Value {
        json!({"lines": [
            {"currencyTypeName": "Mirror of Kalandra", "chaosEquivalent": 81234.5},
            {"currencyTypeName": "Divine Orb", "chaosEquivalent": 172.53, "receive": {"value": 171}},
            {"currencyTypeName": "Exalted Orb", "chaosEquivalent": 14.2},
        ], "currencyDetails": [{"id": 1, "name": "Divine Orb"}]})
    }

    #[test]
    fn paths() {
        let d = ninja();
        assert_eq!(lookup(&d, "lines[currencyTypeName=Divine Orb].chaosEquivalent"), Some(json!(172.53)));
        assert_eq!(lookup(&d, r#"lines[currencyTypeName="Exalted Orb"].chaosEquivalent"#), Some(json!(14.2)));
        assert_eq!(lookup(&d, "lines[currencyTypeName=Divine Orb].receive.value"), Some(json!(171)));
        assert_eq!(lookup(&d, "lines[0].currencyTypeName"), Some(json!("Mirror of Kalandra")));
        assert_eq!(lookup(&d, "lines[-1].chaosEquivalent"), Some(json!(14.2)));
        assert_eq!(lookup(&d, "currencyDetails[id=1].name"), Some(json!("Divine Orb")));
        assert_eq!(lookup(&d, "lines#"), Some(json!(3)));
        assert_eq!(lookup(&d, "lines[currencyTypeName=Chaos Orb].chaosEquivalent"), None);
        assert_eq!(lookup(&d, "lines[7]"), None);
        assert_eq!(lookup(&d, "lines[-4]"), None);
        assert_eq!(lookup(&d, "lines[x"), None);
    }

    #[test]
    fn formats() {
        let f = |v: Value, spec: &str| format(Some(&v), spec, false);
        assert_eq!(f(json!(172.53), ""), "172.53");
        assert_eq!(f(json!(172.53), "|0"), "173");
        assert_eq!(format(Some(&json!(172.53)), "|1", true), "172,5");
        assert_eq!(f(json!(81234.5), "|k"), "81.2k");
        assert_eq!(f(json!(2_000_000), "|k"), "2M");
        assert_eq!(f(json!(0.256), "|%"), "25.6%");
        assert_eq!(f(json!(0.256), "|%|0"), "26%");
        assert_eq!(f(json!("12.5"), "|0"), "13");
        assert_eq!(f(json!("Settlers"), "|0"), "Settlers");
        assert_eq!(f(json!(true), ""), "true");
        assert_eq!(format(None, "", false), "–");
        assert_eq!(format(None, "|0|n/a", false), "n/a");
        assert_eq!(format(None, "|", false), "");
        assert_eq!(xml_escape(r#"<b a="1">&'"#), "&lt;b a=&quot;1&quot;&gt;&amp;&apos;");
    }

    #[test]
    fn sensors_need_no_target_and_give_all_values() {
        let hub = Hub::new();
        let game = SourceDef::parse(&json!({"id": "g", "type": "game", "exe": "{setting.exe}"})).unwrap();
        assert_eq!((game.every, game.host()), (SENSOR_EVERY, None));
        // the setting is empty: found without it
        assert_eq!(game.resolve(&Map::new()).unwrap(), "");
        let set: Map<String, Value> = [("exe".to_string(), json!("no-such-program.exe"))].into_iter().collect();
        assert_eq!(game.resolve(&set).unwrap(), "no-such-program.exe");
        let few = SourceDef::parse(&json!({"id": "f", "type": "game", "exe": "no-such-program.exe",
            "fields": {"on": "running"}}))
        .unwrap();
        let defs = [game, few];
        hub.values(&defs, &set, false);
        for k in hub.due() {
            hub.fetch_key(&k);
        }
        let v = hub.values(&defs, &set, false);
        assert_eq!(v.get("g.running"), Some(&json!(0)));
        assert_eq!((v.get("f.on"), v.get("f.running")), (Some(&json!(0)), None));
        assert_eq!(v.get("g.@ok"), Some(&json!(1)));
        assert!(SourceDef::parse(&json!({"id": "m", "type": "media", "headers": {"X-A": "1"}})).is_err());
    }

    #[test]
    fn urls_only_take_settings() {
        let src = |url: &str| SourceDef::parse(&json!({"id": "poe", "url": url})).unwrap();
        let mut set = Map::new();
        set.insert("league".into(), json!("Settlers of Kalguur"));
        let s = src("https://poe.ninja/api/data/currencyoverview?league={setting.league}&type=Currency");
        assert_eq!(s.every, DEFAULT_EVERY);
        assert_eq!(
            s.resolve(&set).unwrap(),
            "https://poe.ninja/api/data/currencyoverview?league=Settlers%20of%20Kalguur&type=Currency"
        );
        assert!(src("https://x/{setting.missing}").resolve(&set).is_err());
        assert!(src("https://x/{other.value}").resolve(&set).is_err());
        assert!(src("file:///c:/secret.txt").resolve(&set).is_err());
        let f = SourceDef::parse(&json!({"id": "f", "type": "file-json", "path": "C:/x.json"})).unwrap();
        assert!(f.resolve(&set).is_err(), "a display may not name a file itself");
        assert!(SourceDef::parse(&json!({"id": "setting", "url": "https://x"})).is_err());
        assert!(SourceDef::parse(&json!({"id": "a", "url": "https://x", "fields": {"b": "c[1"}})).is_err());
        assert_eq!(SourceDef::parse(&json!({"id": "a", "url": "https://x", "every": 5})).unwrap().every, MIN_EVERY);
        let (ok, bad) = parse_sources(&json!([{"id": "a", "url": "https://x"}, {"id": "a", "url": "https://y"}]));
        assert_eq!((ok.len(), bad.len()), (1, 1));
    }

    #[test]
    fn choices_paths_and_points() {
        let f = |v: Value, spec: &str| format(Some(&v), spec, true);
        assert_eq!(f(json!(2.5), "|sign:a,b"), "a");
        assert_eq!(f(json!(-1), "|sign:a,b"), "b");
        assert_eq!(f(json!(0), "|sign:a,b"), "a");
        assert_eq!(f(json!(0), "|sign:a,b,c"), "c");
        assert_eq!(f(json!("12"), "|gt:10:hi,lo"), "hi");
        assert_eq!(f(json!(5), "|lt:10:hi,lo"), "hi");
        assert_eq!(f(json!("x"), "|gt:10:hi,lo|?"), "?");
        assert_eq!(format(None, "|sign:a,b", true), "", "a missing value picks nothing, not a dash");
        assert_eq!(f(json!(1.25), "|2"), "1,25");
        assert_eq!(f(json!(1.25), "|2|."), "1.25", "decimal point for attributes");
        assert_eq!(f(json!([5, 5]), "|path:20x10"), "M0,5 L20,5");
        assert_eq!(f(json!([7]), "|path:20x10"), "M0,5 L20,5");
        assert_eq!(f(json!([0, 10]), "|path:20x10"), "M0,10 L20,0");
        assert_eq!(f(json!("no list"), "|path:20x10"), "");
    }

    #[test]
    fn headers_only_take_settings() {
        let def = |h: Value| {
            SourceDef::parse(&json!({"id": "s", "url": "https://h.example/x?k={setting.key}", "headers": h}))
        };
        let mut set = Map::new();
        set.insert("token".into(), json!("abc def"));
        set.insert("key".into(), json!("k&1"));
        let d = def(json!({"Authorization": "Bearer {setting.token}"})).unwrap();
        let (url, headers, key) = d.resolve_all(&set, false).unwrap();
        assert_eq!(url, "https://h.example/x?k=k%261");
        assert_eq!(headers, vec![("Authorization".to_string(), "Bearer abc def".to_string())]);
        // same URL, other token: a separate entry
        set.insert("token".into(), json!("other"));
        assert_ne!(d.resolve_all(&set, false).unwrap().2, key);
        set.insert(
            "token".into(),
            json!(
                "a
X-Evil: 1"
            ),
        );
        assert!(d.resolve_all(&set, false).is_err());
        assert!(def(json!({"Cookie": "a=b"})).is_err());
        assert!(def(json!({"Bad Name": "x"})).is_err());
        assert!(def(json!({"X-Data": "{other.value}"})).unwrap().resolve_all(&set, false).is_err());
        let file =
            SourceDef::parse(&json!({"id": "f", "type": "file-json", "path": "{setting.p}", "headers": {"A": "b"}}));
        assert!(file.is_err());
        assert_eq!(redact("https://u:p@h.example/a/b?key=secret"), "https://h.example/a/b");
        assert_eq!(redact("http://127.0.0.1:8299/x?k=1"), "http://127.0.0.1:8299/x");
    }

    #[test]
    fn local_addresses() {
        let ip = |s: &str| is_local_ip(s.parse().unwrap());
        for a in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.178.1",
            "169.254.1.1",
            "100.64.0.1",
            "100.127.1.1",
            "0.0.0.0",
            "255.255.255.255",
            "::1",
            "::",
            "fd00::1",
            "fe80::1",
            "::ffff:192.168.1.1",
        ] {
            assert!(ip(a), "{a}");
        }
        for a in ["8.8.8.8", "172.32.0.1", "100.128.0.1", "1.1.1.1", "2606:4700::1111", "::ffff:8.8.8.8"] {
            assert!(!ip(a), "{a}");
        }
        for h in [
            "localhost",
            "LOCALHOST:8080",
            "nas",
            "homeassistant:8123",
            "pi.local",
            "router.lan",
            "ha.home.arpa",
            "192.168.1.20:8123",
            "[::1]:80",
            "[fe80::1]",
            "app.localhost",
        ] {
            assert!(is_local_host(h), "{h}");
        }
        for h in ["poe.ninja", "api.example.com:443", "8.8.8.8", "{setting.host}", "{setting.host}:8123", ""] {
            assert!(!is_local_host(h), "{h}");
        }
        let lit = |u: &str| local_literal(&url::Url::parse(u).unwrap());
        assert!(lit("http://192.168.1.1/x") && lit("http://[::1]:8/") && lit("http://127.0.0.1"));
        assert!(!lit("http://localhost/") && !lit("https://8.8.8.8/") && !lit("https://poe.ninja/"));
    }

    /// A tiny HTTP server on 127.0.0.1 that answers every request with `{"ok":1}`.
    fn local_server() -> u16 {
        use std::io::Write;
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut c in l.incoming().flatten() {
                let mut buf = [0u8; 2048];
                let _ = c.read(&mut buf);
                let body = r#"{"ok":1}"#;
                let _ = write!(
                    c,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        port
    }

    #[test]
    fn local_network_needs_permission() {
        let port = local_server();
        let blocked = local_blocked_msg();
        for url in [format!("http://127.0.0.1:{port}/"), format!("http://localhost:{port}/")] {
            // IP literal and a name that resolves into the network: both refused without the permission
            assert_eq!(fetch(Kind::HttpJson, &url, &[], None, false).unwrap_err(), blocked, "{url}");
            let (v, _) = fetch(Kind::HttpJson, &url, &[], None, true).unwrap().unwrap();
            assert_eq!(v, json!({"ok": 1}), "{url}");
        }
        // the permission is part of the cache key: a display without it never sees data fetched for one with it
        let def =
            SourceDef::parse(&json!({"id": "ha", "type": "http-json", "url": format!("http://127.0.0.1:{port}/"),
            "fields": {"ok": "ok"}}))
            .unwrap();
        let hub = Hub::new();
        hub.values(std::slice::from_ref(&def), &Map::new(), true);
        hub.values(std::slice::from_ref(&def), &Map::new(), false);
        for k in hub.due() {
            hub.fetch_key(&k);
        }
        let allowed = hub.values(std::slice::from_ref(&def), &Map::new(), true);
        let denied = hub.values(std::slice::from_ref(&def), &Map::new(), false);
        assert_eq!((allowed["ha.ok"].clone(), allowed["ha.@ok"].clone()), (json!(1), json!(1)));
        assert_eq!((denied.get("ha.ok"), denied["ha.@ok"].clone()), (None, json!(0)));
        assert_eq!(denied["ha.@error"], json!(blocked));
        let st = hub.status_of(std::slice::from_ref(&def), &Map::new(), false);
        assert_eq!((st[0]["local"].as_bool(), st[0]["error"].as_str()), (Some(true), Some(blocked.as_str())));
    }

    #[test]
    fn file_source_end_to_end() {
        let dir = std::env::temp_dir().join(format!("deckd-datasrc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("data.json");
        std::fs::write(&file, ninja().to_string()).unwrap();
        let def = SourceDef::parse(&json!({"id": "poe", "type": "file-json", "path": "{setting.file}",
            "fields": {"divine": "lines[currencyTypeName=Divine Orb].chaosEquivalent"}}))
        .unwrap();
        let mut set = Map::new();
        set.insert("file".into(), json!(file.to_string_lossy()));
        let hub = Hub::new();
        let v = hub.values(std::slice::from_ref(&def), &set, false);
        assert_eq!(v["poe.@ok"], json!(0));
        assert!(!v.contains_key("poe.divine"));
        let due = hub.due();
        assert_eq!(due.len(), 1);
        hub.fetch_key(&due[0]);
        assert_eq!(hub.version(), 1);
        let v = hub.values(std::slice::from_ref(&def), &set, false);
        assert_eq!(
            (v["poe.divine"].clone(), v["poe.@ok"].clone(), v["poe.@age"].clone()),
            (json!(172.53), json!(1), json!(0))
        );
        // unchanged file: no new version
        hub.map.lock().values_mut().for_each(|e| e.next = Instant::now());
        for k in hub.due() {
            hub.fetch_key(&k);
        }
        assert_eq!(hub.version(), 1);
        // a broken file keeps the last good value and reports the error
        std::fs::write(&file, "{ nope").unwrap();
        hub.map.lock().values_mut().for_each(|e| {
            e.next = Instant::now();
            e.mtime = None;
        });
        for k in hub.due() {
            hub.fetch_key(&k);
        }
        let v = hub.values(std::slice::from_ref(&def), &set, false);
        assert_eq!((v["poe.divine"].clone(), v["poe.@ok"].clone()), (json!(172.53), json!(0)));
        assert!(v["poe.@error"].as_str().unwrap().contains("JSON"));
        // the editor's status line, and "Jetzt abrufen" after the file is fixed
        let st = hub.status_of(std::slice::from_ref(&def), &set, false);
        assert_eq!(
            (st[0]["id"].as_str(), st[0]["ok"].as_bool(), st[0]["file"].as_bool()),
            (Some("poe"), Some(false), Some(true))
        );
        assert!(st[0]["error"].as_str().unwrap().contains("JSON"));
        std::fs::write(&file, ninja().to_string()).unwrap();
        assert!(hub.due().is_empty(), "waits for its interval");
        hub.refresh(std::slice::from_ref(&def), &set, false);
        for k in hub.due() {
            hub.fetch_key(&k);
        }
        assert_eq!(hub.status_of(std::slice::from_ref(&def), &set, false)[0]["ok"], json!(true));
        let st = hub.status_of(std::slice::from_ref(&def), &Map::new(), false);
        assert!(st[0]["error"].as_str().unwrap().contains("leer"), "{st:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
