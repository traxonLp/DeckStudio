//! Small Windows helpers: process list, CPU/RAM load, ShellExecute, job objects, message boxes.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{BOOL, CloseHandle, FILETIME, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, GetSystemTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_MOUSE, SendInput};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GetForegroundWindow, GetWindow, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND,
    MessageBoxW, SW_RESTORE, SW_SHOWNORMAL, SetForegroundWindow, ShowWindowAsync,
};

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const DETACHED_PROCESS: u32 = 0x0000_0008;
pub const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
pub const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

pub fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

/// Lower-case exe names of all running processes.
pub fn process_names() -> Vec<String> {
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return out;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut e);
        while ok != 0 {
            let n = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            out.push(String::from_utf16_lossy(&e.szExeFile[..n]).to_lowercase());
            ok = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
    }
    out
}

pub fn is_running(exe_name_lower: &str) -> bool {
    process_names().iter().any(|n| n == exe_name_lower)
}

/// The process owning the foreground window.
pub fn foreground_pid() -> Option<u32> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        Some(pid)
    }
}

/// Full path of the exe owning the foreground window.
pub fn foreground_exe() -> Option<PathBuf> {
    exe_of_pid(foreground_pid()?)
}

/// The processes with a visible window, each once, with the title of the topmost one that has a title.
pub fn windows() -> Vec<(u32, String)> {
    unsafe extern "system" fn add(hwnd: HWND, out: LPARAM) -> BOOL {
        let mut pid = 0u32;
        let mut title = [0u16; 256];
        let (out, n) = unsafe {
            let mut n = 0;
            if IsWindowVisible(hwnd) != 0 {
                GetWindowThreadProcessId(hwnd, &mut pid);
                n = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32).max(0) as usize;
            }
            (&mut *(out as *mut Vec<(u32, String)>), n)
        };
        if pid == 0 {
            return 1;
        }
        let title = String::from_utf16_lossy(&title[..n]);
        match out.iter_mut().find(|(p, _)| *p == pid) {
            Some((_, t)) if t.is_empty() => *t = title,
            Some(_) => {}
            None => out.push((pid, title)),
        }
        1
    }
    let mut out: Vec<(u32, String)> = Vec::new();
    unsafe { EnumWindows(Some(add), &mut out as *mut Vec<(u32, String)> as LPARAM) };
    out
}

/// Bring the main window of a process to the front, restored if it is minimized. False if there is none or Windows
/// does not allow it.
pub fn to_front(pid: u32) -> bool {
    unsafe extern "system" fn look(hwnd: HWND, out: LPARAM) -> BOOL {
        unsafe {
            let (want, found) = &mut *(out as *mut (u32, HWND));
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            // a window with a title and no owner is the main one, not a dialog or a helper
            let main = pid == *want
                && IsWindowVisible(hwnd) != 0
                && GetWindowTextLengthW(hwnd) > 0
                && GetWindow(hwnd, GW_OWNER).is_null();
            if main {
                *found = hwnd;
            }
            i32::from(!main)
        }
    }
    let mut r: (u32, HWND) = (pid, std::ptr::null_mut());
    unsafe {
        EnumWindows(Some(look), &mut r as *mut (u32, HWND) as LPARAM);
        if r.1.is_null() {
            return false;
        }
        if IsIconic(r.1) != 0 {
            ShowWindowAsync(r.1, SW_RESTORE);
        }
        // only the process with the last input may do this: an empty mouse event makes that us (as in PowerToys)
        let nudge = INPUT { r#type: INPUT_MOUSE, ..std::mem::zeroed() };
        SendInput(1, &nudge, std::mem::size_of::<INPUT>() as i32);
        SetForegroundWindow(r.1) != 0
    }
}

/// The command line of a running process.
pub fn command_line(pid: u32) -> Option<String> {
    use windows_sys::Wdk::System::Threading::{NtQueryInformationProcess, ProcessCommandLineInformation};
    use windows_sys::Win32::Foundation::UNICODE_STRING;
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        // u64: aligned for the UNICODE_STRING at the start, its text follows in the same buffer (up to 64 KB)
        let mut buf = vec![0u64; 9000];
        let size = (buf.len() * 8) as u32;
        let mut len = 0;
        let r = NtQueryInformationProcess(h, ProcessCommandLineInformation, buf.as_mut_ptr().cast(), size, &mut len);
        CloseHandle(h);
        let s = &*buf.as_ptr().cast::<UNICODE_STRING>();
        if r < 0 || s.Buffer.is_null() {
            return None;
        }
        Some(String::from_utf16_lossy(std::slice::from_raw_parts(s.Buffer, usize::from(s.Length) / 2)))
    }
}

