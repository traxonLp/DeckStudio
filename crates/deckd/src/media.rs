//! What is playing right now (`media` source of displays): title, artist, position and cover from the Windows
//! media controls, the ones behind the volume flyout. Spotify, browsers (YouTube …), VLC and most players
//! report there on their own.

use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use parking_lot::Mutex;
use serde_json::{Value, json};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionMediaProperties as Props,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::{Buffer, DataReader, InputStreamOptions};

/// Largest cover side in the display (a key is 196 pixels high).
const COVER: u32 = 256;
const MAX_COVER: u64 = 8 * 1024 * 1024;
/// Players often send the cover a moment after the title, or first the one of the previous track: read it again
/// for this many polls.
const COVER_TRIES: u32 = 6;
/// Seconds from 1601 (WinRT times) to 1970.
const EPOCH: i64 = 11_644_473_600;

fn status(s: &Session) -> Status {
    s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).unwrap_or(Status::Closed)
}

/// The session to show: Windows' current one, but one that plays wins over a paused one.
fn pick(m: &Manager) -> Option<Session> {
    let cur = m.GetCurrentSession().ok();
    if cur.as_ref().is_some_and(|s| status(s) == Status::Playing) {
        return cur;
    }
    let all = m.GetSessions().ok();
    let playing = all.into_iter().flatten().find(|s| status(s) == Status::Playing);
    playing.or(cur)
}

/// A readable name for the app id of a session (`Spotify.exe`, `SpotifyAB.SpotifyMusic_…!Spotify`, `MSEdge`).
fn app_name(id: &str) -> String {
    // Firefox reports a hash of its install folder
    const KNOWN: [(&str, &str); 9] = [
        ("spotify", "Spotify"),
        ("308046b0af4a39cb", "Firefox"),
        ("firefox", "Firefox"),
        ("msedge", "Edge"),
        ("chrome", "Chrome"),
        ("brave", "Brave"),
        ("opera", "Opera"),
        ("vlc", "VLC"),
        ("zunemusic", "Media Player"),
    ];
    let low = id.to_lowercase();
    if let Some((_, n)) = KNOWN.iter().find(|(k, _)| low.contains(k)) {
        return n.to_string();
    }
    let last = id.rsplit(['!', '\\']).next().unwrap_or(id);
    last.strip_suffix(".exe").unwrap_or(last).to_string()
}

/// `65` -> `1:05`, `3700` -> `1:01:40`.
pub fn clock(secs: i64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// Position in seconds: players report it only now and then, so the time since the report is added while playing.
fn position(pos: i64, reported: i64, now: i64, playing: bool, rate: f64, len: i64) -> i64 {
    // WinRT counts in 100 ns; a player that never reports leaves the time at 0
    let since = if playing && reported > 0 { (now - reported).max(0) as f64 * rate } else { 0.0 };
    let p = (pos + since as i64).max(0) / 10_000_000;
    if len > 0 { p.min(len) } else { p }
}

fn cover(p: &Props) -> Option<String> {
    let read = || -> windows::core::Result<Vec<u8>> {
        let s = p.Thumbnail()?.OpenReadAsync()?.join()?;
        let n = s.Size()?.min(MAX_COVER) as u32;
        let b = s.ReadAsync(&Buffer::Create(n)?, n, InputStreamOptions::None)?.join()?;
        let mut v = vec![0; b.Length()? as usize];
        DataReader::FromBuffer(&b)?.ReadBytes(&mut v)?;
        Ok(v)
    };
    let img = crate::images::decode(&read().ok().filter(|v| !v.is_empty())?).ok()?;
    let img = if img.width().max(img.height()) > COVER { img.thumbnail(COVER, COVER) } else { img };
    let png = crate::images::encode_png(&img.to_rgba8());
    Some(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png)))
}

