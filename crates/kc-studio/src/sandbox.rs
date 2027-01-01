//! Throwaway folders and the process group of one app copy.
use anyhow::{bail, Context, Result};
use std::collections::BTreeMap;
use std::ffi::{c_void, OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, STILL_ACTIVE};
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::Threading::*;

const PREFIX: &str = "kustcast-studio-";
/// Written into every folder we make. Without it, nothing is ever deleted.
const MARKER: &str = ".kustcast-throwaway";

/// A folder this crate created and will delete again.
pub struct TempProfile { dir: PathBuf }
impl TempProfile {
    pub fn new() -> Result<Self> {
        sweep();
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let pid = std::process::id();
        for _ in 0..50 {
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
            let dir = std::env::temp_dir().join(format!("{PREFIX}{pid}-{:x}", t.wrapping_add(n as u64)));
            // create_dir fails if it exists, so we never adopt a folder somebody else made.
            if std::fs::create_dir(&dir).is_ok() {
                std::fs::write(dir.join(MARKER), pid.to_string())?;
                return Ok(Self { dir });
            }
        }
        bail!("Could not create a temporary profile folder in {}", std::env::temp_dir().display())
    }
    pub fn sub(&self, name: &str) -> Result<PathBuf> { let p = self.dir.join(name); std::fs::create_dir_all(&p)?; Ok(p) }
}
impl Drop for TempProfile {
    fn drop(&mut self) {
        // The processes have just been ended; Windows may hold their files a moment longer.
        let end = Instant::now() + Duration::from_secs(5);
        while !remove(&self.dir) && Instant::now() < end { std::thread::sleep(Duration::from_millis(100)); }
        if self.dir.exists() { log::warn!("Could not delete {} yet; it goes on the next start", self.dir.display()); }
    }
}
/// Deletes a folder only if it carries our name and marker. The marker goes last so a half-deleted folder is still ours.
fn remove(dir: &Path) -> bool {
    if !dir.exists() { return true; }
    let named = dir.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(PREFIX));
    let real_dir = std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir() && !m.is_symlink());
    if !named || !real_dir || !dir.join(MARKER).is_file() { return true; }
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.file_name() == MARKER { continue; }
        // remove_dir_all does not follow junctions or symlinks.
        if e.file_type().is_ok_and(|t| t.is_dir()) { let _ = std::fs::remove_dir_all(e.path()); } else { let _ = std::fs::remove_file(e.path()); }
    }
    if std::fs::read_dir(dir).is_ok_and(|d| d.count() > 1) { return false; }
    std::fs::remove_dir_all(dir).is_ok()
}
/// Removes folders left behind by a Kustcast that was killed.
fn sweep() {
    for e in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(pid) = name.strip_prefix(PREFIX).and_then(|r| r.split('-').next()).and_then(|p| p.parse::<u32>().ok()) else { continue };
        if pid != std::process::id() && !alive(pid) { remove(&e.path()); }
    }
}
fn alive(pid: u32) -> bool {
    unsafe {
        match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            Ok(h) => { let mut code = 0; let ok = GetExitCodeProcess(h, &mut code).is_ok(); let _ = CloseHandle(h); !ok || code == STILL_ACTIVE.0 as u32 }
            // "Access denied" means it exists.
            Err(e) => e.code() == windows::Win32::Foundation::ERROR_ACCESS_DENIED.to_hresult(),
        }
    }
}

/// The app copy and everything it starts. Closing the job ends exactly those processes and no others,
/// even if Kustcast itself is killed.
pub struct Job { job: HANDLE, process: HANDLE }
unsafe impl Send for Job {}
unsafe impl Sync for Job {}

pub struct Launch<'a> { pub exe: &'a Path, pub args: &'a [String], pub env: &'a [(String, OsString)], pub cwd: Option<&'a Path>, pub hidden: bool }

