//! The installed games, for the action "Spiel starten" (`{"type": "game", "game": "steam:1454400", "name": …}`).
//!
//! Read from what the launchers keep on disk: Steam (`appmanifest_*.acf` of every library), Epic (manifests in
//! ProgramData), GOG (registry), RecompLauncher (`library.json`) and Prism Launcher (one `instance.cfg` per Minecraft
//! instance). The config only holds the id. What gets started always comes from the list read here, so an imported profile can not bring a command along.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use anyhow::anyhow;
use parking_lot::Mutex;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use regex::Regex;
use serde_json::{Value, json};
use winreg::RegKey;
use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

use crate::{game, images, win};

/// How long a list that was read is good for (a deck page or the editor asks for many games at once).
const FRESH: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq)]
enum Start {
    /// a link the launcher handles
    Link(String),
    Exe {
        args: String,
        dir: Option<PathBuf>,
    },
    /// a Minecraft instance: `exe` is the launcher, the game itself runs in some Java
    Prism {
        instance: PathBuf,
        icon: Option<PathBuf>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Game {
    /// `<source>:<id there>`
    pub id: String,
    pub name: String,
    pub source: &'static str,
    /// the game's folder, None if not known
    dir: Option<PathBuf>,
    exe: Option<PathBuf>,
    start: Start,
}

fn text(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").trim().to_string()
}

/// A folder that can be told apart from others: a whole drive is not a game's folder.
fn folder(p: &str) -> Option<PathBuf> {
    let p = PathBuf::from(p.replace('/', r"\").trim_end_matches('\\'));
    (p.is_absolute() && p.file_name().is_some()).then_some(p)
}

// ---------- Steam ----------

/// The `"key" "value"` pairs of a VDF text in order, nesting ignored.
fn vdf(t: &str) -> Vec<(String, String)> {
    static PAIR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?m)^[ \t]*"([^"\r\n]*)"[ \t]+"((?:[^"\\\r\n]|\\.)*)"#).expect("regex"));
    static ESC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\(.)").expect("regex"));
    PAIR.captures_iter(t).map(|c| (c[1].to_lowercase(), ESC.replace_all(&c[2], "$1").into_owned())).collect()
}

fn steam_dir() -> Option<PathBuf> {
    let user =
        || RegKey::predef(HKEY_CURRENT_USER).open_subkey(r"Software\Valve\Steam").ok()?.get_value("SteamPath").ok();
    let all = || {
        let k = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(r"SOFTWARE\WOW6432Node\Valve\Steam").ok()?;
        k.get_value("InstallPath").ok()
    };
    user().or_else(all).and_then(|p: String| folder(&p)).filter(|p| p.is_dir())
}

/// The game of an `appmanifest_*.acf` in the library folder `apps` (`…\steamapps`).
fn steam_game(acf: &str, apps: &Path) -> Option<Game> {
    let pairs = vdf(acf);
    // the first one: further down the same names appear again for parts of the game
    let get = |k: &str| pairs.iter().find(|(n, _)| n == k).map_or("", |(_, v)| v.as_str());
    let (id, name, sub) = (get("appid"), get("name"), get("installdir"));
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) || name.is_empty() || sub.is_empty() {
        return None;
    }
    // 4 = fully installed. An update takes that away for a while, the build id is only 0 before the first download
    let flags: u32 = get("stateflags").parse().unwrap_or(0);
    if flags & 4 == 0 && matches!(get("buildid"), "" | "0") {
        return None;
    }
    let dir = apps.join("common").join(sub);
    if game::is_tool(&format!(r"{}\", dir.display())) {
        return None;
    }
    Some(Game {
        id: format!("steam:{id}"),
        name: name.to_string(),
        source: "Steam",
        dir: Some(dir),
        exe: None,
        start: Start::Link(format!("steam://rungameid/{id}")),
    })
}

fn steam() -> Vec<Game> {
    let Some(root) = steam_dir() else { return Vec::new() };
    let main = root.join("steamapps");
    let mut libs = vec![main.clone()];
    if let Ok(t) = std::fs::read_to_string(main.join("libraryfolders.vdf")) {
        libs.extend(vdf(&t).into_iter().filter(|(k, _)| k == "path").map(|(_, p)| PathBuf::from(p).join("steamapps")));
    }
    let mut out = Vec::new();
    for lib in libs {
        for f in std::fs::read_dir(&lib).into_iter().flatten().flatten() {
            let n = f.file_name().to_string_lossy().to_lowercase();
            if n.starts_with("appmanifest_") && n.ends_with(".acf") {
                out.extend(std::fs::read(f.path()).ok().and_then(|b| steam_game(&String::from_utf8_lossy(&b), &lib)));
            }
        }
    }
    out
}

/// A picture from Steam's cache. The files lie in the game's folder there or, newer, each in a folder of its own.
fn steam_picture(cache: &Path, names: &[&str]) -> Option<Vec<u8>> {
    let mut dirs = vec![cache.to_path_buf()];
    dirs.extend(std::fs::read_dir(cache).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
    names.iter().find_map(|n| dirs.iter().find_map(|d| std::fs::read(d.join(n)).ok()))
}

// ---------- Epic ----------

fn epic_game(m: &Value) -> Option<Game> {
    let app = text(m, "AppName");
    let name = text(m, "DisplayName");
    let main = text(m, "MainGameAppName");
    let is_game = m["AppCategories"].as_array().is_some_and(|c| c.iter().any(|x| x == "games"));
    // add-ons have a manifest of their own that names the main game
    if app.is_empty() || name.is_empty() || !is_game || (!main.is_empty() && main != app) {
        return None;
    }
    if m["bIsIncompleteInstall"] == true {
        return None;
    }
    let dir = folder(&text(m, "InstallLocation"))?;
    let exe = Some(text(m, "LaunchExecutable")).filter(|e| !e.is_empty()).map(|e| dir.join(e.replace('/', r"\")));
    let ids = [text(m, "CatalogNamespace"), text(m, "CatalogItemId"), app.clone()];
    let ids = if ids.iter().any(String::is_empty) { app.clone() } else { ids.join(":") };
    let link = format!(
        "com.epicgames.launcher://apps/{}?action=launch&silent=true",
        utf8_percent_encode(&ids, NON_ALPHANUMERIC)
    );
    Some(Game { id: format!("epic:{app}"), name, source: "Epic Games", dir: Some(dir), exe, start: Start::Link(link) })
}

fn epic() -> Vec<Game> {
    let Some(data) = std::env::var_os("ProgramData") else { return Vec::new() };
    let dir = Path::new(&data).join(r"Epic\EpicGamesLauncher\Data\Manifests");
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|f| f.path().extension().is_some_and(|e| e.eq_ignore_ascii_case("item")))
        .filter_map(|f| epic_game(&serde_json::from_slice(&std::fs::read(f.path()).ok()?).ok()?))
        .collect()
}

// ---------- GOG ----------

/// `get`: a value of the game's registry key, "" if it is not there.
fn gog_game(id: &str, get: impl Fn(&str) -> String) -> Option<Game> {
    let (name, exe) = (get("gameName"), get("exe"));
    // an add-on belongs to another game
    if name.is_empty() || exe.is_empty() || !get("dependsOn").is_empty() {
        return None;
    }
    let dir = folder(&get("path"));
    Some(Game {
        id: format!("gog:{id}"),
        name,
        source: "GOG",
        start: Start::Exe { args: get("launchParam"), dir: folder(&get("workingDir")).or_else(|| dir.clone()) },
        dir,
        exe: Some(PathBuf::from(exe.trim_matches('"'))),
    })
}

fn gog() -> Vec<Game> {
    let Ok(k) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(r"SOFTWARE\WOW6432Node\GOG.com\Games") else {
        return Vec::new();
    };
    k.enum_keys()
        .flatten()
        .filter_map(|id| {
            let g = k.open_subkey(&id).ok()?;
            gog_game(&id, |f| g.get_value::<String, _>(f).unwrap_or_default().trim().to_string())
        })
        // what was deleted by hand stays in the registry
        .filter(|g| g.exe.as_ref().is_some_and(|e| e.is_file()))
        .collect()
}

// ---------- RecompLauncher ----------

fn recomp(library: &Value) -> Vec<Game> {
    let games = library["installed"].as_object();
    games
        .into_iter()
        .flatten()
        .filter_map(|(id, g)| {
            let exe = PathBuf::from(text(g, "exe").replace('/', r"\"));
            let name = Some(text(g, "name")).filter(|n| !n.is_empty()).unwrap_or_else(|| id.clone());
            exe.is_absolute().then(|| Game {
                id: format!("recomp:{id}"),
                name,
                source: "RecompLauncher",
                dir: folder(&text(g, "path")),
                start: Start::Exe { args: String::new(), dir: exe.parent().map(Path::to_path_buf) },
                exe: Some(exe),
            })
        })
        .collect()
}

// ---------- Prism Launcher ----------

/// A value of Prism's INI files: maybe in quotes, with backslash escapes.
fn ini(t: &str, key: &str) -> Option<String> {
    let v = t.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('='))?.trim();
    let v = v.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(v);
    let mut out = String::new();
    let mut c = v.chars().peekable();
    while let Some(ch) = c.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match c.next() {
            Some('x') => {
                let mut n = 0;
                for _ in 0..4 {
                    let Some(d) = c.peek().and_then(|d| d.to_digit(16)) else { break };
                    n = n * 16 + d;
                    c.next();
                }
                out.extend(char::from_u32(n));
            }
            Some('n' | 'r' | 't') => out.push(' '),
            Some(o) => out.push(o),
            None => {}
        }
    }
    Some(out.trim().to_string()).filter(|v| !v.is_empty())
}

/// prismlauncher.exe: the one that handles its links, else where the installer put it.
fn prism_exe() -> Option<PathBuf> {
    let link = || {
        let k =
            RegKey::predef(HKEY_CURRENT_USER).open_subkey(r"Software\Classes\prismlauncher\shell\open\command").ok()?;
        let c: String = k.get_value("").ok()?;
        c.strip_prefix('"')?.split('"').next().map(PathBuf::from)
    };
    let setup = |root| {
        let k = RegKey::predef(root).open_subkey(r"Software\PrismLauncher").ok()?;
        let d: String = k.get_value("InstallDir").ok()?;
        Some(Path::new(&d).join("prismlauncher.exe"))
    };
    [link(), setup(HKEY_CURRENT_USER), setup(HKEY_LOCAL_MACHINE)].into_iter().flatten().find(|p| p.is_file())
}

/// The instances of the launcher `exe` with its data in `data`.
fn prism_games(exe: &Path, data: &Path) -> Vec<Game> {
    let cfg = std::fs::read_to_string(data.join("prismlauncher.cfg")).unwrap_or_default();
    // both can also be absolute, `join` then takes that
    let place = |key: &str, default: &str| data.join(ini(&cfg, key).unwrap_or(default.into()).replace('/', r"\"));
    let icons: Vec<PathBuf> =
        std::fs::read_dir(place("IconsDir", "icons")).into_iter().flatten().flatten().map(|e| e.path()).collect();
    let mut out = Vec::new();
    for e in std::fs::read_dir(place("InstanceDir", "instances")).into_iter().flatten().flatten() {
        let folder = e.file_name().to_string_lossy().into_owned();
        // unfinished downloads
        if folder.starts_with('.') || folder.starts_with("_LAUNCHER_TEMP") {
            continue;
        }
        let Ok(t) = std::fs::read(e.path().join("instance.cfg")) else { continue };
        let t = String::from_utf8_lossy(&t);
        // the icons that come with the launcher are not files
        let icon = ini(&t, "iconKey").and_then(|k| {
            icons.iter().find(|p| [p.file_name(), p.file_stem()].contains(&Some(std::ffi::OsStr::new(&k)))).cloned()
        });
        out.push(Game {
            id: format!("prism:{folder}"),
            name: ini(&t, "name").unwrap_or(folder),
            source: "Prism Launcher",
            dir: None,
            exe: Some(exe.to_path_buf()),
            start: Start::Prism { instance: e.path(), icon },
        });
    }
    // copies often keep the name, only their folders differ
    let names: Vec<String> = out.iter().map(|g| g.name.clone()).collect();
    for g in &mut out {
        if names.iter().filter(|n| **n == g.name).count() > 1 {
            g.name = g.id["prism:".len()..].to_string();
        }
    }
    out
}

fn prism() -> Vec<Game> {
    let Some(exe) = prism_exe() else { return Vec::new() };
    let here = exe.parent().filter(|d| d.join("portable.txt").is_file()).map(Path::to_path_buf);
    prism_games(&exe, &here.unwrap_or_else(|| crate::paths::roaming_appdata().join("PrismLauncher")))
}

/// Is `cmd` the command line of the Minecraft of `instance`? Java gets the folder of its native libraries there.
fn runs_instance(cmd: &str, instance: &Path) -> bool {
    let norm = |s: &str| s.to_lowercase().replace('/', r"\");
    norm(cmd).contains(&format!(r"{}\", norm(&instance.to_string_lossy())))
}

// ---------- all ----------

/// Every installed game by source and name.
pub fn list() -> Vec<Game> {
    static CACHE: Mutex<Option<(Instant, Vec<Game>)>> = Mutex::new(None);
    let mut c = CACHE.lock();
    if let Some((t, l)) = &*c
        && t.elapsed() < FRESH
    {
        return l.clone();
    }
    let mut l = steam();
    l.extend(epic());
    l.extend(gog());
    l.extend(recomp(&game::recomp_library()).into_iter().filter(|g| g.exe.as_ref().is_some_and(|e| e.is_file())));
    l.extend(prism());
    l.sort_by_cached_key(|g| (g.source != "Steam", g.source, g.name.to_lowercase(), g.id.clone()));
    // the main library is also in the list of libraries
    l.dedup_by(|a, b| a.id == b.id);
    *c = Some((Instant::now(), l.clone()));
    l
}

fn find(id: &str) -> Option<Game> {
    list().into_iter().find(|g| g.id == id)
}

impl Game {
    fn is_process(&self, pid: u32) -> bool {
        let Some(path) = win::exe_of_pid(pid) else { return false };
        match &self.start {
            Start::Prism { instance, .. } => {
                let java = path.file_stem().is_some_and(|s| s.to_string_lossy().to_lowercase().starts_with("java"));
                java && win::command_line(pid).is_some_and(|c| runs_instance(&c, instance))
            }
            _ => self.owns(&path),
        }
    }

    /// Is `path` a program of this game?
    fn owns(&self, path: &Path) -> bool {
        let low = path.to_string_lossy().to_lowercase();
        self.exe.as_ref().is_some_and(|e| win::same_file(e, path))
            || self.dir.as_ref().is_some_and(|d| low.starts_with(&format!(r"{}\", d.to_string_lossy().to_lowercase())))
    }

    /// For the automatic profile switch: any program of the game's folder (ends in `\`), else its exe.
    fn app(&self) -> String {
        // all instances run in the same Java, its path does not tell which one
        if matches!(self.start, Start::Prism { .. }) {
            return String::new();
        }
        match (&self.dir, &self.exe) {
            (dir, Some(e)) if dir.as_ref().is_none_or(|d| !e.starts_with(d)) => e.to_string_lossy().into_owned(),
            (Some(d), _) => format!(r"{}\", d.display()),
            _ => String::new(),
        }
    }

    /// The cover, else the icon of the exe. `wide`: for the wide key.
    fn picture(&self, wide: bool) -> Option<Vec<u8>> {
        let cover = self.id.strip_prefix("steam:").and_then(|id| {
            let cache = steam_dir()?.join(r"appcache\librarycache").join(id);
            let tall = ["library_600x900.jpg", "library_capsule.jpg"];
            let flat = ["library_header.jpg", "header.jpg"];
            let names = if wide { [flat, tall].concat() } else { [tall, flat].concat() };
            steam_picture(&cache, &names)
        });
        let icon = || match &self.start {
            Start::Prism { icon: Some(p), .. } => {
                let d = std::fs::read(p).ok()?;
                if images::is_svg(&d) {
                    images::render_image(&d, images::ICON)
                } else {
                    images::decode(&d).ok().map(|_| d)
                }
            }
            _ => None,
        };
        cover.or_else(icon).or_else(|| Some(images::encode_png(&win::file_icon(self.exe.as_ref()?)?)))
    }
}

/// For the editor.
pub fn listing() -> Value {
    let games: Vec<Value> =
        list().iter().map(|g| json!({"id": g.id, "name": g.name, "source": g.source, "app": g.app()})).collect();
    json!({"games": games})
}

/// The picture for a key. A tall cover is cut at the bottom: the title is at the top more often than not.
pub fn picture(id: &str, wide: bool) -> anyhow::Result<Vec<u8>> {
    let none = || anyhow!(i18n::tr("Zu diesem Spiel gibt es kein Bild"));
    let data = find(id).and_then(|g| g.picture(wide)).ok_or_else(none)?;
    let img = images::decode(&data)?;
    let (w, h) = (img.width(), img.height());
    Ok(if h > w { images::encode_png(&img.crop_imm(0, 0, w, w).to_rgba8()) } else { data })
}

/// Start the game, or bring it to the front if it is already running.
pub fn start(id: &str, name: &str) -> Result<(), String> {
    if id.is_empty() {
        return Ok(());
    }
    let g = find(id).ok_or_else(|| i18n::trf!("{} ist nicht installiert", if name.is_empty() { id } else { name }))?;
    let running = win::windows().into_iter().find(|(pid, _)| g.is_process(*pid));
    if let Some((pid, _)) = running {
        // never a second copy, even if Windows keeps the window in the back
        win::to_front(pid);
        return Ok(());
    }
    let exe = g.exe.as_deref().unwrap_or(Path::new("")).to_string_lossy();
    match &g.start {
        Start::Prism { instance, .. } => {
            // the launcher knows an instance by its folder; a file name has no quotes on Windows
            let folder = instance.file_name().unwrap_or_default().to_string_lossy();
            win::shell_open(&exe, Some(&format!("--launch \"{folder}\"")))
        }
        Start::Link(l) => win::shell_open(l, None),
        Start::Exe { args, dir } => win::shell_open_in(&exe, (!args.is_empty()).then_some(args), dir.as_deref()),
    }
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACF: &str = "\"AppState\"\n{\n\t\"appid\"\t\t\"12\"\n\t\"name\"\t\t\"The \\\"Game\\\"\"\n\t\"StateFlags\"\t\t\"4\"\n\t\"installdir\"\t\t\"Game\"\n\t\"buildid\"\t\t\"7\"\n\t\"UserConfig\"\n\t{\n\t\t\"name\"\t\t\"other\"\n\t}\n}\n";

    #[test]
    fn steam_manifests() {
        let lib = Path::new(r"E:\SteamLibrary\steamapps");
        let g = steam_game(ACF, lib).unwrap();
        assert_eq!((g.id.as_str(), g.name.as_str()), ("steam:12", "The \"Game\""));
        assert_eq!(g.start, Start::Link("steam://rungameid/12".into()));
        assert_eq!(g.app(), r"E:\SteamLibrary\steamapps\common\Game\");
        assert!(g.owns(Path::new(r"e:\steamlibrary\steamapps\common\game\bin\x.exe")));
        assert!(!g.owns(Path::new(r"E:\SteamLibrary\steamapps\common\Game 2\x.exe")));
        // updating: still installed. First download: not yet
        let updating = ACF.replace("\"StateFlags\"\t\t\"4\"", "\"StateFlags\"\t\t\"1026\"");
        assert!(steam_game(&updating, lib).is_some());
        assert!(steam_game(&updating.replace("\"7\"", "\"0\""), lib).is_none());
        assert!(steam_game(&ACF.replace("\"12\"", "\"12&x\""), lib).is_none());
        assert!(steam_game(&ACF.replace("\"Game\"\n", "\"Steamworks Shared\"\n"), lib).is_none());
        let libs = vdf("\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\\\Steam\"\n\t}\n}");
        assert_eq!(libs, [("path".to_string(), r"C:\Steam".to_string())]);
    }

    #[test]
    fn epic_manifests() {
        let m = json!({
            "AppName": "Fern", "DisplayName": "Some Game", "MainGameAppName": "Fern", "AppCategories": ["public", "games"],
            "CatalogNamespace": "ns", "CatalogItemId": "it", "InstallLocation": "D:/Epic/SomeGame",
            "LaunchExecutable": "Bin/Game.exe", "bIsIncompleteInstall": false,
        });
        let g = epic_game(&m).unwrap();
        assert_eq!(
            g.start,
            Start::Link("com.epicgames.launcher://apps/ns%3Ait%3AFern?action=launch&silent=true".into())
        );
        assert!(g.owns(Path::new(r"D:\Epic\SomeGame\Bin\Game.exe")));
        for (k, v) in [
            ("MainGameAppName", json!("Other")),
            ("AppCategories", json!(["plugins"])),
            ("bIsIncompleteInstall", json!(true)),
        ] {
            let mut m = m.clone();
            m[k] = v;
            assert_eq!(epic_game(&m), None, "{k}");
        }
    }

    #[test]
    fn gog_and_recomp() {
        let get = |dlc: &'static str| {
            move |k: &str| {
                match k {
                    "gameName" => "Witch",
                    "exe" => r"D:\GOG\Witch\w.exe",
                    "path" => r"D:\GOG\Witch",
                    "launchParam" => "-x",
                    "dependsOn" => dlc,
                    _ => "",
                }
                .to_string()
            }
        };
        let g = gog_game("5", get("")).unwrap();
        assert_eq!(g.start, Start::Exe { args: "-x".into(), dir: Some(r"D:\GOG\Witch".into()) });
        assert!(gog_game("5", get("4")).is_none());

        let l = recomp(&json!({"installed": {
            "z": {"name": "Zelda", "path": r"D:\Recomps\z", "exe": r"E:\Other\z.exe"},
            "drive": {"path": r"E:\", "exe": "E:/drive.exe"},
            "none": {},
        }}));
        assert_eq!(l.len(), 2);
        let z = l.iter().find(|g| g.id == "recomp:z").unwrap();
        // the exe lies outside of the folder: the profile switch needs the exe
        assert_eq!(z.app(), r"E:\Other\z.exe");
        assert!(z.owns(Path::new(r"e:\other\Z.exe")) && z.owns(Path::new(r"D:\Recomps\z\tool.exe")));
        let d = l.iter().find(|g| g.id == "recomp:drive").unwrap();
        assert!(d.name == "drive" && d.dir.is_none() && !d.owns(Path::new(r"E:\x.exe")));
    }

    #[test]
    fn prism_instances() {
        let data = std::env::temp_dir().join(format!("deckd-prism-{}", std::process::id()));
        let inst = |folder: &str, cfg: &str| {
            let d = data.join("inst").join(folder);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("instance.cfg"), cfg).unwrap();
        };
        std::fs::create_dir_all(data.join("icons")).unwrap();
        std::fs::write(data.join("icons").join("pack.v1.png"), "x").unwrap();
        std::fs::write(data.join("prismlauncher.cfg"), "[General]\r\nInstanceDir=inst\r\nMoveInstanceDir=no\r\n")
            .unwrap();
        inst("1.21", "[General]\niconKey=pack.v1\nname=\"A, \\\"b\\\" \\xe4\"\n");
        inst("Copy", "name=Same\n");
        inst("Same", "name=Same\n");
        inst(".tmp", "name=x\n");
        std::fs::create_dir_all(data.join("inst").join("empty")).unwrap();
        let mut l = prism_games(Path::new(r"C:\P\prismlauncher.exe"), &data);
        std::fs::remove_dir_all(&data).unwrap();
        l.sort_by(|a, b| a.id.cmp(&b.id));
        let got: Vec<_> = l.iter().map(|g| (g.id.as_str(), g.name.as_str())).collect();
        assert_eq!(got, [("prism:1.21", "A, \"b\" ä"), ("prism:Copy", "Copy"), ("prism:Same", "Same")]);
        assert!(matches!(&l[0].start, Start::Prism { icon: Some(p), .. } if p.ends_with("pack.v1.png")));
        assert!(l.iter().all(|g| g.app().is_empty()));
        let cmd = r#""C:\java\javaw.exe" "-Djava.library.path=C:/Prism/instances/1.21/natives" X"#;
        assert!(runs_instance(cmd, Path::new(r"c:\prism\Instances\1.21")));
        assert!(!runs_instance(cmd, Path::new(r"c:\prism\instances\1.2")));
    }

    #[test]
    fn unknown_game_is_an_error() {
        assert!(start("steam:none", "Foo").unwrap_err().contains("Foo"));
        assert!(start("", "").is_ok());
    }

    /// Starts the game in GAME_ID, puts another window in front, starts it again, then ends it:
    /// `GAME_ID="prism:x" cargo test -p deckd start_live -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn start_live() {
        let id = std::env::var("GAME_ID").unwrap();
        let g = find(&id).unwrap();
        let running = || win::windows().into_iter().find(|(p, _)| g.is_process(*p));
        assert!(running().is_none(), "already running");
        let before = win::foreground_pid().unwrap();
        start(&id, "").unwrap();
        let t = Instant::now();
        while running().is_none() && t.elapsed() < Duration::from_secs(100) {
            std::thread::sleep(Duration::from_millis(500));
        }
        let (pid, title) = running().expect("no window");
        println!("{title} after {:?}", t.elapsed());
        std::thread::sleep(Duration::from_secs(8));
        win::to_front(before);
        std::thread::sleep(Duration::from_secs(1));
        let behind = win::foreground_pid() != Some(pid);
        start(&id, "").unwrap();
        std::thread::sleep(Duration::from_secs(1));
        let front = win::foreground_pid() == Some(pid);
        std::process::Command::new("taskkill").args(["/PID", &pid.to_string()]).status().unwrap();
        assert!(behind && front, "behind {behind}, front {front}");
    }

    /// The games of this computer: `cargo test -p deckd games_live -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn games_live() {
        for g in list() {
            println!("{} | {} | {} | picture {:?}", g.id, g.name, g.app(), picture(&g.id, false).map(|p| p.len()).ok());
        }
    }
}
