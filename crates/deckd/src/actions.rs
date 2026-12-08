//! Windows side of the key actions: hotkeys, media keys, typing text, launching things.

use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, SendInput,
    VkKeyScanW,
};

use crate::win;

fn vk_table() -> &'static HashMap<String, u16> {
    static T: OnceLock<HashMap<String, u16>> = OnceLock::new();
    T.get_or_init(|| {
        let mut m: HashMap<String, u16> = [
            ("ctrl", 0x11),
            ("control", 0x11),
            ("strg", 0x11),
            ("shift", 0x10),
            ("alt", 0x12),
            ("win", 0x5B),
            ("cmd", 0x5B),
            ("enter", 0x0D),
            ("return", 0x0D),
            ("esc", 0x1B),
            ("escape", 0x1B),
            ("space", 0x20),
            ("tab", 0x09),
            ("backspace", 0x08),
            ("delete", 0x2E),
            ("del", 0x2E),
            ("entf", 0x2E),
            ("insert", 0x2D),
            ("ins", 0x2D),
            ("home", 0x24),
            ("end", 0x23),
            ("pageup", 0x21),
            ("pagedown", 0x22),
            ("pgup", 0x21),
            ("pgdn", 0x22),
            ("left", 0x25),
            ("up", 0x26),
            ("right", 0x27),
            ("down", 0x28),
            ("printscreen", 0x2C),
            ("print", 0x2C),
            ("pause", 0x13),
            ("capslock", 0x14),
            ("numlock", 0x90),
            ("scrolllock", 0x91),
            ("apps", 0x5D),
            ("menu", 0x5D),
            ("multiply", 0x6A),
            ("add", 0x6B),
            ("subtract", 0x6D),
            ("decimal", 0x6E),
            ("divide", 0x6F),
            // media (Ulanzi names incl. their "Volumn" typo)
            ("play_pause", 0xB3),
            ("playpause", 0xB3),
            ("next_track", 0xB0),
            ("prev_track", 0xB1),
            ("stop", 0xB2),
            ("volume_up", 0xAF),
            ("volume_down", 0xAE),
            ("volume_mute", 0xAD),
            ("mute", 0xAD),
            ("volumn_up", 0xAF),
            ("volumn_down", 0xAE),
            ("volumn_mute", 0xAD),
            ("browser_back", 0xA6),
            ("browser_forward", 0xA7),
            ("browser_refresh", 0xA8),
            ("browser_home", 0xAC),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        for i in 1..=24u16 {
            m.insert(format!("f{i}"), 0x6F + i);
        }
        for i in 0..10u16 {
            m.insert(format!("numpad{i}"), 0x60 + i);
        }
        m
    })
}

const EXTENDED: [u16; 26] = [
    0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x2D, 0x2E, 0x5B, 0x5D, 0x6F, 0x90, 0x2C, 0xAD, 0xAE, 0xAF, 0xB0,
    0xB1, 0xB2, 0xB3, 0xA6, 0xA7, 0xA8, 0xAC,
];

fn send(inputs: &[INPUT]) {
    unsafe {
        SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32);
    }
}

fn kb(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    }
}

fn key(vk: u16, up: bool) -> INPUT {
    let mut flags = if up { KEYEVENTF_KEYUP } else { 0 };
    if EXTENDED.contains(&vk) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    kb(vk, 0, flags)
}

pub fn vk_of(name: &str) -> Result<u16, String> {
    let n: String = name.trim().to_lowercase().chars().filter(|c| *c != ' ').collect();
    if let Some(v) = vk_table().get(&n) {
        return Ok(*v);
    }
    let mut chars = n.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        let mut buf = [0u16; 2];
        let units = c.encode_utf16(&mut buf);
        if units.len() == 1 {
            let r = unsafe { VkKeyScanW(units[0]) };
            if r != -1 {
                return Ok((r as u16) & 0xFF);
            }
        }
    }
    Err(i18n::trf!("Unbekannte Taste: {}", format!("{name:?}")))
}

