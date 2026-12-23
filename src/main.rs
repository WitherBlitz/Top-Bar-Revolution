//! Top Bar Revolution: a bar at the top of the screen that shows how your PCs are doing, drawn with
//! Vulkan once a second, right when the clock's seconds change.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod bar;
mod cloud;
mod conf;
mod edit;
mod gfx;
mod lan;
mod panel;
mod stats;
mod text;
mod ui;
mod win;

use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
use windows_sys::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let after = |name: &str, n: usize| args.iter().position(|a| a == name).and_then(|i| args.get(i + n)).map(String::as_str);
    if after("--bar", 1).is_none() && cloud::from_vapour() {
        return cloud::stand_by();
    }
    // SAFETY: plain calls; waiting on a program that is gone ends at once.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        if let Some(pid) = after("--after", 1).and_then(|p| p.parse().ok()) {
            let p = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if !p.is_null() {
                WaitForSingleObject(p, 10_000);
            }
        }
    }
    let done = match (after("--shot", 1), after("--shot", 2)) {
        (Some(scene), Some(file)) => app::shot(scene, file),
        _ => app::run(after("--bar", 1)),
    };
    if let Err(why) = done {
        win::say(&why);
        std::process::exit(1);
    }
}
