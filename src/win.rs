//! The Windows side: see-through windows, the strip kept free at the top of the screen, icons,
//! dialogs and starting apps.

use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Globalization::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows_sys::Win32::System::LibraryLoader::*;
use windows_sys::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows_sys::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows_sys::Win32::UI::Controls::Dialogs::*;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

pub fn narrow(w: &[u16]) -> String {
    String::from_utf16_lossy(&w[..w.iter().position(|c| *c == 0).unwrap_or(w.len())])
}

/// Hand memory that was only needed to start or for a panel back to Windows.
pub fn trim_memory() {
    // SAFETY: -1, -1 asks to empty the working set; pages come back as they are used.
    unsafe {
        SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

pub fn say(text: &str) {
    // SAFETY: both strings are terminated.
    unsafe {
        MessageBoxW(null_mut(), wide(text).as_ptr(), wide("Top Bar Revolution").as_ptr(), MB_OK | MB_ICONWARNING | MB_TOPMOST);
    }
}

// ---- see-through windows ----

/// A window whose picture, with its transparency, is handed over whole.
pub struct Surface {
    pub hwnd: HWND,
    dc: HDC,
    bmp: HBITMAP,
    bits: *mut u8,
    pub at: (i32, i32),
    pub size: (i32, i32),
}

impl Surface {
    pub fn new(hwnd: HWND) -> Surface {
        // SAFETY: a memory DC needs nothing.
        let dc = unsafe { CreateCompatibleDC(null_mut()) };
        Surface { hwnd, dc, bmp: null_mut(), bits: null_mut(), at: (0, 0), size: (0, 0) }
    }

    /// Show `px` (premultiplied BGRA) with the window at `at`. Only the columns that changed are
    /// given to the desktop, and nothing at all when none did.
    pub fn show(&mut self, at: (i32, i32), size: (i32, i32), px: &[u8]) {
        let (w, h) = size;
        let stride = (w * 4) as usize;
        let fresh = size != self.size;
        // SAFETY: the bitmap is `w` by `h` by 4 bytes, and `px` was checked to be as long.
        unsafe {
            if fresh {
                self.drop_picture();
                let info = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() },
                    ..std::mem::zeroed()
                };
                let mut bits = null_mut();
                self.bmp = CreateDIBSection(self.dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
                if self.bmp.is_null() {
                    return;
                }
                self.bits = bits as *mut u8;
                SelectObject(self.dc, self.bmp);
                self.size = size;
            }
            if px.len() != stride * h as usize {
                return;
            }
            let have = std::slice::from_raw_parts_mut(self.bits, px.len());
            let (mut first, mut last) = (stride, 0);
            if fresh {
                (first, last) = (0, stride);
            } else {
                for (a, b) in have.chunks_exact(stride).zip(px.chunks_exact(stride)) {
                    if a[..] != b[..] {
                        first = first.min(a.iter().zip(b).position(|(x, y)| x != y).unwrap_or(stride));
                        last = last.max(stride - a.iter().rev().zip(b.iter().rev()).position(|(x, y)| x != y).unwrap_or(stride));
                    }
                }
            }
            if first >= last {
                if at != self.at {
                    SetWindowPos(self.hwnd, null_mut(), at.0, at.1, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                    self.at = at;
                }
                return;
            }
            have.copy_from_slice(px);
            let dirty = RECT { left: (first / 4) as i32, top: 0, right: last.div_ceil(4) as i32, bottom: h };
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            let info = UPDATELAYEREDWINDOWINFO {
                cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
                hdcDst: null_mut(),
                pptDst: &POINT { x: at.0, y: at.1 },
                psize: &SIZE { cx: w, cy: h },
                hdcSrc: self.dc,
                pptSrc: &POINT { x: 0, y: 0 },
                crKey: 0,
                pblend: &blend,
                dwFlags: ULW_ALPHA,
                prcDirty: &dirty,
            };
            UpdateLayeredWindowIndirect(self.hwnd, &info);
            self.at = at;
        }
    }

    unsafe fn drop_picture(&mut self) {
        if !self.bmp.is_null() {
            DeleteObject(self.bmp);
            self.bmp = null_mut();
        }
        self.size = (0, 0);
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: both are this surface's own.
        unsafe {
            DeleteDC(self.dc);
            self.drop_picture();
            DestroyWindow(self.hwnd);
        }
    }
}

pub fn register(name: &str, proc: WNDPROC) {
    // SAFETY: Windows copies the class.
    unsafe {
        let module = GetModuleHandleW(null());
        let name = wide(name);
        let class = WNDCLASSW {
            lpfnWndProc: proc,
            hInstance: module,
            lpszClassName: name.as_ptr(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hIcon: LoadIconW(module, 1 as _),
            ..std::mem::zeroed()
        };
        RegisterClassW(&class);
    }
}

pub fn window(class: &str, title: &str, extra: u32) -> HWND {
    // SAFETY: the strings are terminated.
    unsafe { CreateWindowExW(WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | extra, wide(class).as_ptr(), wide(title).as_ptr(), WS_POPUP, 0, 0, 0, 0, null_mut(), null_mut(), GetModuleHandleW(null()), null()) }
}

/// What Windows draws behind the window: 0 nothing, 3 blur, 4 acrylic with a tint (0xAARRGGBB).
pub fn backdrop(hwnd: HWND, state: u32, tint: u32) {
    #[repr(C)]
    struct Accent {
        state: u32,
        flags: u32,
        color: u32,
        animation: u32,
    }
    #[repr(C)]
    struct Attribute {
        id: u32,
        data: *mut Accent,
        size: usize,
    }
    type Set = unsafe extern "system" fn(HWND, *mut Attribute) -> i32;
    let mut accent = Accent { state, flags: if state == 4 { 2 } else { 0 }, color: tint & 0xFF00FF00 | (tint >> 16 & 255) | (tint & 255) << 16, animation: 0 };
    let mut data = Attribute { id: 19, data: &mut accent, size: size_of::<Accent>() };
    // SAFETY: the function isn't in the documentation but has kept this shape since Windows 10.
    unsafe {
        if let Some(f) = GetProcAddress(GetModuleHandleW(wide("user32").as_ptr()), c"SetWindowCompositionAttribute".as_ptr() as *const u8) {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, Set>(f)(hwnd, &mut data);
        }
    }
}

// ---- the screen ----

#[derive(Clone, Copy, PartialEq)]
pub struct Screen {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    /// Where other bars leave room.
    pub work_top: i32,
    pub scale: f32,
}

/// The main screen.
pub fn screen() -> Screen {
    // SAFETY: plain queries into zeroed structures.
    unsafe {
        let m = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut i: MONITORINFO = std::mem::zeroed();
        i.cbSize = size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(m, &mut i);
        let (mut x, mut y) = (96, 96);
        GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut x, &mut y);
        let r = i.rcMonitor;
        Screen { left: r.left, top: r.top, right: r.right, bottom: r.bottom, work_top: i.rcWork.top, scale: x as f32 / 96.0 }
    }
}

/// Is a game, video or slide show covering the main screen?
pub fn covered(s: &Screen) -> bool {
    // SAFETY: plain queries.
    unsafe {
        let w = GetForegroundWindow();
        let mut r: RECT = std::mem::zeroed();
        if w.is_null() || GetWindowRect(w, &mut r) == 0 || r.left > s.left || r.top > s.top || r.right < s.right || r.bottom < s.bottom {
            return false;
        }
        let mut class = [0u16; 64];
        GetClassNameW(w, class.as_mut_ptr(), 64);
        // The desktop itself, Task View and the like are Explorer's.
        !matches!(narrow(&class).as_str(), "Progman" | "WorkerW" | "XamlExplorerHostIslandWindow" | "MultitaskingViewFrame" | "ForegroundStaging" | "Shell_TrayWnd" | "Windows.UI.Core.CoreWindow")
    }
}

/// The title of the window in front.
pub fn front_title() -> String {
    // SAFETY: the buffer's length is given.
    unsafe {
        let mut t = [0u16; 200];
        GetWindowTextW(GetForegroundWindow(), t.as_mut_ptr(), 200);
        narrow(&t)
    }
}

pub const APPBAR_MESSAGE: u32 = WM_APP + 1;

fn appbar(hwnd: HWND) -> APPBARDATA {
    // SAFETY: all zeroes is a valid APPBARDATA.
    APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: hwnd, uCallbackMessage: APPBAR_MESSAGE, uEdge: ABE_TOP, ..unsafe { std::mem::zeroed() } }
}

/// Keep `height` pixels at the top of the main screen free of other windows.
pub fn reserve(hwnd: HWND, s: &Screen, height: i32) {
    let mut d = appbar(hwnd);
    d.rc = RECT { left: s.left, top: s.top, right: s.right, bottom: s.top + height };
    // SAFETY: `d` is filled in. Adding a bar that is already there does nothing.
    unsafe {
        SHAppBarMessage(ABM_NEW, &mut d);
        SHAppBarMessage(ABM_SETPOS, &mut d);
    }
}

pub fn release(hwnd: HWND) {
    // SAFETY: removing one that isn't there does nothing.
    unsafe {
        SHAppBarMessage(ABM_REMOVE, &mut appbar(hwnd));
    }
}

// ---- date and time ----

/// This PC's time to the microsecond, in 100 ns since 1601. (The usual clock is up to 16 ms behind,
/// which right at the start of a second is still the second before.)
pub fn precise() -> i64 {
    // SAFETY: fills the structure.
    unsafe {
        let mut f = std::mem::zeroed::<FILETIME>();
        GetSystemTimePreciseAsFileTime(&mut f);
        (f.dwHighDateTime as i64) << 32 | f.dwLowDateTime as i64
    }
}

pub fn local(time: i64) -> SYSTEMTIME {
    let f = FILETIME { dwLowDateTime: time as u32, dwHighDateTime: (time >> 32) as u32 };
    // SAFETY: both structures are filled in from the one before.
    unsafe {
        let (mut utc, mut t) = (std::mem::zeroed(), std::mem::zeroed());
        FileTimeToSystemTime(&f, &mut utc);
        SystemTimeToTzSpecificLocalTime(null(), &utc, &mut t);
        t
    }
}

/// The date and time the way Windows is set to write them.
pub fn clock(t: &SYSTEMTIME, date: bool, seconds: bool) -> String {
    let mut out = String::new();
    let mut b = [0u16; 80];
    // SAFETY: each buffer's length is given.
    unsafe {
        if date && GetDateFormatEx(null(), DATE_SHORTDATE, t, null(), b.as_mut_ptr(), 80, null()) > 0 {
            out = narrow(&b) + " ";
        }
        GetTimeFormatEx(null(), if seconds { 0 } else { TIME_NOSECONDS }, t, null(), b.as_mut_ptr(), 80);
    }
    out + &narrow(&b)
}

pub fn date(t: &SYSTEMTIME, format: &str) -> String {
    let mut b = [0u16; 80];
    // SAFETY: the buffer's length is given.
    unsafe {
        GetDateFormatEx(null(), 0, t, wide(format).as_ptr(), b.as_mut_ptr(), 80, null());
    }
    narrow(&b)
}

// ---- apps ----

pub fn start(path: &str) {
    let folder = Path::new(path).parent().map(wide);
    // SAFETY: the strings are terminated; Windows shows its own message when the app is gone.
    unsafe {
        ShellExecuteW(null_mut(), null(), wide(path).as_ptr(), null(), folder.as_ref().map_or(null(), |f| f.as_ptr()), SW_SHOWNORMAL);
    }
}

pub fn show_in_folder(path: &Path) {
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
}

/// A file's icon, `side` pixels square, as premultiplied BGRA.
pub fn icon(path: &str, side: u32) -> Option<Vec<u8>> {
    let mut file = [0u16; 260];
    let w = wide(path);
    file[..w.len().min(259)].copy_from_slice(&w[..w.len().min(259)]);
    let mut icon: HICON = null_mut();
    let mut full = side;
    // SAFETY: the buffers are the sizes Windows expects, and the icon is destroyed after use.
    unsafe {
        let ext = path.rsplit('.').next().unwrap_or("").to_lowercase();
        if matches!(ext.as_str(), "exe" | "ico" | "dll") {
            PrivateExtractIconsW(file.as_ptr(), 0, side as i32, side as i32, &mut icon, null_mut(), 1, 0);
        }
        if icon.is_null() {
            let mut info: SHFILEINFOW = std::mem::zeroed();
            full = if side <= 16 { 16 } else { 32 };
            let size = if full == 16 { SHGFI_SMALLICON } else { SHGFI_LARGEICON };
            if SHGetFileInfoW(w.as_ptr(), 0, &mut info, size_of::<SHFILEINFOW>() as u32, SHGFI_ICON | size) == 0 {
                return None;
            }
            icon = info.hIcon;
        }
        let px = icon_pixels(icon, full);
        DestroyIcon(icon);
        px.map(|p| if full == side { p } else { scale(&p, full, side) })
    }
}

/// Drawn over black and over white, an icon of any kind shows its transparency as the difference.
unsafe fn icon_pixels(icon: HICON, side: u32) -> Option<Vec<u8>> {
    let n = side as i32;
    let dc = CreateCompatibleDC(null_mut());
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: n, biHeight: -n, biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() },
        ..std::mem::zeroed()
    };
    let mut bits = null_mut();
    let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if bmp.is_null() {
        DeleteDC(dc);
        return None;
    }
    let old = SelectObject(dc, bmp);
    let len = (side * side * 4) as usize;
    let on = |back: u8| {
        std::ptr::write_bytes(bits as *mut u8, back, len);
        DrawIconEx(dc, 0, 0, icon, n, n, 0, null_mut(), DI_NORMAL);
        GdiFlush();
        std::slice::from_raw_parts(bits as *const u8, len).to_vec()
    };
    let (mut black, white) = (on(0), on(255));
    for (b, w) in black.chunks_exact_mut(4).zip(white.chunks_exact(4)) {
        b[3] = 255 - w[1].saturating_sub(b[1]);
    }
    SelectObject(dc, old);
    DeleteObject(bmp);
    DeleteDC(dc);
    Some(black)
}

