//! Own displays (reference for design authors: WATCHFACES.md). The firmware clock has a fixed look, so
//! Deck Studio draws the key itself from an SVG template and sends it as the key's image (on the wide key
//! as its background image), once a minute (or second) and when its data changes.
//!
//! Placeholders in a template (all plain text, safe inside SVG text and attributes):
//! `{HH}` hour 00-23, `{H}` hour 0-23, `{hh}` hour 01-12, `{AMPM}` AM/PM, `{MM}` minute, `{SS}` second,
//! `{:SS}` ":ss" only when seconds are on (else empty), `{DAY}` weekday name, `{DD}` `{MO}` `{YYYY}`,
//! `{DATE}` date in the app language, `{DAYPCT}` 0-100 and `{DAYFRAC}` 0-1: how much of the day is over.
//!
//! Data (see datasrc.rs): `{source.field}`, `{setting.name}`, optionally formatted: `{poe.divine|0}`.
//! Only names whose first part is a known source or `setting` are replaced; the values are XML-escaped.
//!
//! Arithmetic: `{=expr|format}` with numbers, `+ - * /`, parentheses, data names (`poe.divine`,
//! `setting.x`) and the clock values without braces (`HH`, `MM`, `SS`, `DAYFRAC` …): `{=MM*6|.}`.

use std::collections::HashMap;
use std::sync::OnceLock;

use chrono::{Datelike, Local, Timelike};
use serde_json::{Value, json};

use crate::{datasrc, images};

/// Size of the wide key image.
pub const W: u32 = 432;
pub const H: u32 = 196;
/// Size of a normal key image.
pub const KEY: u32 = 196;

/// Image size for a display size of face.json (`wide` or `key`).
pub fn dims(size: &str) -> (u32, u32) {
    if size == "key" { (KEY, KEY) } else { (W, H) }
}

/// The built-in design, also the starting point for own ones (GET /api/clock-template.svg).
pub const DEFAULT_TEMPLATE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="432" height="196" viewBox="0 0 432 196">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#141a2e"/>
      <stop offset="1" stop-color="#05070d"/>
    </linearGradient>
  </defs>
  <rect width="432" height="196" fill="url(#bg)"/>
  <g transform="translate(24 150)">
    <rect width="384" height="4" rx="2" fill="#8ab4ff" transform="scale({DAYFRAC} 1)"/>
  </g>
  <text x="216" y="112" text-anchor="middle" font-family="Segoe UI, Arial" font-weight="600" font-size="96" fill="#ffffff">{HH}:{MM}<tspan font-size="40" fill="#8ab4ff">{:SS}</tspan></text>
  <text x="216" y="182" text-anchor="middle" font-family="Segoe UI, Arial" font-size="22" fill="#9aa3b5">{DAY}, {DATE}</text>
</svg>
"##;

/// The built-in design for a normal key.
pub const DEFAULT_KEY_TEMPLATE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="196" height="196" viewBox="0 0 196 196">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#141a2e"/>
      <stop offset="1" stop-color="#05070d"/>
    </linearGradient>
  </defs>
  <rect width="196" height="196" fill="url(#bg)"/>
  <g transform="translate(28 110)">
    <rect width="140" height="4" rx="2" fill="#8ab4ff" transform="scale({DAYFRAC} 1)"/>
  </g>
  <text x="98" y="90" text-anchor="middle" font-family="Segoe UI, Arial" font-weight="600" font-size="54" fill="#ffffff">{HH}:{MM}<tspan font-size="24" fill="#8ab4ff">{:SS}</tspan></text>
  <text x="98" y="148" text-anchor="middle" font-family="Segoe UI, Arial" font-size="20" fill="#9aa3b5">{DAY}</text>
  <text x="98" y="174" text-anchor="middle" font-family="Segoe UI, Arial" font-size="20" fill="#9aa3b5">{DATE}</text>
</svg>
"##;

/// The built-in design for a display size.
pub fn default_template(size: &str) -> &'static str {
    if size == "key" { DEFAULT_KEY_TEMPLATE } else { DEFAULT_TEMPLATE }
}

