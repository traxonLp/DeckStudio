//! What the setup window shows, drawn as one SVG (the canvas design "Deck Studio Installer"): a black square
//! with a cut top-right corner, the install button in the middle, a close button in the same style.
//! All coordinates are logical pixels of the 360 x 360 window; the SVG adds a margin for the shadow.

use std::fmt::Write;

/// Side of the window square.
pub const SIDE: f32 = 360.0;
/// Room around the square for the shadow; the OS window is this much larger on every side.
pub const PAD: f32 = 40.0;
/// Size of the OS window (logical pixels).
pub const TOTAL: f32 = SIDE + 2.0 * PAD;

/// Cut of the window's top-right corner.
const CUT: f32 = 28.0;
const CLOSE: Rect = Rect { x: 316.0, y: 16.0, w: 28.0, h: 28.0 };
const MAIN: Rect = Rect { x: 80.0, y: 207.0, w: 200.0, h: 48.0 };
const LANG: Rect = Rect { x: 18.0, y: 322.0, w: 60.0, h: 22.0 };
/// The install folder line under the status: a click picks another folder.
const FOLDER: Rect = Rect { x: 20.0, y: 290.0, w: 320.0, h: 18.0 };

const MUTED: &str = "#7a7a7a";
const WIDE: &str = "Michroma";
const MONO: &str = "JetBrains Mono";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    De,
    En,
}

impl Lang {
    /// Windows language id, as the NSIS installer stores it ("Installer Language").
    pub fn lcid(self) -> u32 {
        match self {
            Lang::De => 1031,
            Lang::En => 1033,
        }
    }

    pub fn from_lcid(id: u32) -> Option<Lang> {
        match id {
            1031 => Some(Lang::De),
            1033 => Some(Lang::En),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Idle,
    Installing,
    Done,
    /// Install failed with this exit code (-1: the installer did not start).
    Error(i32),
}

/// What is under a point of the window.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    /// Outside the square (shadow) or on nothing that reacts.
    None,
    /// Empty part of the window: moves it.
    Drag,
    Close,
    Main,
    De,
    En,
    Folder,
}

impl Hit {
    pub fn is_button(self) -> bool {
        matches!(self, Hit::Close | Hit::Main | Hit::De | Hit::En | Hit::Folder)
    }
}

#[derive(Clone, Copy)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Rect {
    fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

struct Text {
    install: &'static str,
    launch: &'static str,
    retry: &'static str,
    ready: &'static str,
    copying: &'static str,
    done: &'static str,
    error: &'static str,
    aborted: &'static str,
    not_started: &'static str,
    denied: &'static str,
}

const DE: Text = Text {
    install: "INSTALLIEREN",
    launch: "STARTEN",
    retry: "WIEDERHOLEN",
    ready: "BEREIT ZUR INSTALLATION",
    copying: "DATEIEN WERDEN KOPIERT",
    done: "INSTALLIERT",
    error: "FEHLER",
    aborted: "ABGEBROCHEN · CODE",
    not_started: "SETUP STARTET NICHT",
    denied: "KEIN SCHREIBZUGRIFF AUF DEN ORDNER",
};

const EN: Text = Text {
    install: "INSTALL",
    launch: "LAUNCH",
    retry: "RETRY",
    ready: "READY TO INSTALL",
    copying: "COPYING FILES",
    done: "INSTALLED",
    error: "ERROR",
    aborted: "ABORTED · CODE",
    not_started: "SETUP DID NOT START",
    denied: "NO WRITE ACCESS TO THAT FOLDER",
};

pub struct Ui {
    pub phase: Phase,
    pub lang: Lang,
    /// Install progress 0..=100.
    pub pct: f32,
    pub hover: Hit,
    pub pressed: Hit,
    /// No installer embedded: the install is only played.
    pub demo: bool,
    pub version: &'static str,
    /// Where it installs.
    pub dir: String,
    /// The folder can be changed (not over an existing install).
    pub dir_free: bool,
    /// The folder last picked could not be written to.
    pub dir_denied: bool,
}

impl Ui {
    fn text(&self) -> &'static Text {
        match self.lang {
            Lang::De => &DE,
            Lang::En => &EN,
        }
    }