/// 'Win+Shift+S', 'Ctrl+F2', 'Alt+NumPad 1', 'Play_Pause' ...
pub fn hotkey(combo: &str) -> Result<(), String> {
    let vks: Vec<u16> = if combo.trim() == "+" {
        vec![vk_of("+")?]
    } else {
        combo.split('+').filter(|p| !p.trim().is_empty()).map(vk_of).collect::<Result<_, _>>()?
    };
    send(&vks.iter().map(|&v| key(v, false)).collect::<Vec<_>>());
    std::thread::sleep(Duration::from_millis(20));
    send(&vks.iter().rev().map(|&v| key(v, true)).collect::<Vec<_>>());
    Ok(())
}

pub fn type_text(text: &str) -> Result<(), String> {
    for ch in text.replace("\r\n", "\n").chars() {
        if ch == '\n' {
            hotkey("enter")?;
            continue;
        }
        let mut buf = [0u16; 2];
        for &code in ch.encode_utf16(&mut buf).iter() {
            // emoji -> surrogate pair, sent as two units
            send(&[kb(0, code, KEYEVENTF_UNICODE), kb(0, code, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP)]);
        }
    }
    Ok(())
}

const ALIASES: [(&str, &str); 6] = [
    ("chrome", "chrome"),
    ("edge", "msedge"),
    ("firefox", "firefox"),
    ("calc", "calc"),
    ("notepad", "notepad"),
    ("taskmgr", "taskmgr"),
];

fn cmd_start(target: &str) -> std::io::Result<()> {
    Command::new("cmd").raw_arg(format!("/c start \"\" {target}")).creation_flags(win::CREATE_NO_WINDOW).spawn()?;
    Ok(())
}

/// Exe with arguments, .url/.lnk/document, folder, or a known alias ('chrome', 'calc'...).
pub fn open_target(path: &str) -> Result<(), String> {
    let path = path.trim();
    if path.is_empty() {
        return Ok(());
    }
    if let Some((_, a)) = ALIASES.iter().find(|(k, _)| k.eq_ignore_ascii_case(path)) {
        return cmd_start(a).map_err(|e| e.to_string());
    }
    if Path::new(path).exists() {
        return win::shell_open(path, None).map_err(|e| e.to_string());
    }
    // "C:\x\app.exe --flag \"a b\"": find where the executable ends
    let low = path.to_lowercase();
    for ext in [".exe", ".bat", ".cmd", ".url", ".lnk"] {
        if let Some(i) = low.find(ext).filter(|&i| i > 0) {
            let exe = path[..i + ext.len()].trim_matches('"');
            let args = path[i + ext.len()..].trim();
            if Path::new(exe).exists() {
                if ext == ".exe" {
                    let argv = shlex::split(args).unwrap_or_default();
                    let mut c = Command::new(exe);
                    c.args(argv).creation_flags(win::DETACHED_PROCESS | win::CREATE_BREAKAWAY_FROM_JOB);
                    if let Some(d) = Path::new(exe).parent() {
                        c.current_dir(d);
                    }
                    if c.spawn().is_err() {
                        // not allowed to break away from a job: start normally
                        let mut c = Command::new(exe);
                        c.args(shlex::split(args).unwrap_or_default()).creation_flags(win::DETACHED_PROCESS);
                        if let Some(d) = Path::new(exe).parent() {
                            c.current_dir(d);
                        }
                        c.spawn().map_err(|e| e.to_string())?;
                    }
                } else {
                    win::shell_open(exe, (!args.is_empty()).then_some(args)).map_err(|e| e.to_string())?;
                }
                return Ok(());
            }
        }
    }
    cmd_start(path).map_err(|e| e.to_string())
}

pub fn open_url(url: &str) -> Result<(), String> {
    if url.is_empty() {
        return Ok(());
    }
    let url = if url.contains("://") { url.to_string() } else { format!("https://{url}") };
    win::shell_open(&url, None).map_err(|e| e.to_string())
}

pub fn run_command(cmd: &str) -> Result<(), String> {
    Command::new("cmd")
        .raw_arg(format!("/c {cmd}"))
        .creation_flags(win::CREATE_NO_WINDOW)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_names() {
        assert_eq!(vk_of("Win").unwrap(), 0x5B);
        assert_eq!(vk_of("NumPad 1").unwrap(), 0x61);
        assert_eq!(vk_of("F24").unwrap(), 0x87);
        assert_eq!(vk_of("Volumn_Up").unwrap(), 0xAF);
        assert_eq!(vk_of("s").unwrap(), 0x53);
        assert!(vk_of("nonsense").is_err());
    }
}