const DAYS: [&str; 7] = ["Montag", "Dienstag", "Mittwoch", "Donnerstag", "Freitag", "Samstag", "Sonntag"];
const DAYS_EN: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

/// Data placeholders: `{source.field}` or `{setting.name}`, with an optional `|format`.
fn fill_data(svg: &str, data: &HashMap<String, Value>, english: bool) -> String {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(r"\{([A-Za-z0-9_-]+)\.([A-Za-z0-9_@-]+)((?:\|[^{}|<>]*)*)\}").expect("regex")
    });
    re.replace_all(svg, |c: &regex::Captures| {
        let src = &c[1];
        let known = src == "setting" || data.keys().any(|k| k.split_once('.').is_some_and(|(p, _)| p == src));
        if !known {
            return c[0].to_string();
        }
        let name = format!("{src}.{}", &c[2]);
        datasrc::xml_escape(&datasrc::format(data.get(&name), &c[3], !english))
    })
    .into_owned()
}

/// Arithmetic in a placeholder. `get` gives the value of a name (None: unknown or not a number); the
/// result is None when a name has no value, on division by zero, or when the expression is malformed.
pub fn eval(expr: &str, get: &dyn Fn(&str) -> Option<f64>) -> Option<f64> {
    struct P<'a> {
        s: &'a [u8],
        i: usize,
        depth: u32,
        get: &'a dyn Fn(&str) -> Option<f64>,
    }
    impl P<'_> {
        fn ws(&mut self) {
            while self.s.get(self.i) == Some(&b' ') {
                self.i += 1;
            }
        }
        fn peek(&mut self) -> Option<u8> {
            self.ws();
            self.s.get(self.i).copied()
        }
        fn expr(&mut self) -> Option<f64> {
            let mut v = self.term()?;
            while let Some(op @ (b'+' | b'-')) = self.peek() {
                self.i += 1;
                let r = self.term()?;
                v = if op == b'+' { v + r } else { v - r };
            }
            Some(v)
        }
        fn term(&mut self) -> Option<f64> {
            let mut v = self.factor()?;
            while let Some(op @ (b'*' | b'/')) = self.peek() {
                self.i += 1;
                let r = self.factor()?;
                v = if op == b'*' {
                    v * r
                } else if r != 0.0 {
                    v / r
                } else {
                    return None;
                };
            }
            Some(v)
        }
        fn factor(&mut self) -> Option<f64> {
            self.depth += 1;
            if self.depth > 64 {
                return None;
            }
            let v = match self.peek()? {
                b'-' => {
                    self.i += 1;
                    -self.factor()?
                }
                b'(' => {
                    self.i += 1;
                    let v = self.expr()?;
                    (self.peek()? == b')').then_some(())?;
                    self.i += 1;
                    v
                }
                c => {
                    let start = self.i;
                    let num = c.is_ascii_digit() || c == b'.';
                    while self.s.get(self.i).is_some_and(|b| {
                        if num {
                            b.is_ascii_digit() || *b == b'.'
                        } else {
                            b.is_ascii_alphanumeric() || b"_.@".contains(b)
                        }
                    }) {
                        self.i += 1;
                    }
                    let t = std::str::from_utf8(&self.s[start..self.i]).ok().filter(|t| !t.is_empty())?;
                    if num { t.parse().ok()? } else { (self.get)(t)? }
                }
            };
            self.depth -= 1;
            Some(v)
        }
    }
    let mut p = P { s: expr.as_bytes(), i: 0, depth: 0, get };
    let v = p.expr()?;
    (p.peek().is_none() && v.is_finite()).then_some(v)
}

/// `{=expr|format}` placeholders.
fn fill_math(svg: &str, data: &HashMap<String, Value>, clock: &HashMap<&str, f64>, english: bool) -> String {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"\{=([A-Za-z0-9_.@ +\-*/()]+)((?:\|[^{}|<>]*)*)\}").expect("regex"));
    let get = |name: &str| -> Option<f64> {
        if name.contains('.') {
            match data.get(name)? {
                Value::Number(n) => n.as_f64(),
                Value::String(s) => s.trim().parse().ok(),
                _ => None,
            }
        } else {
            clock.get(name).copied()
        }
    };
    re.replace_all(svg, |c: &regex::Captures| {
        let v = eval(&c[1], &get).map(|n| if n.fract() == 0.0 && n.abs() < 1e15 { json!(n as i64) } else { json!(n) });
        datasrc::xml_escape(&datasrc::format(v.as_ref(), &c[2], !english))
    })
    .into_owned()
}