    /// The language is handed to the installer when it starts; after that it is fixed.
    pub fn lang_locked(&self) -> bool {
        matches!(self.phase, Phase::Installing | Phase::Done)
    }

    /// The window may close (not while the installer runs: it would be left half done).
    pub fn can_close(&self) -> bool {
        self.phase != Phase::Installing
    }

    /// The install folder may be changed now (not while or after installing).
    pub fn folder_open(&self) -> bool {
        self.dir_free && matches!(self.phase, Phase::Idle | Phase::Error(_))
    }

    /// What is at (x, y), window square coordinates.
    pub fn hit(&self, x: f32, y: f32) -> Hit {
        if !(0.0..SIDE).contains(&x) || !(0.0..SIDE).contains(&y) || x - y > SIDE - CUT {
            return Hit::None;
        }
        if CLOSE.contains(x, y) {
            return if self.can_close() { Hit::Close } else { Hit::Drag };
        }
        if MAIN.contains(x, y) && self.phase != Phase::Installing {
            return Hit::Main;
        }
        if FOLDER.contains(x, y) && self.folder_open() {
            return Hit::Folder;
        }
        if LANG.contains(x, y) && !self.lang_locked() {
            return if x < LANG.x + LANG.w / 2.0 { Hit::De } else { Hit::En };
        }
        Hit::Drag
    }

    /// The whole window as SVG, TOTAL x TOTAL.
    pub fn svg(&self) -> String {
        let t = self.text();
        let mut s = String::with_capacity(8192);
        let _ = write!(
            s,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="{TOTAL}" height="{TOTAL}" viewBox="0 0 {TOTAL} {TOTAL}">
<defs>
<filter id="sh" x="-30%" y="-30%" width="160%" height="160%"><feGaussianBlur stdDeviation="12"/></filter>
<pattern id="hz" patternUnits="userSpaceOnUse" width="11" height="11" patternTransform="rotate(35)">
<rect width="11" height="11" fill="#fff" fill-opacity=".08"/><rect width="5" height="11" fill="#fff" fill-opacity=".3"/></pattern>
<clipPath id="lg"><polygon points="{lg}"/></clipPath>
</defs>
<g transform="translate({PAD} {PAD})">
<polygon points="{win}" transform="translate(0 10)" fill="#000" fill-opacity=".6" filter="url(#sh)"/>
<polygon points="{win_in}" fill="#050505" stroke="#fff" stroke-opacity=".16"/>
"##,
            lg = cut(LANG.x, LANG.y, LANG.w, LANG.h, 6.0),
            win = cut(0.0, 0.0, SIDE, SIDE, CUT),
            win_in = cut(0.5, 0.5, SIDE - 1.0, SIDE - 1.0, CUT - 0.5),
        );
        self.top_bar(&mut s);
        self.close_button(&mut s);
        self.middle(&mut s, t);
        self.bottom_bar(&mut s);
        s.push_str("</g>\n</svg>\n");
        s
    }