/// The large icon Windows shows for a file.
pub fn file_icon(path: &Path) -> Option<image::RgbaImage> {
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, ReleaseDC,
    };
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_ICONONLY};
    use windows::core::HSTRING;

    const N: i32 = 256;
    if !path.is_file() {
        return None;
    }
    unsafe {
        let com = CoInitializeEx(None, COINIT_MULTITHREADED);
        let bmp = SHCreateItemFromParsingName::<_, _, IShellItemImageFactory>(&HSTRING::from(path), None)
            .and_then(|f| f.GetImage(SIZE { cx: N, cy: N }, SIIGBF_ICONONLY));
        if com.is_ok() {
            CoUninitialize();
        }
        let bmp = bmp.ok()?;
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: N,
                // negative: the top row first
                biHeight: -N,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut px = vec![0u8; (N * N * 4) as usize];
        let dc = GetDC(None);
        let rows = GetDIBits(dc, bmp, 0, N as u32, Some(px.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        let _ = DeleteObject(bmp.into());
        if rows != N {
            return None;
        }
        // BGRA with the colors already multiplied by alpha
        for p in px.as_chunks_mut::<4>().0 {
            let a = u32::from(p[3]);
            let c = |v: u8| (u32::from(v) * 255).checked_div(a).unwrap_or(0).min(255) as u8;
            (p[0], p[1], p[2]) = (c(p[2]), c(p[1]), c(p[0]));
        }
        image::RgbaImage::from_raw(N as u32, N as u32, px)
    }
}

/// When a running process was started (None: it ended, or Windows does not tell).
pub fn started(pid: u32) -> Option<std::time::SystemTime> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let [mut created, mut exited, mut kernel, mut user] = std::mem::zeroed::<[FILETIME; 4]>();
        let ok = GetProcessTimes(h, &mut created, &mut exited, &mut kernel, &mut user);
        CloseHandle(h);
        // an ended process that someone still holds a handle to has an exit time
        let ft = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
        (ok != 0 && ft(exited) == 0).then(|| crate::game::from_filetime(ft(created)))
    }
}

pub fn exe_of_pid(pid: u32) -> Option<PathBuf> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut n);
        CloseHandle(h);
        (ok != 0).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..n as usize])))
    }
}

/// CPU load in percent between two calls.
pub struct CpuMeter {
    last: Option<(u64, u64)>,
}

impl CpuMeter {
    pub fn new() -> Self {
        CpuMeter { last: None }
    }

    pub fn sample(&mut self) -> Option<i64> {
        let ft = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
        let (mut idle, mut kernel, mut user) = unsafe { std::mem::zeroed::<(FILETIME, FILETIME, FILETIME)>() };
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
            return None;
        }
        let (idle, total) = (ft(idle), ft(kernel) + ft(user)); // kernel time includes idle
        let out = self.last.and_then(|(li, lt)| {
            let dt = total.saturating_sub(lt);
            (dt > 0).then(|| (100 - (idle.saturating_sub(li) * 100 / dt) as i64).clamp(0, 100))
        });
        self.last = Some((idle, total));
        out
    }
}

pub fn memory_load() -> Option<i64> {
    unsafe {
        let mut m: MEMORYSTATUSEX = std::mem::zeroed();
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        (GlobalMemoryStatusEx(&mut m) != 0).then_some(m.dwMemoryLoad as i64)
    }
}

/// ShellExecute "open" (documents, folders, .url, http links). Optional arguments.
pub fn shell_open(target: &str, args: Option<&str>) -> std::io::Result<()> {
    shell_open_in(target, args, None)
}