/// The template with its placeholders filled in for `now` and the data values.
pub fn fill(
    template: &str,
    now: &chrono::DateTime<Local>,
    seconds: bool,
    english: bool,
    data: &HashMap<String, Value>,
) -> String {
    let wd = now.weekday().num_days_from_monday() as usize;
    let (pm, h12) = now.hour12();
    let frac = now.num_seconds_from_midnight() as f64 / 86_400.0;
    let date = if english {
        format!("{:02}/{:02}/{}", now.month(), now.day(), now.year())
    } else {
        format!("{:02}.{:02}.{}", now.day(), now.month(), now.year())
    };
    let vals: [(&str, String); 14] = [
        ("{HH}", format!("{:02}", now.hour())),
        ("{H}", now.hour().to_string()),
        ("{hh}", format!("{h12:02}")),
        ("{AMPM}", (if pm { "PM" } else { "AM" }).into()),
        ("{MM}", format!("{:02}", now.minute())),
        ("{SS}", format!("{:02}", now.second())),
        ("{:SS}", if seconds { format!(":{:02}", now.second()) } else { String::new() }),
        ("{DAY}", (if english { DAYS_EN[wd] } else { DAYS[wd] }).into()),
        ("{DD}", format!("{:02}", now.day())),
        ("{MO}", format!("{:02}", now.month())),
        ("{YYYY}", now.year().to_string()),
        ("{DATE}", date),
        ("{DAYPCT}", format!("{:.0}", frac * 100.0)),
        ("{DAYFRAC}", format!("{frac:.4}")),
    ];
    let svg = vals.iter().fold(template.to_string(), |s, (k, v)| s.replace(k, v));
    let clock: HashMap<&str, f64> = [
        ("HH", f64::from(now.hour())),
        ("H", f64::from(now.hour())),
        ("hh", f64::from(h12)),
        ("MM", f64::from(now.minute())),
        ("SS", f64::from(now.second())),
        ("DD", f64::from(now.day())),
        ("MO", f64::from(now.month())),
        ("YYYY", f64::from(now.year())),
        ("DAYPCT", frac * 100.0),
        ("DAYFRAC", frac),
    ]
    .into();
    let svg = fill_math(&svg, data, &clock, english);
    fill_data(&svg, data, english)
}

