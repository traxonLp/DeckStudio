//! Data sources for own displays: a display names sources (a JSON or text document on the web or in a local
//! file) and fields in them; its SVG shows them as `{source.field}` placeholders.
//!
//! Deck Studio fetches a source only while something that shows it is rendered (the device page or the
//! editor preview), at most every `every` seconds, and keeps the last good value when a fetch fails.
//!
//! Safety, because displays are files from others: URLs may only contain `{setting.*}` placeholders (values
//! the user typed), never data of a source, so nothing read here can be sent anywhere. Local files are only
//! read from a path the user set. Values are XML-escaped before they go into the SVG.

use std::collections::HashMap;
use std::io::Read;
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
// Formatting: `{x|1}` one decimal, `{x|k}` 1.2k / 3.4M / 5.6B, `{x|%}` times 100 with "%", anything else is
// the text shown while there is no value (default "–", `{x|}` shows nothing). Parts can be combined: `{x|k|1|n/a}`.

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

/// `v` as text for the SVG (not yet escaped). `spec` is what follows the name, `|` included (`"|k|1"`, or ""
/// for none).
pub fn format(v: Option<&Value>, spec: &str, decimal_comma: bool) -> String {
    let (mut dec, mut k, mut pct, mut fallback) = (None, false, false, None);
    for part in spec.split('|').skip(1) {
        match part {
            "k" => k = true,
            "%" => pct = true,
            p if !p.is_empty() && p.len() <= 2 && p.bytes().all(|b| b.is_ascii_digit()) => dec = p.parse().ok(),
            p => fallback = Some(p),
        }
    }
    let numeric = dec.is_some() || k || pct;
    let v = match v {
        None | Some(Value::Null) => return fallback.unwrap_or("–").to_string(),
        Some(v) => v,
    };
    let num = match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) if numeric => s.trim().parse::<f64>().ok(),
        _ => None,
    };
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
    if decimal_comma {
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
}

impl Kind {
    fn parse(s: &str) -> Option<Kind> {
        Some(match s {
            "http-json" => Kind::HttpJson,
            "http-text" => Kind::HttpText,
            "file-json" => Kind::FileJson,
            "file-text" => Kind::FileText,
            _ => return None,
        })
    }

    fn is_file(self) -> bool {
        matches!(self, Kind::FileJson | Kind::FileText)
    }

    fn is_json(self) -> bool {
        matches!(self, Kind::HttpJson | Kind::FileJson)
    }
}

#[derive(Debug, Clone)]
pub struct SourceDef {
    pub id: String,
    pub kind: Kind,
    /// URL (http-*) or path (file-*, only `{setting.x}`), placeholders not yet filled in
    target: String,
    every: u64,
    /// placeholder name -> field path
    fields: Vec<(String, String)>,
}

pub fn is_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 40 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

impl SourceDef {
    /// From a display's description: `{"id","type","url"|"path","every","fields":{name: path}}`.
    pub fn parse(v: &Value) -> Result<SourceDef, String> {
        let id = v["id"].as_str().unwrap_or("").to_string();
        if !is_name(&id) || id == "setting" {
            return Err(format!("Ungültige Quellen-ID „{id}“"));
        }
        let ty = v["type"].as_str().unwrap_or("http-json");
        let kind = Kind::parse(ty).ok_or_else(|| format!("{id}: unbekannter Typ „{ty}“"))?;
        let target = v[if kind.is_file() { "path" } else { "url" }].as_str().unwrap_or("").trim().to_string();
        if target.is_empty() {
            return Err(format!("{id}: {} fehlt", if kind.is_file() { "path" } else { "url" }));
        }
        let every = v["every"].as_u64().unwrap_or(if kind.is_file() { FILE_EVERY } else { DEFAULT_EVERY });
        let every = if kind.is_file() { every.max(1) } else { every.max(MIN_EVERY) };
        let mut fields = Vec::new();
        for (name, path) in v["fields"].as_object().into_iter().flatten() {
            let path = path.as_str().unwrap_or("");
            if !is_name(name) || name.starts_with('@') || parse_path(path).is_none() {
                return Err(format!("{id}: ungültiges Feld „{name}“"));
            }
            fields.push((name.clone(), path.to_string()));
        }
        Ok(SourceDef { id, kind, target, every, fields })
    }

    /// For `file-*`: the setting that holds the path (`{setting.x}` -> `x`).
    pub fn file_setting(&self) -> Option<&str> {
        self.kind.is_file().then(|| self.target.strip_prefix("{setting.")?.strip_suffix('}')).flatten()
    }