/// Average the source pixels under each new one.
fn scale(px: &[u8], from: u32, to: u32) -> Vec<u8> {
    let step = from as f32 / to as f32;
    let mut out = Vec::with_capacity((to * to * 4) as usize);
    for y in 0..to {
        for x in 0..to {
            let mut sum = [0f32; 4];
            let mut area = 0.0;
            let (x0, y0) = (x as f32 * step, y as f32 * step);
            for sy in y0 as u32..(y0 + step).ceil().min(from as f32) as u32 {
                for sx in x0 as u32..(x0 + step).ceil().min(from as f32) as u32 {
                    let part = |a: f32, s: u32| (a + step).min(s as f32 + 1.0) - a.max(s as f32);
                    let k = part(x0, sx) * part(y0, sy);
                    area += k;
                    for (c, s) in sum.iter_mut().enumerate() {
                        *s += k * px[((sy * from + sx) * 4) as usize + c] as f32;
                    }
                }
            }
            out.extend(sum.map(|s| (s / area).round() as u8));
        }
    }
    out
}

/// The apps in the Start menu, by name.
pub fn start_menu() -> Vec<(String, String)> {
    fn walk(dir: &Path, deep: u32, out: &mut Vec<(String, String)>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                if deep < 4 {
                    walk(&p, deep + 1, out);
                }
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
                let name = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                let low = name.to_lowercase();
                if !["uninstall", "readme", "release notes", "website", "documentation", "license"].iter().any(|w| low.contains(w)) {
                    out.push((name, p.to_string_lossy().into_owned()));
                }
            }
        }
    }
    let mut out = Vec::new();
    for var in ["APPDATA", "ProgramData"] {
        if let Some(dir) = std::env::var_os(var) {
            walk(&PathBuf::from(dir).join(r"Microsoft\Windows\Start Menu\Programs"), 0, &mut out);
        }
    }
    out.sort_by_key(|(n, _)| n.to_lowercase());
    out.dedup_by(|a, b| a.0.eq_ignore_ascii_case(&b.0));
    out
}