/// The display as PNG in the size of `size` (`wide` or `key`). `template`: an own SVG design, None for
/// the built-in one. `dir`: the display's folder, the only place its `<image>` elements may load files from.
pub fn png(
    size: &str,
    template: Option<&str>,
    dir: Option<&std::path::Path>,
    now: &chrono::DateTime<Local>,
    seconds: bool,
    english: bool,
    data: &HashMap<String, Value>,
) -> anyhow::Result<Vec<u8>> {
    let svg = fill(template.unwrap_or(default_template(size)), now, seconds, english, data);
    let (w, h) = dims(size);
    Ok(images::encode_png(&images::render_svg_sandboxed(svg.as_bytes(), w, h, dir)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn placeholders() {
        let t = Local.with_ymd_and_hms(2026, 12, 7, 14, 5, 3).unwrap();
        let tpl = "{HH}|{H}|{hh}{AMPM}|{MM}|{SS}|{:SS}|{DAY}|{DD}.{MO}.{YYYY}|{DATE}|{DAYPCT}|{DAYFRAC}";
        let none = HashMap::new();
        assert_eq!(fill(tpl, &t, true, false, &none), "14|14|02PM|05|03|:03|Montag|07.12.2026|07.12.2026|59|0.5868");
        assert_eq!(fill("{:SS}{DAY} {DATE}", &t, false, true, &none), "Monday 12/07/2026");
    }

    #[test]
    fn data_placeholders() {
        let t = Local.with_ymd_and_hms(2026, 12, 7, 14, 5, 3).unwrap();
        let data: HashMap<String, Value> = [
            ("poe.divine".to_string(), serde_json::json!(172.53)),
            ("poe.@ok".to_string(), serde_json::json!(1)),
            ("setting.league".to_string(), serde_json::json!("<Settlers & co>")),
        ]
        .into();
        let tpl = "{poe.divine|1} {poe.exalt|-} [{poe.@error|}] {setting.league} {other.x} .c{fill:red} {HH}";
        assert_eq!(
            fill(tpl, &t, false, false, &data),
            "172,5 - [] &lt;Settlers &amp; co&gt; {other.x} .c{fill:red} 14"
        );
        assert_eq!(fill("{poe.divine|0}", &t, false, true, &data), "173");
    }

    #[test]
    fn arithmetic() {
        let vals: HashMap<&str, f64> = [("a.x", 6.0), ("a.y", 4.0), ("MM", 30.0)].into();
        let get = |n: &str| vals.get(n).copied();
        assert_eq!(eval("a.x / a.y", &get), Some(1.5));
        assert_eq!(eval("(a.x + a.y) * -2 - 1", &get), Some(-21.0));
        assert_eq!(eval("MM*6", &get), Some(180.0));
        assert_eq!(eval("a.x/0", &get), None);
        assert_eq!(eval("a.z + 1", &get), None);
        assert_eq!(eval("a.x +", &get), None);
        assert_eq!(eval("(1", &get), None);
        assert_eq!(eval(&"(".repeat(500), &get), None, "deep nesting must not overflow the stack");

        let t = Local.with_ymd_and_hms(2026, 12, 7, 14, 5, 3).unwrap();
        let data: HashMap<String, Value> = [
            ("poe.divine".to_string(), json!(172.5)),
            ("poe.exalt".to_string(), json!("1.15")),
            ("poe.change".to_string(), json!(-3.2)),
            ("poe.line".to_string(), json!([1, 3, null, 2])),
        ]
        .into();
        let tpl = "{=poe.divine/poe.exalt|1} {=MM*6} rotate({=MM*6+SS/10|.}) {=poe.nope*2|?} \
                   {poe.change|sign:#4c4,#c44} {=poe.divine-200|gt:0:up,down} {poe.line|path:30x10}";
        assert_eq!(fill(tpl, &t, false, false, &data), "150,0 30 rotate(30.3) ? #c44 down M0,10 L10,0 L30,5");
        assert_eq!(fill("{=poe.divine/poe.exalt|1}", &t, false, true, &data), "150.0");
    }

    #[test]
    fn renders_wide_png() {
        let t = Local.with_ymd_and_hms(2026, 12, 7, 9, 5, 3).unwrap();
        for tpl in
            [None, Some(r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="5"><text>{HH}</text></svg>"#)]
        {
            let img =
                image::load_from_memory(&png("wide", tpl, None, &t, true, false, &HashMap::new()).unwrap()).unwrap();
            assert_eq!((img.width(), img.height()), (W, H));
            let img =
                image::load_from_memory(&png("key", tpl, None, &t, true, false, &HashMap::new()).unwrap()).unwrap();
            assert_eq!((img.width(), img.height()), (KEY, KEY));
        }
        assert!(png("wide", Some("no svg"), None, &t, false, false, &HashMap::new()).is_err());
        // a design can not read files from this computer
        let f = std::env::temp_dir().join(format!("deckd-clock-{}.png", std::process::id()));
        std::fs::write(&f, images::encode_png(&image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]))))
            .unwrap();
        let tpl = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="432" height="196"><image href="{}" width="432" height="196"/></svg>"#,
            f.to_string_lossy().replace('\\', "/")
        );
        let img = image::load_from_memory(&png("wide", Some(&tpl), None, &t, false, false, &HashMap::new()).unwrap())
            .unwrap();
        assert_eq!(img.to_rgba8().get_pixel(200, 100)[3], 0, "local image must not be drawn");
        let _ = std::fs::remove_file(&f);
    }
}