    /// For `http-*`: the host part of the URL as written (it may contain `{setting.…}`).
    pub fn host(&self) -> Option<&str> {
        let rest = self.target.split_once("://")?.1;
        let host = rest.split(['/', '?', '#']).next()?;
        Some(host.rsplit_once('@').map_or(host, |(_, h)| h)).filter(|h| !h.is_empty() && !self.kind.is_file())
    }

    /// The URL or path with the settings filled in.
    fn resolve(&self, settings: &Map<String, Value>) -> Result<String, String> {
        let setting = |name: &str| -> Result<String, String> {
            match settings.get(name) {
                Some(Value::String(s)) => Ok(s.clone()),
                Some(Value::Null) | None => Err(format!("Einstellung „{name}“ ist leer")),
                Some(v) => Ok(v.to_string()),
            }
        };
        if self.kind.is_file() {
            // the whole path must be one setting: a display can not pick files on its own
            let name = self
                .target
                .strip_prefix("{setting.")
                .and_then(|r| r.strip_suffix('}'))
                .filter(|n| is_name(n))
                .ok_or_else(|| format!("{}: path muss genau {{setting.…}} sein", self.id))?;
            let p = setting(name)?;
            if p.trim().is_empty() {
                return Err(format!("Einstellung „{name}“ ist leer"));
            }
            if !std::path::Path::new(&p).is_absolute() {
                return Err(format!("{}: Pfad muss absolut sein", self.id));
            }
            return Ok(p);
        }
        static RE: OnceLock<regex::Regex> = OnceLock::new();
        let re = RE.get_or_init(|| regex::Regex::new(r"\{setting\.([A-Za-z0-9_-]+)\}").expect("regex"));
        let mut err = None;
        let url = re.replace_all(&self.target, |c: &regex::Captures| match setting(&c[1]) {
            Ok(v) => percent_encoding::utf8_percent_encode(&v, percent_encoding::NON_ALPHANUMERIC).to_string(),
            Err(e) => {
                err.get_or_insert(e);
                String::new()
            }
        });
        if let Some(e) = err {
            return Err(e);
        }
        if url.contains('{') || url.contains('}') {
            return Err(format!("{}: in URLs sind nur {{setting.…}}-Platzhalter erlaubt", self.id));
        }
        let u = url::Url::parse(&url).map_err(|e| format!("{}: URL ungültig ({e})", self.id))?;
        if !matches!(u.scheme(), "http" | "https") {
            return Err(format!("{}: nur http(s)-URLs", self.id));
        }
        Ok(url.into_owned())
    }
}

/// The source definitions in a list (invalid ones are reported in the second part).
pub fn parse_sources(v: &Value) -> (Vec<SourceDef>, Vec<String>) {
    let mut ok = Vec::new();
    let mut bad = Vec::new();
    for s in v.as_array().into_iter().flatten() {
        match SourceDef::parse(s) {
            Ok(d) if ok.iter().any(|o: &SourceDef| o.id == d.id) => bad.push(format!("Quelle „{}“ doppelt", d.id)),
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
}

pub struct Hub {
    map: Mutex<HashMap<String, Entry>>,
    version: AtomicU64,
}

fn client() -> &'static reqwest::blocking::Client {
    static C: OnceLock<reqwest::blocking::Client> = OnceLock::new();
    C.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .user_agent(concat!("DeckStudio/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(TIMEOUT)
            .timeout(TIMEOUT)
            .redirect(reqwest::redirect::Policy::limited(5))
            .build()
            .expect("http client")
    })
}

fn read_limited(r: impl Read) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    r.take(MAX_BODY + 1).read_to_end(&mut buf).map_err(|e| e.to_string())?;
    if buf.len() as u64 > MAX_BODY {
        return Err("Antwort größer als 2 MB".into());
    }
    Ok(buf)
}

fn decode(kind: Kind, body: &[u8]) -> Result<Value, String> {
    if kind.is_json() {
        let body = body.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(body);
        serde_json::from_slice(body).map_err(|e| format!("kein JSON ({e})"))
    } else {
        let t = String::from_utf8_lossy(body);
        let t = t.trim_start_matches('\u{feff}').trim();
        Ok(json!({"text": t, "lines": t.lines().map(str::trim_end).collect::<Vec<_>>()}))
    }
}

