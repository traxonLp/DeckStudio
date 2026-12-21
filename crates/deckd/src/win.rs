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
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, MB_ICONERROR,
    MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND, MessageBoxW, SW_SHOWNORMAL,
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
    let t = wide(target);
    let a = args.map(wide);
    let op = wide("open");
    let r = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            t.as_ptr(),
            a.as_ref().map_or(std::ptr::null(), |a| a.as_ptr()),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if r as isize > 32 {
        Ok(())
    } else {
        Err(std::io::Error::other(format!("ShellExecute {target}: Fehler {}", r as isize)))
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
