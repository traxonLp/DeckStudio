//! Own display on the wide key (reference for design authors: WATCHFACES.md). The firmware clock has a
//! fixed look, so Deck Studio draws the key itself from an SVG template and sends it as the wide key's
//! background image, once a minute (or second) and when its data changes.
//!
//! Placeholders in a template (all plain text, safe inside SVG text and attributes):
//! `{HH}` hour 00-23, `{H}` hour 0-23, `{hh}` hour 01-12, `{AMPM}` AM/PM, `{MM}` minute, `{SS}` second,
//! `{:SS}` ":ss" only when seconds are on (else empty), `{DAY}` weekday name, `{DD}` `{MO}` `{YYYY}`,
//! `{DATE}` date in the app language, `{DAYPCT}` 0-100 and `{DAYFRAC}` 0-1: how much of the day is over.
//!
//! Data (see datasrc.rs): `{source.field}`, `{setting.name}`, optionally formatted: `{poe.divine|0}`.
//! Only names whose first part is a known source or `setting` are replaced; the values are XML-escaped.

use std::collections::HashMap;
use std::sync::OnceLock;

use chrono::{Datelike, Local, Timelike};
use serde_json::Value;

use crate::{datasrc, images};

/// Size of the wide key image.
pub const W: u32 = 432;
pub const H: u32 = 196;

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
    fill_data(&svg, data, english)
}

/// The clock as PNG (W x H). `template`: an own SVG design, None for the built-in one. `dir`: the
/// display's folder, the only place its `<image>` elements may load files from.
pub fn png(
    template: Option<&str>,
    dir: Option<&std::path::Path>,
    now: &chrono::DateTime<Local>,
    seconds: bool,
    english: bool,
    data: &HashMap<String, Value>,
) -> anyhow::Result<Vec<u8>> {
    let svg = fill(template.unwrap_or(DEFAULT_TEMPLATE), now, seconds, english, data);
    Ok(images::encode_png(&images::render_svg_sandboxed(svg.as_bytes(), W, H, dir)?))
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
    fn renders_wide_png() {
        let t = Local.with_ymd_and_hms(2026, 12, 7, 9, 5, 3).unwrap();
        for tpl in
            [None, Some(r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="5"><text>{HH}</text></svg>"#)]
        {
            let img = image::load_from_memory(&png(tpl, None, &t, true, false, &HashMap::new()).unwrap()).unwrap();
            assert_eq!((img.width(), img.height()), (W, H));
        }
        assert!(png(Some("no svg"), None, &t, false, false, &HashMap::new()).is_err());
        // a design can not read files from this computer
        let f = std::env::temp_dir().join(format!("deckd-clock-{}.png", std::process::id()));
        std::fs::write(&f, images::encode_png(&image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]))))
            .unwrap();
        let tpl = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="432" height="196"><image href="{}" width="432" height="196"/></svg>"#,
            f.to_string_lossy().replace('\\', "/")
        );
        let img = image::load_from_memory(&png(Some(&tpl), None, &t, false, false, &HashMap::new()).unwrap()).unwrap();
        assert_eq!(img.to_rgba8().get_pixel(200, 100)[3], 0, "local image must not be drawn");
        let _ = std::fs::remove_file(&f);
    }
}