/// The cover of the current track, read only while it can still change.
fn cached_cover(track: String, p: &Props) -> Option<String> {
    static LAST: Mutex<(String, u32, Option<String>)> = Mutex::new((String::new(), 0, None));
    let mut l = LAST.lock();
    if l.0 != track {
        *l = (track, 0, None);
    }
    if l.1 < COVER_TRIES {
        l.1 += 1;
        if let Some(c) = cover(p) {
            l.2 = Some(c);
        }
    }
    l.2.clone()
}

/// Data of a `media` source. Without a player only `playing` 0 and `status` "none": the other placeholders show
/// their fallback.
pub fn read() -> Result<Value, String> {
    let m = Manager::RequestAsync().and_then(|o| o.join()).map_err(|e| e.message())?;
    let none = json!({"playing": 0, "status": "none"});
    let Some(s) = pick(&m) else { return Ok(none) };
    // the player can close between two calls
    let Ok(p) = s.TryGetMediaPropertiesAsync().and_then(|o| o.join()) else { return Ok(none) };
    let text = |r: windows::core::Result<windows::core::HSTRING>| {
        r.ok().map(|h| h.to_string_lossy()).filter(|t| !t.trim().is_empty())
    };
    let (title, artist, album) = (text(p.Title()), text(p.Artist()), text(p.AlbumTitle()));
    let app = text(s.SourceAppUserModelId()).unwrap_or_default();
    let st = status(&s);
    let playing = st == Status::Playing;
    let mut v = json!({
        "playing": u8::from(playing),
        "status": match st {
            Status::Playing => "playing",
            Status::Paused => "paused",
            _ => "stopped",
        },
        "title": title, "artist": artist, "album": album, "app": app_name(&app),
        "cover": cached_cover(format!("{app}|{title:?}|{artist:?}|{album:?}"), &p),
    });
    if let Ok(t) = s.GetTimelineProperties() {
        let ticks = |r: windows::core::Result<windows::Foundation::TimeSpan>| r.map_or(0, |d| d.Duration);
        let len = (ticks(t.EndTime()) - ticks(t.StartTime())).max(0) / 10_000_000;
        let rate = s.GetPlaybackInfo().and_then(|i| i.PlaybackRate()).and_then(|r| r.Value()).unwrap_or(1.0);
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| (d.as_nanos() / 100) as i64);
        let reported = t.LastUpdatedTime().map_or(0, |d| d.UniversalTime);
        let pos = position(ticks(t.Position()), reported, now + EPOCH * 10_000_000, playing, rate, len);
        // a live stream has no length, some players report no times at all
        if len > 0 {
            v["length"] = json!(len);
            v["length_text"] = json!(clock(len));
            v["progress"] = json!((pos as f64 / len as f64 * 1000.0).round() / 1000.0);
            v["position"] = json!(pos);
            v["position_text"] = json!(clock(pos));
        }
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_times() {
        assert_eq!(app_name("Spotify.exe"), "Spotify");
        assert_eq!(app_name("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"), "Spotify");
        assert_eq!(app_name("308046B0AF4A39CB"), "Firefox");
        assert_eq!(app_name("foobar2000.exe"), "foobar2000");
        assert_eq!((clock(65), clock(3700), clock(0)), ("1:05".into(), "1:01:40".into(), "0:00".into()));
    }

    #[test]
    fn position_runs_on_while_playing() {
        const S: i64 = 10_000_000;
        let at = 1000 * S;
        assert_eq!(position(30 * S, at, at + 5 * S, true, 1.0, 200), 35);
        assert_eq!(position(30 * S, at, at + 5 * S, true, 2.0, 200), 40);
        assert_eq!(position(30 * S, at, at + 5 * S, false, 1.0, 200), 30);
        assert_eq!(position(30 * S, at, at + 900 * S, true, 1.0, 200), 200); // never past the end
        assert_eq!(position(30 * S, 0, at, true, 1.0, 200), 30); // never reported
    }

    /// Against whatever plays on this computer: `cargo test -p deckd media_live -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn media_live() {
        for _ in 0..3 {
            let mut v = read().unwrap();
            if let Some(c) = v["cover"].as_str() {
                v["cover"] = json!(format!("{} bytes", c.len()));
            }
            println!("{v:#}");
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
}
