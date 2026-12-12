//! Win32 integration: genuinely rounded, see-through panel windows.
//!
//! The four panels are separate OS windows, but glow's GL config does not
//! support an alpha channel here, so `with_transparent` is silently ignored
//! and each window paints an opaque black rectangle. `SetWindowRgn` clips
//! the window shape to a rounded rectangle at the OS level — the clipped
//! corners are then genuinely see-through (desktop shows), no GL alpha needed.

use std::ffi::c_void;

pub type HWND = *mut c_void;

#[repr(C)]
pub struct RECT {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// `GetWindowLongPtrW` index for the window style bits.
pub const GWL_STYLE: i32 = -16;
/// `GetWindowLongPtrW` index for the extended style bits.
pub const GWL_EXSTYLE: i32 = -20;
/// `WS_EX_TOOLWINDOW`: keeps a window out of the taskbar and Alt+Tab.
pub const WS_EX_TOOLWINDOW: isize = 0x0000_0080;
/// `WS_EX_APPWINDOW`: forces a window *into* the taskbar/Alt+Tab, and it
/// wins over `WS_EX_TOOLWINDOW`.
pub const WS_EX_APPWINDOW: isize = 0x0004_0000;
/// `WS_CAPTION` = `WS_BORDER | WS_DLGFRAME`.
pub const WS_CAPTION: isize = 0x00C0_0000;
/// `SetWindowPos` flags: frame changed, no move / no size / no z-order.
pub const SWP_FRAME_ONLY: u32 = 0x0020 | 0x0001 | 0x0002 | 0x0004;

#[link(name = "user32")]
extern "system" {
    pub fn FindWindowW(class_name: *const u16, window_name: *const u16) -> HWND;
    pub fn SetWindowRgn(hwnd: HWND, hrgn: *mut c_void, redraw: i32) -> i32;
    pub fn GetWindowRect(hwnd: HWND, rect: *mut RECT) -> i32;
    pub fn GetWindowLongPtrW(hwnd: HWND, index: i32) -> isize;
    pub fn SetWindowLongPtrW(hwnd: HWND, index: i32, value: isize) -> isize;
    pub fn ShowWindow(hwnd: HWND, command: i32) -> i32;
    pub fn IsIconic(hwnd: HWND) -> i32;
    pub fn SetForegroundWindow(hwnd: HWND) -> i32;
    pub fn GetForegroundWindow() -> HWND;
    pub fn SetWindowPos(
        hwnd: HWND,
        after: HWND,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        flags: u32,
    ) -> i32;
    pub fn CreateIconFromResourceEx(
        res_bits: *const u8,
        res_size: u32,
        is_icon: i32,
        version: u32,
        cx: i32,
        cy: i32,
        flags: u32,
    ) -> *mut c_void;
    pub fn SendMessageW(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> isize;
}

/// Build an `HICON` from the embedded `.ico`, preferring the `prefer`-pixel
/// entry and scaling it to `cx`×`cy`.
pub fn ico_hicon(prefer: u32, cx: i32, cy: i32) -> *mut c_void {
    const ICO: &[u8] = include_bytes!("../assets/logo.ico");
    if ICO.len() < 6 {
        return std::ptr::null_mut();
    }
    let count = u16::from_le_bytes([ICO[4], ICO[5]]) as usize;
    let mut chosen: Option<(usize, usize)> = None;
    for i in 0..count {
        let e = 6 + i * 16;
        if e + 16 > ICO.len() {
            break;
        }
        let w = ICO[e] as u32;
        let bytes =
            u32::from_le_bytes([ICO[e + 8], ICO[e + 9], ICO[e + 10], ICO[e + 11]]) as usize;
        let off =
            u32::from_le_bytes([ICO[e + 12], ICO[e + 13], ICO[e + 14], ICO[e + 15]]) as usize;
        if bytes == 0 || off + bytes > ICO.len() {
            continue;
        }
        if w == prefer {
            chosen = Some((off, bytes));
            break;
        }
        if chosen.is_none() {
            chosen = Some((off, bytes));
        }
    }
    let Some((off, bytes)) = chosen else {
        return std::ptr::null_mut();
    };
    unsafe {
        CreateIconFromResourceEx(
            ICO[off..].as_ptr(),
            bytes as u32,
            1,           // fIcon
            0x0003_0000, // version 3
            cx,
            cy,
            0,
        )
    }
}

/// Set a 32×32 `ICON_BIG` from the embedded .ico so the taskbar shows a
/// crisp logo (winit only fills in the 16px `ICON_SMALL`).
///
/// `CreateIconFromResourceEx` expects a raw **DIB** icon resource
/// (BITMAPINFOHEADER + XOR mask + AND mask), *not* a PNG-compressed
/// `.ico` entry — so `assets/logo.ico` must keep its DIB payloads.
pub fn install_big_icon(hwnd: HWND) {
    let hicon = ico_hicon(32, 32, 32);
    if hicon.is_null() {
        return;
    }
    unsafe {
        // WM_SETICON, ICON_BIG. Ownership of the HICON stays with us,
        // which is fine — it lives for the whole process.
        SendMessageW(hwnd, 0x0080, 1, hicon as isize);
    }
}

/// winit keeps `WS_CAPTION` on undecorated-but-resizable windows (it is how
/// it keeps the drop shadow / edge resizing). With that bit set Windows
/// sometimes paints *its own* caption — a light-blue bar with the window
/// title — over our self-drawn title bar, which is exactly the "flicker at
/// the top of the main window". Clearing the bit stops it. Returns true when
/// the style actually changed (the caller must then redo the rounded
/// region, because a frame change rebuilds the non-client area).
pub fn strip_native_caption(hwnd: HWND) -> bool {
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        if style & WS_CAPTION == 0 {
            return false;
        }
        SetWindowLongPtrW(hwnd, GWL_STYLE, style & !WS_CAPTION);
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            SWP_FRAME_ONLY,
        );
        true
    }
}