/// Ok(None): file unchanged since `mtime`.
fn fetch(kind: Kind, target: &str, mtime: Option<SystemTime>) -> Result<Option<(Value, Option<SystemTime>)>, String> {
    if kind.is_file() {
        let meta = std::fs::metadata(target).map_err(|e| format!("Datei nicht lesbar ({e})"))?;
        let m = meta.modified().ok();
        if m.is_some() && m == mtime {
            return Ok(None);
        }
        let f = std::fs::File::open(target).map_err(|e| format!("Datei nicht lesbar ({e})"))?;
        return Ok(Some((decode(kind, &read_limited(f)?)?, m)));
    }
    let r = client().get(target).send().map_err(|e| {
        if e.is_timeout() { "Zeitüberschreitung".to_string() } else { format!("nicht erreichbar ({e})") }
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
        let Some((kind, target, mtime)) = self.map.lock().get(key).map(|e| (e.kind, e.target.clone(), e.mtime)) else {
            return;
        };
        let res = fetch(kind, &target, mtime);
        let mut m = self.map.lock();
        let Some(e) = m.get_mut(key) else { return };
        e.busy = false;
        let changed = match res {
            Ok(got) => {
                e.fails = 0;
                e.next = Instant::now() + Duration::from_secs(e.every);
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
                    tracing::warn!("data source {target}: {err}");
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
    /// the data was fetched) and `id.@error`. Keeps the sources fetched while it is called.
    pub fn values(&self, defs: &[SourceDef], settings: &Map<String, Value>) -> HashMap<String, Value> {
        let mut out = HashMap::new();
        let now = Instant::now();
        let mut m = self.map.lock();
        for d in defs {
            let target = match d.resolve(settings) {
                Ok(t) => t,
                Err(e) => {
                    out.insert(format!("{}.@ok", d.id), json!(0));
                    out.insert(format!("{}.@error", d.id), json!(e));
                    continue;
                }
            };
            let key = format!("{:?}|{target}", d.kind);
            let e = m.entry(key).or_insert_with(|| Entry {
                kind: d.kind,
                target,
                every: d.every,
                data: None,
                at: None,
                error: None,
                next: now,
                fails: 0,
                busy: false,
                wanted: now,
                mtime: None,
            });
            e.wanted = now;
            // two displays with the same source: the shorter interval wins
            e.every = e.every.min(d.every);
            if let Some(data) = &e.data {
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
    pub fn status_of(&self, defs: &[SourceDef], settings: &Map<String, Value>) -> Vec<Value> {
        let m = self.map.lock();
        defs.iter()
            .map(|d| {
                let base = json!({"id": d.id, "host": d.host(), "file": d.kind.is_file()});
                let e = d.resolve(settings).map(|t| m.get(&format!("{:?}|{t}", d.kind)));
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
    pub fn refresh(&self, defs: &[SourceDef], settings: &Map<String, Value>) {
        let now = Instant::now();
        let mut m = self.map.lock();
        for d in defs {
            if let Some(e) = d.resolve(settings).ok().and_then(|t| m.get_mut(&format!("{:?}|{t}", d.kind))) {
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
                    "target": e.target,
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
        let v = hub.values(std::slice::from_ref(&def), &set);
        assert_eq!(v["poe.@ok"], json!(0));
        assert!(!v.contains_key("poe.divine"));
        let due = hub.due();
        assert_eq!(due.len(), 1);
        hub.fetch_key(&due[0]);
        assert_eq!(hub.version(), 1);
        let v = hub.values(std::slice::from_ref(&def), &set);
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
        let v = hub.values(std::slice::from_ref(&def), &set);
        assert_eq!((v["poe.divine"].clone(), v["poe.@ok"].clone()), (json!(172.53), json!(0)));
        assert!(v["poe.@error"].as_str().unwrap().contains("JSON"));
        // the editor's status line, and "Jetzt abrufen" after the file is fixed
        let st = hub.status_of(std::slice::from_ref(&def), &set);
        assert_eq!(
            (st[0]["id"].as_str(), st[0]["ok"].as_bool(), st[0]["file"].as_bool()),
            (Some("poe"), Some(false), Some(true))
        );
        assert!(st[0]["error"].as_str().unwrap().contains("JSON"));
        std::fs::write(&file, ninja().to_string()).unwrap();
        assert!(hub.due().is_empty(), "waits for its interval");
        hub.refresh(std::slice::from_ref(&def), &set);
        for k in hub.due() {
            hub.fetch_key(&k);
        }
        assert_eq!(hub.status_of(std::slice::from_ref(&def), &set)[0]["ok"], json!(true));
        let st = hub.status_of(std::slice::from_ref(&def), &Map::new());
        assert!(st[0]["error"].as_str().unwrap().contains("leer"), "{st:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