/// Ask for a file. `kinds` are pairs of a description and its patterns.
pub fn choose_file(owner: HWND, title: &str, kinds: &str) -> Option<String> {
    let mut file = [0u16; 1024];
    let (title, kinds) = (wide(title), wide(kinds));
    // SAFETY: the buffer's length is given and every string outlives the call.
    unsafe {
        let mut o: OPENFILENAMEW = std::mem::zeroed();
        o.lStructSize = size_of::<OPENFILENAMEW>() as u32;
        o.hwndOwner = owner;
        o.lpstrFilter = kinds.as_ptr();
        o.lpstrFile = file.as_mut_ptr();
        o.nMaxFile = 1024;
        o.lpstrTitle = title.as_ptr();
        o.Flags = OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR | OFN_NODEREFERENCELINKS;
        (GetOpenFileNameW(&mut o) != 0).then(|| narrow(&file))
    }
}

pub fn clipboard(owner: HWND) -> String {
    const CF_UNICODETEXT: u32 = 13;
    // SAFETY: the text is copied before the clipboard is closed, and Windows terminates it.
    unsafe {
        if OpenClipboard(owner) == 0 {
            return String::new();
        }
        let h = GetClipboardData(CF_UNICODETEXT);
        let mut out = String::new();
        let p = if h.is_null() { null_mut() } else { GlobalLock(h) as *const u16 as *mut u16 };
        if !p.is_null() {
            let n = (0..100_000).take_while(|i| *p.add(*i) != 0).count();
            out = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
            GlobalUnlock(h);
        }
        CloseClipboard();
        out.lines().next().unwrap_or("").to_string()
    }
}