/// Mark a window as a tool window so Windows leaves it out of the taskbar
/// and the Alt+Tab switcher. The four panels are one logical application,
/// so only the main window should show up there.
///
/// `WS_EX_APPWINDOW` must be cleared as well: winit sets it on every
/// viewport (so each would get its own taskbar button), and it overrides
/// `WS_EX_TOOLWINDOW`. Returns true when the style actually changed.
pub fn make_tool_window(hwnd: HWND) -> bool {
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let want = (ex | WS_EX_TOOLWINDOW) & !WS_EX_APPWINDOW;
        if want == ex {
            return false;
        }
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, want);
        SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0, SWP_FRAME_ONLY);
        true
    }
}

/// Find a panel window by its exact title (the titles are unique).
pub fn find_panel(title: &str) -> HWND {
    let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { FindWindowW(std::ptr::null(), wide.as_ptr()) }
}

/// Find a window by its (already NUL-terminated) class name.
pub fn find_window_by_class(class: *const u16) -> HWND {
    unsafe { FindWindowW(class, std::ptr::null()) }
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateMutexW(attrs: *const c_void, initial_owner: i32, name: *const u16) -> *mut c_void;
    fn CloseHandle(handle: *mut c_void) -> i32;
    fn GetLastError() -> u32;
}

/// Holder for the named mutex that keeps a second copy of the player from
/// starting. It must live for the whole process: dropping it releases the
/// name while the windows are still on screen.
pub struct SingleInstance {
    _handle: *mut c_void,
}