/// `shell_open` with the working folder `dir` for the program.
pub fn shell_open_in(target: &str, args: Option<&str>, dir: Option<&Path>) -> std::io::Result<()> {
    let t = wide(target);
    let d = dir.map(wide);
    let a = args.map(wide);
    let op = wide("open");
    let r = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            t.as_ptr(),
            a.as_ref().map_or(std::ptr::null(), |a| a.as_ptr()),
            d.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()),
            SW_SHOWNORMAL,
        )
    };
    if r as isize > 32 {
        Ok(())
    } else {
        Err(std::io::Error::other(i18n::trf!("{} lässt sich nicht öffnen (Fehler {})", target, r as isize)))
    }
}

pub fn message_box(title: &str, text: &str, error: bool) {
    let (t, x) = (wide(title), wide(text));
    let icon = if error { MB_ICONERROR } else { MB_ICONINFORMATION };
    unsafe {
        MessageBoxW(std::ptr::null_mut(), x.as_ptr(), t.as_ptr(), MB_OK | icon | MB_SETFOREGROUND);
    }
}

/// A job object whose processes die together with this process (even on a hard crash).
pub struct KillOnCloseJob(HANDLE);

unsafe impl Send for KillOnCloseJob {}
unsafe impl Sync for KillOnCloseJob {}

impl KillOnCloseJob {
    pub fn new() -> Option<Self> {
        Self::with_flags(0)
    }

    /// For the supervisor: the worker dies with it, but whatever the worker starts (apps opened from a key,
    /// plugins) breaks away silently and is not killed.
    pub fn new_silent_breakaway() -> Option<Self> {
        Self::with_flags(JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK)
    }

    fn with_flags(extra: u32) -> Option<Self> {
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return None;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | extra;
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const _,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            Some(KillOnCloseJob(job))
        }
    }

    pub fn assign(&self, child: &std::process::Child) {
        unsafe {
            AssignProcessToJobObject(self.0, child.as_raw_handle() as HANDLE);
        }
    }
}

/// Find an exe via the "App Paths" registry key (how Windows finds msedge.exe etc.).
pub fn app_path(exe: &str) -> Option<PathBuf> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    let sub = format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{exe}");
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        if let Ok(k) = RegKey::predef(root).open_subkey(&sub)
            && let Ok(v) = k.get_value::<String, _>("")
        {
            let p = PathBuf::from(v.trim_matches('"'));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Search PATH for an exe.
pub fn which(exe: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(exe)).find(|p| p.is_file()))
}

pub fn edge() -> Option<PathBuf> {
    app_path("msedge.exe").or_else(|| which("msedge.exe")).or_else(|| {
        [
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        ]
        .into_iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
    })
}

pub fn same_file(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_command_line() {
        let c = command_line(std::process::id()).unwrap();
        assert!(c.contains("deckd"), "{c}");
        assert_eq!(command_line(0), None);
    }

    #[test]
    fn icon_of_a_program() {
        let exe = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("explorer.exe");
        let i = file_icon(&exe).unwrap();
        assert_eq!((i.width(), i.height()), (256, 256));
        assert!(i.pixels().any(|p| p[3] == 255) && i.pixels().any(|p| p[3] == 0), "a shape on transparent ground");
        assert!(file_icon(Path::new(r"C:\none\none.exe")).is_none());
    }

    /// Opens the character map for a moment: `cargo test -p deckd to_front_live -- --ignored`.
    #[test]
    #[ignore]
    fn to_front_live() {
        let nap = || std::thread::sleep(std::time::Duration::from_millis(700));
        let before = foreground_pid().unwrap();
        let mut c = std::process::Command::new("charmap.exe").spawn().unwrap();
        nap();
        let back = to_front(before);
        nap();
        let behind = foreground_pid() != Some(c.id());
        let front = to_front(c.id());
        nap();
        let now = foreground_pid();
        let id = c.id();
        c.kill().unwrap();
        c.wait().unwrap();
        assert!(back && behind && front && now == Some(id), "{back} {behind} {front} {now:?} {id}");
    }
}