impl Job {
    pub fn launch(l: Launch) -> Result<Self> {
        let mut cmd = quote(l.exe.as_os_str());
        for a in l.args { cmd.push(b' ' as u16); cmd.extend(quote(OsStr::new(a))); }
        cmd.push(0);
        let env = environment(l.env);
        let cwd: Option<Vec<u16>> = l.cwd.map(|p| wide(p.as_os_str()));
        unsafe {
            let job = CreateJobObjectW(None, None)?;
            let mut lim = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            lim.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let set = SetInformationJobObject(job, JobObjectExtendedLimitInformation, &lim as *const _ as *const c_void, size_of_val(&lim) as u32);
            if let Err(e) = set { let _ = CloseHandle(job); return Err(e.into()); }
            let si = STARTUPINFOW {
                cb: size_of::<STARTUPINFOW>() as u32,
                dwFlags: STARTF_USESHOWWINDOW | STARTF_USEPOSITION | STARTF_FORCEOFFFEEDBACK,
                wShowWindow: if l.hidden { 0 } else { 4 }, // SW_HIDE / SW_SHOWNOACTIVATE
                dwX: if l.hidden { crate::win::offscreen_x() as u32 } else { 80 },
                dwY: 60,
                ..Default::default()
            };
            let mut pi = PROCESS_INFORMATION::default();
            // Suspended until it is inside the job, so it cannot start anything that would outlive us.
            let started = CreateProcessW(PCWSTR::null(), Some(PWSTR(cmd.as_mut_ptr())), None, None, false, CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
                Some(env.as_ptr() as *const c_void), cwd.as_ref().map_or(PCWSTR::null(), |c| PCWSTR(c.as_ptr())), &si, &mut pi);
            if let Err(e) = started { let _ = CloseHandle(job); return Err(e).with_context(|| format!("Could not start {}", l.exe.display())); }
            let me = Job { job, process: pi.hProcess };
            if let Err(e) = AssignProcessToJobObject(job, pi.hProcess) {
                let _ = TerminateProcess(pi.hProcess, 1);
                let _ = CloseHandle(pi.hThread);
                return Err(e).context("Could not contain the app copy");
            }
            ResumeThread(pi.hThread);
            let _ = CloseHandle(pi.hThread);
            Ok(me)
        }
    }
    /// Ends every process in this job, and nothing else.
    pub fn end(&self) { unsafe { let _ = windows::Win32::System::JobObjects::TerminateJobObject(self.job, 1); } }
    pub fn contains(&self, pid: u32) -> bool {
        unsafe {
            let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
            let mut yes = windows::core::BOOL(0);
            let ok = IsProcessInJob(h, Some(self.job), &mut yes).is_ok();
            let _ = CloseHandle(h);
            ok && yes.as_bool()
        }
    }
    pub fn pids(&self) -> Vec<u32> {
        // Header (two u32) followed by pointer-sized ids.
        let mut buf = vec![0usize; 513];
        unsafe {
            let _ = QueryInformationJobObject(Some(self.job), JobObjectBasicProcessIdList, buf.as_mut_ptr() as *mut c_void, (buf.len() * size_of::<usize>()) as u32, None);
            let n = (*(buf.as_ptr() as *const u32).add(1)) as usize;
            buf[1..].iter().take(n).map(|p| *p as u32).collect()
        }
    }
    /// Exit code of the process we started, if it has ended.
    pub fn exit_code(&self) -> Option<u32> {
        let mut c = 0;
        unsafe { GetExitCodeProcess(self.process, &mut c).ok()?; }
        (c != STILL_ACTIVE.0 as u32).then_some(c)
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            let _ = TerminateJobObject(self.job, 0);
            let end = Instant::now() + Duration::from_secs(3);
            while !self.pids().is_empty() && Instant::now() < end { std::thread::sleep(Duration::from_millis(20)); }
            let _ = CloseHandle(self.process);
            let _ = CloseHandle(self.job);
        }
    }
}

pub fn wide(s: &OsStr) -> Vec<u16> { s.encode_wide().chain([0]).collect() }

/// Quotes one argument the way the C runtime splits them.
fn quote(s: &OsStr) -> Vec<u16> {
    let w: Vec<u16> = s.encode_wide().collect();
    if !w.is_empty() && !w.iter().any(|c| [32, 9, 10, 11, 34].contains(c)) { return w; }
    let mut out = vec![34];
    let mut slashes = 0;
    for c in w {
        if c == 92 { slashes += 1; } else {
            if c == 34 { out.extend(std::iter::repeat_n(92, slashes + 1)); }
            slashes = 0;
        }
        out.push(c);
    }
    out.extend(std::iter::repeat_n(92, slashes));
    out.push(34);
    out
}
fn environment(over: &[(String, OsString)]) -> Vec<u16> {
    let mut map: BTreeMap<String, (OsString, OsString)> = std::env::vars_os().map(|(k, v)| (k.to_string_lossy().to_uppercase(), (k, v))).collect();
    // Would make an Electron app start as plain Node.
    map.remove("ELECTRON_RUN_AS_NODE");
    for (k, v) in over { map.insert(k.to_uppercase(), (k.into(), v.clone())); }
    let mut out = vec![];
    for (k, v) in map.values() { out.extend(k.encode_wide()); out.push(61); out.extend(v.encode_wide()); out.push(0); }
    out.push(0);
    out
}

/// True if this program file is running right now.
pub fn already_running(exe: &Path) -> bool {
    let want = exe.to_string_lossy().to_lowercase();
    crate::win::processes().into_iter().any(|pid| process_path(pid).is_some_and(|p| p.to_string_lossy().to_lowercase() == want))
}
pub fn process_path(pid: u32) -> Option<PathBuf> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let r = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n);
        let _ = CloseHandle(h);
        r.ok()?;
        Some(PathBuf::from(OsString::from_wide(&buf[..n as usize])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profile_is_removed_and_others_are_left_alone() {
        let p = TempProfile::new().unwrap();
        let dir = p.dir.clone();
        std::fs::write(p.sub("a/b").unwrap().join("f"), "x").unwrap();
        drop(p);
        assert!(!dir.exists());
        // Same name, no marker: not ours.
        let fake = std::env::temp_dir().join(format!("{PREFIX}1-test{}", std::process::id()));
        std::fs::create_dir(&fake).unwrap();
        remove(&fake);
        assert!(fake.exists());
        std::fs::remove_dir(&fake).unwrap();
    }
    #[test]
    fn quoting() {
        let q = |s: &str| String::from_utf16(&quote(OsStr::new(s))).unwrap();
        assert_eq!(q("plain"), "plain");
        assert_eq!(q("a b"), "\"a b\"");
        assert_eq!(q("C:\\a b\\"), "\"C:\\a b\\\\\"");
        assert_eq!(q("say \"hi\""), "\"say \\\"hi\\\"\"");
        assert_eq!(q(""), "\"\"");
    }
    #[test]
    fn job_ends_its_process() {
        let exe = PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32\\ping.exe");
        let job = Job::launch(Launch { exe: &exe, args: &["-n".into(), "30".into(), "127.0.0.1".into()], env: &[], cwd: None, hidden: true }).unwrap();
        let pid = job.pids()[0];
        assert!(job.contains(pid) && job.pids().contains(&pid) && !job.contains(std::process::id()));
        drop(job);
        assert!(!alive(pid));
    }
}