/// Claim the "only one player" lock.
///
/// Returns `None` when another instance already owns it. In that case the
/// running player's main window is restored and brought to the front, so a
/// second launch behaves like "switch to the player that is already open"
/// instead of opening a duplicate set of four windows.
pub fn claim_single_instance() -> Option<SingleInstance> {
    // `Local\` scopes the name to the logged-in session, which is what a
    // desktop player wants (several users may each run their own copy).
    let name: Vec<u16> = "Local\\tta-player-single-instance\0"
        .encode_utf16()
        .collect();
    unsafe {
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if handle.is_null() {
            // Could not even create the mutex: never block the user over it.
            return Some(SingleInstance { _handle: handle });
        }
        const ERROR_ALREADY_EXISTS: u32 = 183;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(handle);
            focus_running_instance();
            None
        } else {
            Some(SingleInstance { _handle: handle })
        }
    }
}

/// Show a window (restoring it first if it was minimized) and give it the
/// foreground.
pub fn show_and_focus(hwnd: HWND) {
    const SW_SHOW: i32 = 5;
    const SW_RESTORE: i32 = 9;
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        } else {
            ShowWindow(hwnd, SW_SHOW);
        }
        SetForegroundWindow(hwnd);
    }
}

/// Pull the already-running player forward: restore it if minimised, then
/// activate it. The caller has just been launched by the user, so it still
/// owns the foreground right and `SetForegroundWindow` is allowed to win.
fn focus_running_instance() {
    // A player hidden in the tray has to leave that state first (its windows
    // are hidden, and only the app itself can re-show the whole group).
    if crate::tray::request_show() {
        return;
    }
    let hwnd = find_panel(dock::PANEL_TITLES[dock::MAIN]);
    if hwnd.is_null() {
        return;
    }
    show_and_focus(hwnd);
}

/// Show/hide a window without changing its z-order or stealing focus.
pub fn set_window_shown(hwnd: HWND, shown: bool) {
    // SW_HIDE = 0, SW_SHOWNA = 8 (show-no-activate).
    unsafe {
        ShowWindow(hwnd, if shown { 8 } else { 0 });
    }
}

/// Handle of the window that currently owns the foreground.
pub fn foreground_hwnd() -> HWND {
    unsafe { GetForegroundWindow() }
}

/// Lift a window to the top of the Z-order **without** activating it.
///
/// The player is four independent OS windows; when the user comes back to the
/// app Windows only raises the window they clicked, leaving the rest of the
/// group buried behind whatever app was in front. Re-raising the siblings on
/// the foreground transition keeps the group together.
pub fn raise_window(hwnd: HWND) {
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOACTIVATE: u32 = 0x0010;
    unsafe {
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(), // HWND_TOP
            0,
            0,
            0,
            0,
            SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE,
        );
    }
}

#[link(name = "gdi32")]
extern "system" {
    pub fn CreateRoundRectRgn(
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
        ellipse_w: i32,
        ellipse_h: i32,
    ) -> *mut c_void;
}




/// Move panels synchronously at the OS level (Windows only).
///
/// eframe's child-viewport `OuterPosition` pipeline can defer a move by one
/// frame — or accumulate it until well after the pointer is released — which
/// made the docked panels visibly chase (and sometimes "ghost-move" behind)
/// the main window during a whole-group drag. Calling `SetWindowPos` on the
/// four HWNDs back-to-back moves them in one synchronous batch: the OS applies
/// all of them within microseconds, so the group behaves like a rigid body.
///
/// Positions are logical egui points; they are converted to physical pixels
/// with `ppp` (they are already quantised onto the physical grid by
/// `DockManager::translate_group`).
#[cfg(target_os = "windows")]
pub fn move_panels_win32(cmds: &[(ViewportId, egui::Pos2)], ppp: f32) {
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOZORDER: u32 = 0x0004;
    const SWP_NOACTIVATE: u32 = 0x0010;
    for (id, p) in cmds {
        let Some(idx) = (0..dock::N_PANELS).find(|&i| dock::viewport_id(i) == *id) else {
            continue;
        };
        let hwnd = find_panel(dock::PANEL_TITLES[idx]);
        if hwnd.is_null() {
            continue;
        }
        let x = (p.x * ppp).round() as i32;
        let y = (p.y * ppp).round() as i32;
        unsafe {
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

use egui::viewport::ViewportId;

use crate::dock;