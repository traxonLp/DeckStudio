//! The running game and how long it has been running (`game` source of displays).
//!
//! A game is a program with a visible window that Windows itself knows as a game (Game Bar keeps a list in the
//! registry), that lies in the folder of a game store or that RecompLauncher has installed. A display can name the program instead (`exe`), for
//! games that are found neither way. The time counts from the start of the process, so it is right even if the
//! display is opened later.

use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde_json::{Value, json};

use crate::win;

/// Folders of the stores: what follows is the game's own folder.
const STORES: [&str; 9] = [
    r"\steamapps\common\",
    r"\epic games\",
    r"\riot games\",
    r"\xboxgames\",
    r"\gog galaxy\games\",
    r"\gog games\",
    r"\ubisoft game launcher\games\",
    r"\ea games\",
    r"\origin games\",
];
/// In those folders, but not games.
const NOT_GAMES: [&str; 7] = [
    r"\epic games\launcher\",
    r"\epic games\directxredist\",
    r"\riot games\riot client\",
    r"\steamapps\common\wallpaper_engine\",
    r"\steamapps\common\steamworks shared\",
    r"\steamapps\common\steamvr\",
    r"\steamapps\common\soundpad\",
];

/// In a store library, but not a game (a folder ends in `\`).
pub fn is_tool(path: &str) -> bool {
    let low = path.to_ascii_lowercase();
    NOT_GAMES.iter().any(|n| low.contains(n))
}

/// The game's folder in a store library, as its name.
fn store_game(path: &str) -> Option<String> {
    if is_tool(path) {
        return None;
    }
    // ASCII only, so positions in `low` are positions in `path`
    let low = path.to_ascii_lowercase();
    STORES.iter().find_map(|s| {
        let rest = &path[low.find(s)? + s.len()..];
        rest.split_once('\\').map(|(dir, _)| dir.to_string())
    })
}

fn exe_name(path: &str) -> &str {
    path.rsplit('\\').next().unwrap_or(path)
}

