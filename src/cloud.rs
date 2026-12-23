//! Vapour Cloud. Vapour brings an app's saved files here before it starts the app, and uploads them
//! when the program it started exits. A bar never exits, so when Vapour starts this program it only
//! starts the real bar and waits, asleep, for the word that there is something to save; then it
//! exits and Vapour uploads, while the bar carries on.
//!
//! That works once each time Vapour starts the bar. Later changes go up at its next start, or right
//! away with "Save now", which has Vapour start the bar again.

use crate::conf;
use crate::win::wide;
use serde_json::Value;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
use windows_sys::Win32::System::Threading::*;

const APP: &str = "top-bar-revolution";
const FILE: &str = "{appdata}/Top Bar Revolution/config.json";

fn event_name(pid: &str) -> Vec<u16> {
    wide(format!(r"Local\TopBarRevolution.Save.{pid}"))
}

/// Was this program started by Vapour?
pub fn from_vapour() -> bool {
    let me = std::process::id();
    let (mut parent, mut names) = (0, Vec::new());
    // SAFETY: the entry says how long it is, and the snapshot is closed.
    unsafe {
        let all = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if all == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(all, &mut e);
        while more != 0 {
            if e.th32ProcessID == me {
                parent = e.th32ParentProcessID;
            }
            names.push((e.th32ProcessID, crate::win::narrow(&e.szExeFile)));
            more = Process32NextW(all, &mut e);
        }
        CloseHandle(all);
    }
    names.iter().any(|(pid, name)| *pid == parent && name.eq_ignore_ascii_case("Vapour.exe"))
}

/// Start the bar and wait until it wants its settings uploaded, or ends.
pub fn stand_by() {
    let pid = std::process::id().to_string();
    // SAFETY: the name is terminated; both handles stay open until this process ends.
    unsafe {
        let save = CreateEventW(null(), 1, 0, event_name(&pid).as_ptr());
        let Some(bar) = std::env::current_exe().ok().and_then(|exe| std::process::Command::new(exe).args(["--bar", &pid]).spawn().ok()) else { return };
        use std::os::windows::io::AsRawHandle;
        crate::win::trim_memory();
        WaitForMultipleObjects(2, [save, bar.as_raw_handle() as HANDLE].as_ptr(), 0, INFINITE);
    }
}

pub struct Cloud {
    /// Set to have Vapour upload; gone once used.
    save: HANDLE,
    asked: Option<Instant>,
    vapour: Option<PathBuf>,
}

impl Cloud {
    /// `pid`: the one standing by, if any.
    pub fn new(pid: Option<&str>) -> Cloud {
        // SAFETY: the name is terminated; no such event gives a null handle.
        let save = pid.map_or(null_mut(), |p| unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, event_name(p).as_ptr()) });
        let vapour = std::env::current_exe().ok().and_then(|exe| exe.ancestors().map(|d| d.join("Vapour.exe")).find(|v| v.is_file()));
        Cloud { save, asked: None, vapour }
    }

    /// Is what's saved here what Vapour last had in step with the cloud?
    pub fn in_step(&self) -> bool {
        let record = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default().join("Vapour").join("cloud").join(format!("{APP}.json"));
        let read = |p| std::fs::read(p).ok();
        let Some(record) = read(record).and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else { return false };
        read(conf::path()).is_some_and(|b| record["files"][FILE].as_str() == Some(&sha256(&b)))
    }

    /// Have Vapour upload the settings, if it can now and there is something new.
    pub fn save(&mut self) {
        if !self.save.is_null() && !self.in_step() {
            // SAFETY: the event was opened in `new` and is closed only here.
            unsafe {
                SetEvent(self.save);
                CloseHandle(self.save);
            }
            self.save = null_mut();
            self.asked = Some(Instant::now());
        }
    }

    /// How things stand in words, and whether "Save now" would help.
    pub fn words(&self) -> (String, bool) {
        if self.vapour.is_none() {
            return ("Saved on this PC. Started from Vapour, it is saved to Vapour Cloud too.".into(), false);
        }
        if self.in_step() {
            return ("Saved to Vapour Cloud.".into(), false);
        }
        if self.asked.is_some_and(|t| t.elapsed() < Duration::from_secs(20)) {
            return ("Saving to Vapour Cloud…".into(), false);
        }
        if !self.save.is_null() {
            return ("Goes to Vapour Cloud when you press Done.".into(), false);
        }
        ("Saved here. Goes to Vapour Cloud the next time Vapour starts the bar.".into(), true)
    }

    /// Have Vapour start the bar again once this one is gone, which uploads what's new.
    pub fn restart_through_vapour(&self) {
        if let Some(v) = &self.vapour {
            // A moment for this bar to end and for Vapour to notice.
            let line = format!(r#"/d /c %SystemRoot%\System32\ping.exe -n 3 127.0.0.1 >nul & "{}" --run {APP}"#, v.display());
            use std::os::windows::process::CommandExt;
            let cmd = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_default().join(r"System32\cmd.exe");
            let _ = std::process::Command::new(cmd).raw_arg(line).creation_flags(CREATE_NO_WINDOW).spawn();
        }
    }
}

fn sha256(bytes: &[u8]) -> String {
    let mut out = [0u8; 32];
    // SAFETY: both buffers' lengths are given.
    unsafe {
        BCryptHash(BCRYPT_SHA256_ALG_HANDLE, null(), 0, bytes.as_ptr(), bytes.len() as u32, out.as_mut_ptr(), 32);
    }
    out.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn hashes() {
        assert_eq!(super::sha256(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