    fn top_bar(&self, s: &mut String) {
        // barcode, as in the app's .barcode
        const BARS: [(f32, f32); 9] =
            [(0., 3.), (5., 6.), (9., 14.), (16., 17.), (21., 23.), (26., 27.), (31., 36.), (38., 39.), (44., 46.)];
        for (a, b) in BARS {
            let _ = writeln!(s, r##"<rect x="{}" y="22" width="{}" height="8" fill="#fff"/>"##, 18.0 + a, b - a);
        }
        let label = if self.demo { "DEMO" } else { "SETUP" };
        let w = 7.0 + mono_width(label, 9.0, 0.14) + 10.0;
        let _ = writeln!(
            s,
            r##"<polygon points="74,18 {r},18 {rb},34 74,34" fill="#fff"/>{}"##,
            text(label, 81.0, 26.0, MONO, 9.0, 700, 0.14, "#000", "start"),
            r = 74.0 + w,
            rb = 74.0 + w - 6.0,
        );
    }

    fn close_button(&self, s: &mut String) {
        let on = self.hover == Hit::Close;
        let (fill, edge, x) = if on { ("#fff", "1", "#000") } else { ("#050505", ".38", "#e8e8e8") };
        let opacity = if self.can_close() { 1.0 } else { 0.35 };
        let c = CLOSE;
        let _ = writeln!(
            s,
            r##"<g opacity="{opacity}"><polygon points="{p}" fill="{fill}" stroke="#fff" stroke-opacity="{edge}"/>
<path d="M{a} {b} L{e} {f} M{e} {b} L{a} {f}" stroke="{x}" stroke-width="1.4"/></g>"##,
            p = cut(c.x + 0.5, c.y + 0.5, c.w - 1.0, c.h - 1.0, 6.5),
            a = c.x + 9.0,
            b = c.y + 9.0,
            e = c.x + 19.0,
            f = c.y + 19.0,
        );
    }

    fn middle(&self, s: &mut String, t: &Text) {
        // the wordmark, 200 wide, centred
        let _ = writeln!(s, r##"<g transform="translate(80 58) scale({})">{}</g>"##, 200.0 / 260.0, wordmark());
        let version = format!("VERSION {}", self.version);
        s.push_str(&text(&version, 180.0, 168.0, MONO, 9.5, 400, 0.14, MUTED, "middle"));

        let m = MAIN;
        let (cx, cy) = (m.x + m.w / 2.0, m.y + m.h / 2.0);
        let shape = cut(m.x, m.y, m.w, m.h, 12.0);
        match self.phase {
            Phase::Installing => {
                let fill_w = m.w * self.pct.clamp(0.0, 100.0) / 100.0;
                let label = format!("{}%", self.pct.floor() as u32);
                let _ = write!(
                    s,
                    r##"<clipPath id="done"><rect x="{x}" y="{y}" width="{fill_w}" height="{h}"/></clipPath>
<clipPath id="rest"><rect x="{rx}" y="{y}" width="{rw}" height="{h}"/></clipPath>
<polygon points="{outline}" fill="#050505" stroke="#fff" stroke-opacity=".38"/>
<polygon points="{shape}" fill="#fff" clip-path="url(#done)"/>
<g clip-path="url(#rest)">{white}</g><g clip-path="url(#done)">{black}</g>
"##,
                    x = m.x,
                    y = m.y,
                    h = m.h,
                    rx = m.x + fill_w,
                    rw = m.w - fill_w,
                    outline = cut(m.x + 0.5, m.y + 0.5, m.w - 1.0, m.h - 1.0, 11.5),
                    white = text(&label, cx, cy, WIDE, 12.0, 400, 0.2, "#fff", "middle"),
                    black = text(&label, cx, cy, WIDE, 12.0, 400, 0.2, "#000", "middle"),
                );
            }
            phase => {
                let label = match phase {
                    Phase::Done => t.launch,
                    Phase::Error(_) => t.retry,
                    _ => t.install,
                };
                let fill = match (self.hover == Hit::Main, self.pressed == Hit::Main) {
                    (true, true) => "#bdbdbd",
                    (true, false) => "#d6d6d6",
                    _ => "#fff",
                };
                let _ = writeln!(
                    s,
                    r##"<polygon points="{shape}" fill="{fill}"/>{}"##,
                    text(label, cx, cy, WIDE, 12.0, 400, 0.24, "#000", "middle")
                );
            }
        }

        // status line
        let y = 278.0;
        match self.phase {
            Phase::Error(code) => {
                let status = if code < 0 { t.not_started.to_string() } else { format!("{} {code}", t.aborted) };
                let pill_w = 7.0 + mono_width(t.error, 9.0, 0.14) + 1.26 + 10.0;
                let total = pill_w + 10.0 + mono_width(&status, 9.5, 0.14);
                let x0 = 180.0 - total / 2.0;
                let _ = writeln!(
                    s,
                    r##"<polygon points="{x0},{t0} {r},{t0} {rb},{b0} {x0},{b0}" fill="url(#hz)"/>{}{}"##,
                    text(t.error, x0 + 7.0, y, MONO, 9.0, 700, 0.14, "#fff", "start"),
                    text(&status, x0 + pill_w + 10.0, y, MONO, 9.5, 400, 0.14, MUTED, "start"),
                    t0 = y - 8.0,
                    b0 = y + 8.0,
                    r = x0 + pill_w,
                    rb = x0 + pill_w - 6.0,
                );
            }
            phase => {
                let status = match phase {
                    Phase::Installing => t.copying,
                    Phase::Done => t.done,
                    _ if self.dir_denied => t.denied,
                    _ => t.ready,
                };
                s.push_str(&text(status, 180.0, y, MONO, 9.5, 400, 0.14, MUTED, "middle"));
            }
        }
        self.folder_line(s);
    }

    /// The install folder as it is spelled (paths are not capitals); underlined while it can be changed.
    fn folder_line(&self, s: &mut String) {
        let f = FOLDER;
        let cy = f.y + f.h / 2.0;
        let size = 9.0;
        let path = shorten(&self.dir, (f.w / (size * 0.6)) as usize);
        let (color, underline) = match (self.folder_open(), self.hover == Hit::Folder) {
            (true, true) => ("#fff", true),
            (true, false) => ("#b0b0b0", true),
            _ => ("#4a4a4a", false),
        };
        s.push_str(&text(&xml(&path), 180.0, cy, MONO, size, 400, 0.0, color, "middle"));
        if underline {
            let w = path.chars().count() as f32 * size * 0.6;
            let _ = writeln!(
                s,
                r##"<rect x="{}" y="{}" width="{w}" height="1" fill="{color}" fill-opacity=".6"/>"##,
                180.0 - w / 2.0,
                cy + 6.5,
            );
        }
    }

    fn bottom_bar(&self, s: &mut String) {
        let l = LANG;
        let cy = l.y + l.h / 2.0;
        let half = l.w / 2.0;
        let opacity = if self.lang_locked() { 0.4 } else { 1.0 };
        let _ = write!(s, r##"<g opacity="{opacity}"><g clip-path="url(#lg)">"##);
        for (lang, hit, x) in [(Lang::De, Hit::De, l.x), (Lang::En, Hit::En, l.x + half)] {
            if self.lang == lang {
                let _ = write!(s, r##"<rect x="{x}" y="{}" width="{half}" height="{}" fill="#fff"/>"##, l.y, l.h);
            } else if self.hover == hit {
                let _ = write!(
                    s,
                    r##"<rect x="{x}" y="{}" width="{half}" height="{}" fill="#fff" fill-opacity=".08"/>"##,
                    l.y, l.h
                );
            }
        }
        let _ = write!(
            s,
            r##"</g><polygon points="{}" fill="none" stroke="#fff" stroke-opacity=".16"/>"##,
            cut(l.x + 0.5, l.y + 0.5, l.w - 1.0, l.h - 1.0, 5.5)
        );
        for (lang, hit, label, x) in [(Lang::De, Hit::De, "DE", l.x), (Lang::En, Hit::En, "EN", l.x + half)] {
            let color = if self.lang == lang {
                "#000"
            } else if self.hover == hit {
                "#fff"
            } else {
                MUTED
            };
            s.push_str(&text(label, x + half / 2.0, cy, MONO, 9.0, 700, 0.14, color, "middle"));
        }
        s.push_str("</g>\n");
        let step = match self.phase {
            Phase::Idle => "01 / 03",
            Phase::Done => "03 / 03",
            _ => "02 / 03",
        };
        s.push_str(&text(step, SIDE - 18.0, cy, MONO, 9.0, 400, 0.14, MUTED, "end"));
    }
}

/// The content of branding/wordmark-dark.svg (260 x 114, text as outlines), without its <svg> element.
fn wordmark() -> &'static str {
    const SVG: &str = include_str!("../../../branding/wordmark-dark.svg");
    let start = SVG.find("<svg").and_then(|i| SVG[i..].find('>').map(|j| i + j + 1)).expect("wordmark <svg>");
    let end = SVG.rfind("</svg>").expect("wordmark </svg>");
    &SVG[start..end]
}

/// `s` in at most `max` characters: the middle gives way to "…" (the drive and the last folders stay).
fn shorten(s: &str, max: usize) -> String {
    let c: Vec<char> = s.chars().collect();
    if c.len() <= max {
        return s.to_string();
    }
    let head = (max - 1) / 3;
    let tail = max - 1 - head;
    format!("{}…{}", c[..head].iter().collect::<String>(), c[c.len() - tail..].iter().collect::<String>())
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Points of a rectangle with its top-right corner cut by `c`.
fn cut(x: f32, y: f32, w: f32, h: f32, c: f32) -> String {
    format!("{x},{y} {},{y} {},{} {},{} {x},{}", x + w - c, x + w, y + c, x + w, y + h, y + h)
}

/// Width of upper-case text in JetBrains Mono (every glyph is 0.6 em), letter spacing after each glyph but the last.
fn mono_width(s: &str, size: f32, spacing_em: f32) -> f32 {
    let n = s.chars().count() as f32;
    n * size * 0.6 + (n - 1.0).max(0.0) * size * spacing_em
}

/// One line of capitals, vertically centred on `cy` (cap height: Michroma 0.75 em, JetBrains Mono 0.73 em).
/// With letter spacing the run carries the spacing after its last glyph too; centred text is moved by half of it,
/// like the design's padding-left.
#[allow(clippy::too_many_arguments)]
fn text(
    s: &str,
    x: f32,
    cy: f32,
    family: &str,
    size: f32,
    weight: u16,
    spacing_em: f32,
    fill: &str,
    anchor: &str,
) -> String {
    let cap = if family == WIDE { 0.75 } else { 0.73 };
    let ls = size * spacing_em;
    let x = match anchor {
        "middle" => x + ls / 2.0,
        "end" => x + ls,
        _ => x,
    };
    format!(
        r##"<text x="{x}" y="{y}" font-family="{family}" font-size="{size}" font-weight="{weight}" letter-spacing="{ls}" fill="{fill}" text-anchor="{anchor}">{s}</text>
"##,
        y = cy + size * cap / 2.0,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ui(phase: Phase) -> Ui {
        Ui {
            phase,
            lang: Lang::De,
            pct: 42.0,
            hover: Hit::None,
            pressed: Hit::None,
            demo: true,
            version: "2.1.0",
            dir: r"C:\Users\Jo & Co\AppData\Local\Some very long folder name\Deck Studio".into(),
            dir_free: true,
            dir_denied: false,
        }
    }

    #[test]
    fn hits() {
        let u = ui(Phase::Idle);
        assert_eq!(u.hit(330.0, 30.0), Hit::Close);
        assert_eq!(u.hit(180.0, 230.0), Hit::Main);
        assert_eq!(u.hit(25.0, 333.0), Hit::De);
        assert_eq!(u.hit(70.0, 333.0), Hit::En);
        assert_eq!(u.hit(100.0, 30.0), Hit::Drag);
        assert_eq!(u.hit(180.0, 299.0), Hit::Folder);
        // the cut corner and the shadow are not part of the window
        assert_eq!(u.hit(355.0, 3.0), Hit::None);
        assert_eq!(u.hit(-5.0, 100.0), Hit::None);
    }

    #[test]
    fn installing_locks_buttons() {
        let u = ui(Phase::Installing);
        assert_eq!(u.hit(330.0, 30.0), Hit::Drag);
        assert_eq!(u.hit(180.0, 230.0), Hit::Drag);
        assert_eq!(u.hit(25.0, 333.0), Hit::Drag);
        assert_eq!(u.hit(180.0, 299.0), Hit::Drag);
    }

    #[test]
    fn folder_locked_over_an_install() {
        let mut u = ui(Phase::Idle);
        u.dir_free = false;
        assert_eq!(u.hit(180.0, 299.0), Hit::Drag);
    }

    #[test]
    fn shortens_paths() {
        assert_eq!(shorten(r"C:\a", 10), r"C:\a");
        let s = shorten(r"C:\Users\someone\AppData\Local\Deck Studio", 20);
        assert_eq!(s.chars().count(), 20);
        assert!(s.starts_with(r"C:\Use") && s.ends_with("Deck Studio"));
    }

    #[test]
    fn svg_parses_in_every_phase() {
        for phase in [Phase::Idle, Phase::Installing, Phase::Done, Phase::Error(2), Phase::Error(-1)] {
            for lang in [Lang::De, Lang::En] {
                let mut u = ui(phase);
                u.lang = lang;
                u.dir_denied = phase == Phase::Idle;
                let svg = u.svg();
                resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default())
                    .unwrap_or_else(|e| panic!("{phase:?} {lang:?}: {e}\n{svg}"));
            }
        }
    }
}