pub fn pc_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".to_string()).to_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Moves the windows of a second screen for a moment: only run by name.
    #[test]
    #[ignore]
    fn room_at_the_top() {
        // SAFETY: plain queries and a window of this thread's own.
        unsafe {
            windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let m = MonitorFromPoint(POINT { x: screen().right + 100, y: 700 }, MONITOR_DEFAULTTONEAREST);
            let info = || {
                let mut i: MONITORINFO = std::mem::zeroed();
                i.cbSize = size_of::<MONITORINFO>() as u32;
                GetMonitorInfoW(m, &mut i);
                i
            };
            let (r, before) = (info().rcMonitor, info().rcWork.top);
            assert_ne!(r.left, 0, "needs a second screen at the right");
            register("TopBarTest", Some(DefWindowProcW));
            let w = window("TopBarTest", "", WS_EX_NOACTIVATE);
            reserve(w, &Screen { left: r.left, top: r.top, right: r.right, bottom: r.bottom, work_top: before, scale: 1.0 }, 28);
            std::thread::sleep(std::time::Duration::from_millis(500));
            let during = info().rcWork.top;
            release(w);
            std::thread::sleep(std::time::Duration::from_millis(500));
            println!("work area's top: {before} -> {during} -> {}", info().rcWork.top);
            DestroyWindow(w);
            assert_eq!((during, info().rcWork.top), (r.top + 28, before));
        }
    }

    #[test]
    fn scaling_keeps_a_flat_colour() {
        let px = [10u8, 20, 30, 255].repeat(32 * 32);
        let out = super::scale(&px, 32, 20);
        assert_eq!(out.len(), 20 * 20 * 4);
        assert!(out.chunks_exact(4).all(|p| p == [10, 20, 30, 255]));
    }
}