fn stem(path: &str) -> String {
    Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A game installed by RecompLauncher. Its library can be anywhere, and the exe may lie outside the game's folder.
#[derive(Clone)]
struct Recomp {
    /// lower case, ending in `\`; empty = unknown
    dir: String,
    /// lower case
    exe: String,
    name: String,
}

/// The installed games in RecompLauncher's `library.json`.
fn recomp_games(library: &Value) -> Vec<Recomp> {
    let Some(games) = library["installed"].as_object() else { return Vec::new() };
    let path = |v: &Value| v.as_str().unwrap_or("").replace('/', r"\").to_lowercase();
    games
        .iter()
        .map(|(id, g)| {
            let dir = path(&g["path"]);
            // a whole drive is not a game's folder
            let dir = if Path::new(&dir).file_name().is_some() {
                format!(r"{}\", dir.trim_end_matches('\\'))
            } else {
                String::new()
            };
            let name = g["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(id).to_string();
            Recomp { dir, exe: path(&g["exe"]), name }
        })
        .collect()
}

#[derive(Clone, Default)]
struct Known {
    /// exe paths (lower case) Windows knows as games
    exes: HashSet<String>,
    recomp: Vec<Recomp>,
}

impl Known {
    fn recomp_name(&self, path: &str) -> Option<String> {
        let low = path.to_lowercase();
        // the exact exe first: it may lie in the folder of another game
        let by_exe = self.recomp.iter().find(|g| g.exe == low);
        by_exe
            .or_else(|| self.recomp.iter().find(|g| !g.dir.is_empty() && low.starts_with(&g.dir)))
            .map(|g| g.name.clone())
    }
}

/// RecompLauncher's `library.json` (Null without it).
pub fn recomp_library() -> Value {
    std::env::var_os("APPDATA")
        .and_then(|d| std::fs::read(Path::new(&d).join(r"com.recomplauncher.app\library.json")).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// The games Windows and RecompLauncher know, read again every minute.
fn known_games() -> Known {
    static CACHE: Mutex<Option<(Instant, Known)>> = Mutex::new(None);
    let mut c = CACHE.lock();
    if let Some((t, l)) = &*c
        && t.elapsed() < Duration::from_secs(60)
    {
        return l.clone();
    }
    let exes: HashSet<String> = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey(r"System\GameConfigStore\Children")
        .map(|k| {
            k.enum_keys()
                .flatten()
                .filter_map(|n| k.open_subkey(n).ok()?.get_value::<String, _>("MatchedExeFullPath").ok())
                .map(|p| p.to_lowercase())
                .collect()
        })
        .unwrap_or_default();
    let recomp = recomp_games(&recomp_library());
    let l = Known { exes, recomp };
    *c = Some((Instant::now(), l.clone()));
    l
}

/// The name of the game at `path`, if it is one. `want`: the exe the user named ("" = find it).
fn game_name(path: &str, title: &str, want: &str, known: &Known) -> Option<String> {
    let listed = || known.recomp_name(path).or_else(|| store_game(path));
    let name = || {
        listed().unwrap_or_else(|| {
            // Java games (Minecraft) all run as javaw.exe: `Minecraft 1.21.4 - Singleplayer`
            let java = ["java", "javaw"].contains(&stem(path).to_lowercase().as_str());
            let title = title.split(" - ").next().unwrap_or("").trim();
            if java && !title.is_empty() { title.to_string() } else { stem(path) }
        })
    };
    if !want.is_empty() {
        let same = exe_name(path).eq_ignore_ascii_case(want) || stem(path).eq_ignore_ascii_case(want);
        return same.then(name);
    }
    listed().or_else(|| known.exes.contains(&path.to_lowercase()).then(name))
}

#[derive(Clone)]
struct Running {
    pid: u32,
    name: String,
    exe: String,
    started: SystemTime,
}

/// The game in the foreground, else the one that has been running longest.
fn find(want: &str) -> Option<Running> {
    let known = known_games();
    let front = win::foreground_pid();
    win::windows()
        .into_iter()
        .filter_map(|(pid, title)| {
            let path = win::exe_of_pid(pid)?.to_string_lossy().into_owned();
            let name = game_name(&path, &title, want, &known)?;
            Some(Running { pid, name, exe: exe_name(&path).to_string(), started: win::started(pid)? })
        })
        .min_by_key(|r| (Some(r.pid) != front, r.started))
}

fn data(r: &Running, now: SystemTime, running: bool) -> Value {
    let secs = now.duration_since(r.started).map_or(0, |d| d.as_secs()) as i64;
    let at: chrono::DateTime<chrono::Local> = r.started.into();
    json!({
        "running": u8::from(running), "name": r.name, "exe": r.exe,
        "seconds": secs, "minutes": secs / 60, "time": crate::media::clock(secs),
        "hhmm": format!("{}:{:02}", secs / 3600, secs / 60 % 60),
        "since": at.format("%H:%M").to_string(),
    })
}

/// Data of a `game` source. When the game ends, its last session stays (`running` 0) until the next one starts.
pub fn read(want: &str) -> Value {
    /// per `want`: the game seen last and when
    static LAST: Mutex<Vec<(String, Running, SystemTime)>> = Mutex::new(Vec::new());
    let want = want.trim();
    let now = SystemTime::now();
    let found = find(want);
    let mut l = LAST.lock();
    let at = l.iter().position(|(w, ..)| w == want);
    // a game that hides its window (loading, minimized to the tray) still runs
    let hidden = || at.map(|i| l[i].1.clone()).filter(|r| win::started(r.pid) == Some(r.started));
    match (found.or_else(hidden), at) {
        (Some(r), _) => {
            let v = data(&r, now, true);
            if let Some(i) = at {
                l.remove(i);
            }
            l.push((want.to_string(), r, now));
            v
        }
        (None, Some(i)) => data(&l[i].1, l[i].2, false),
        (None, None) => json!({"running": 0}),
    }
}

/// Windows FILETIME (100 ns since 1601) as a time.
pub fn from_filetime(t: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_nanos(t.saturating_sub(116_444_736_000_000_000) * 100)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_by_folder_list_or_name() {
        let known = Known { exes: [r"d:\spiele\foo\foo.exe".to_string()].into(), ..Default::default() };
        let name = |p: &str, want: &str| game_name(p, "Title - Menu", want, &known);
        let cs = r"D:\SteamLibrary\steamapps\common\Counter-Strike Global Offensive\game\bin\win64\cs2.exe";
        assert_eq!(name(cs, "").as_deref(), Some("Counter-Strike Global Offensive"));
        assert_eq!(name(r"D:\Spiele\Foo\Foo.exe", "").as_deref(), Some("Foo"));
        assert_eq!(name(r"C:\Windows\explorer.exe", ""), None);
        assert_eq!(name(r"C:\Steam\steamapps\common\wallpaper_engine\wallpaper64.exe", ""), None);
        assert_eq!(name(r"C:\Program Files (x86)\Epic Games\Launcher\Portal\EpicGamesLauncher.exe", ""), None);
        // a file directly in the library, in no game's folder
        assert_eq!(name(r"C:\Steam\steamapps\common\readme.exe", ""), None);
        // named by the user: only that one, with or without .exe
        assert_eq!(name(r"C:\Tools\Minecraft.exe", "minecraft").as_deref(), Some("Minecraft"));
        assert_eq!(name(cs, "CS2.exe").as_deref(), Some("Counter-Strike Global Offensive"));
        assert_eq!(name(cs, "minecraft.exe"), None);
        assert_eq!(name(r"C:\jre\bin\javaw.exe", "javaw").as_deref(), Some("Title"));
    }

    #[test]
    fn games_of_recomp_launcher() {
        let recomp = recomp_games(&json!({"installed": {
            "zelda": {"name": "Zelda 64", "path": r"D:\Game Recomps\zelda", "exe": r"D:\Other\Zelda.exe"},
            "drive": {"path": r"E:\", "exe": "E:/drive.exe"},
            "empty": {},
        }}));
        let known = Known { recomp, ..Default::default() };
        let name = |p: &str, want: &str| game_name(p, "Title", want, &known);
        assert_eq!(name(r"D:\Game Recomps\Zelda\bin\game.exe", "").as_deref(), Some("Zelda 64"));
        assert_eq!(name(r"D:\Other\zelda.exe", "").as_deref(), Some("Zelda 64"));
        assert_eq!(name(r"D:\Other\zelda.exe", "zelda").as_deref(), Some("Zelda 64"));
        assert_eq!(name(r"D:\Game Recomps\zelda2\game.exe", ""), None);
        // no name: the id; a whole drive as folder does not count
        assert_eq!(name(r"E:\drive.exe", "").as_deref(), Some("drive"));
        assert_eq!(name(r"E:\tool.exe", ""), None);
        // the launcher itself is not a game
        assert_eq!(name(r"C:\Users\x\AppData\Local\RecompLauncher\recomplauncher.exe", ""), None);
        assert!(recomp_games(&json!({"installed": 1})).is_empty());
    }

    #[test]
    fn session_values() {
        let r = Running { pid: 1, name: "X".into(), exe: "x.exe".into(), started: UNIX_EPOCH };
        let v = data(&r, UNIX_EPOCH + Duration::from_secs(3725), true);
        assert_eq!((&v["time"], &v["hhmm"], &v["minutes"]), (&json!("1:02:05"), &json!("1:02"), &json!(62)));
        assert_eq!(from_filetime(116_444_736_000_000_000 + 10_000_000), UNIX_EPOCH + Duration::from_secs(1));
    }

    #[test]
    fn own_process_has_a_start_time() {
        let t = win::started(std::process::id()).unwrap();
        assert!(t.elapsed().unwrap() < Duration::from_secs(3600));
    }

    /// Against the running programs: `cargo test -p deckd game_live -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn game_live() {
        let known = known_games();
        println!("{} games known to Windows", known.exes.len());
        for g in &known.recomp {
            println!("RecompLauncher: {} | {} | {}", g.name, g.dir, g.exe);
        }
        println!("{}", read(""));
        println!("{}", read("explorer"));
    }
}
