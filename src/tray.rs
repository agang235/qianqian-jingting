//! Notification-area (system tray) icon, bottom right of the taskbar.
//!
//! "最小化到托盘" hides the four windows instead of leaving a taskbar button:
//! the player keeps running and playing, and the little logo in the tray is the
//! way back in. Clicking it (or double clicking) restores the whole group; its
//! context menu offers play/pause, previous, next and exit.
//!
//! The icon needs a window to receive its mouse messages, so the icon lives on
//! a dedicated thread with its own `GetMessage` loop. That keeps it completely
//! independent of winit's event pump — the UI thread only polls the atomic
//! command slot below.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use crate::win32::{self, HWND};

/// Commands the tray thread hands to the UI thread.
pub const CMD_NONE: u8 = 0;
pub const CMD_SHOW: u8 = 1;
pub const CMD_TOGGLE: u8 = 2;
pub const CMD_PREV: u8 = 3;
pub const CMD_NEXT: u8 = 4;
pub const CMD_EXIT: u8 = 5;

static CMD: AtomicU8 = AtomicU8::new(CMD_NONE);
/// Mirrors the engine's paused flag so the menu can say 播放 or 暂停.
static PLAYING: AtomicBool = AtomicBool::new(false);

/// Take the pending command (if any). Called once per frame by the app.
pub fn take_cmd() -> u8 {
    CMD.swap(CMD_NONE, Ordering::SeqCst)
}

/// Keep the menu label in sync with the transport state.
pub fn set_playing(playing: bool) {
    PLAYING.store(playing, Ordering::Relaxed);
}

const WM_TRAY_CALLBACK: u32 = 0x8001; // WM_APP + 1
const WM_SHOW_REQUEST: u32 = 0x8002; // WM_APP + 2, posted by a 2nd launch
const WM_LBUTTONUP: u32 = 0x0202;
const WM_LBUTTONDBLCLK: u32 = 0x0203;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_CONTEXTMENU: u32 = 0x007B;
const WM_NULL: u32 = 0x0000;
const WM_DESTROY: u32 = 0x0002;

const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
const NIM_ADD: u32 = 0x0;
const NIM_MODIFY: u32 = 1;
const NIM_DELETE: u32 = 2;
const NIF_MESSAGE: u32 = 0x1;
const NIF_ICON: u32 = 0x2;
const NIF_TIP: u32 = 0x4;
const NIF_INFO: u32 = 0x10;
const NIIF_INFO: u32 = 0x1;
const MF_STRING: u32 = 0x0;
const MF_SEPARATOR: u32 = 0x800;
const TPM_RETURNCMD: u32 = 0x0100;
const TPM_RIGHTBUTTON: u32 = 0x0002;
const TPM_NONOTIFY: u32 = 0x0080;

#[repr(C)]
struct POINT {
    x: i32,
    y: i32,
}

#[repr(C)]
struct MSG {
    hwnd: HWND,
    message: u32,
    w_param: usize,
    l_param: isize,
    time: u32,
    pt: POINT,
    _private: u32,
}

/// Matches `NOTIFYICONDATAW` byte for byte (see winuser.h); `cbSize` must be
/// its real size or Explorer rejects the call.
#[repr(C)]
struct NotifyIconDataW {
    cb_size: u32,
    hwnd: HWND,
    uid: u32,
    flags: u32,
    callback_message: u32,
    hicon: *mut c_void,
    tip: [u16; 128],
    state: u32,
    state_mask: u32,
    info: [u16; 256],
    timeout_or_version: u32,
    info_title: [u16; 64],
    info_flags: u32,
    guid_item: [u8; 16],
    balloon_icon: *mut c_void,
}

type WndProc = extern "system" fn(HWND, u32, usize, isize) -> isize;

#[repr(C)]
struct WndClassW {
    style: u32,
    wnd_proc: WndProc,
    cls_extra: i32,
    wnd_extra: i32,
    instance: *mut c_void,
    icon: *mut c_void,
    cursor: *mut c_void,
    background: *mut c_void,
    menu_name: *const u16,
    class_name: *const u16,
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassW(class: *const WndClassW) -> u16;
    fn CreateWindowExW(
        ex_style: u32,
        class_name: *const u16,
        window_name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: HWND,
        menu: *mut c_void,
        instance: *mut c_void,
        param: *mut c_void,
    ) -> HWND;
    fn DefWindowProcW(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> isize;
    fn GetMessageW(msg: *mut MSG, hwnd: HWND, min: u32, max: u32) -> i32;
    fn TranslateMessage(msg: *const MSG) -> i32;
    fn DispatchMessageW(msg: *const MSG) -> isize;
    fn PostMessageW(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> i32;
    fn DestroyWindow(hwnd: HWND) -> i32;
    fn GetCursorPos(point: *mut POINT) -> i32;
    fn SetForegroundWindow(hwnd: HWND) -> i32;
    fn CreatePopupMenu() -> *mut c_void;
    fn AppendMenuW(menu: *mut c_void, flags: u32, id: usize, text: *const u16) -> i32;
    fn DestroyMenu(menu: *mut c_void) -> i32;
    fn SetMenuDefaultItem(menu: *mut c_void, item: u32, by_pos: u32) -> i32;
    fn TrackPopupMenu(
        menu: *mut c_void,
        flags: u32,
        x: i32,
        y: i32,
        reserved: i32,
        hwnd: HWND,
        rect: *const c_void,
    ) -> i32;
}

#[link(name = "shell32")]
extern "system" {
    fn Shell_NotifyIconW(message: u32, data: *mut NotifyIconDataW) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> *mut c_void;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Start the tray thread (idempotent enough: called once at startup).
pub fn spawn() {
    std::thread::Builder::new()
        .name("tta-tray".into())
        .spawn(|| unsafe { run() })
        .ok();
}

unsafe fn run() {
    let class = wide("TtaPlayerTrayWnd");
    let instance = GetModuleHandleW(std::ptr::null());
    let wc = WndClassW {
        style: 0,
        wnd_proc: wnd_proc,
        cls_extra: 0,
        wnd_extra: 0,
        instance,
        icon: std::ptr::null_mut(),
        cursor: std::ptr::null_mut(),
        background: std::ptr::null_mut(),
        menu_name: std::ptr::null(),
        class_name: class.as_ptr(),
    };
    RegisterClassW(&wc);
    // A plain hidden tool window (not `HWND_MESSAGE`): message-only windows
    // are not reachable through `FindWindowW`, which the second-launch path
    // needs in order to ask the running player to come out of the tray.
    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW,
        class.as_ptr(),
        class.as_ptr(),
        0,
        0,
        0,
        0,
        0,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        instance,
        std::ptr::null_mut(),
    );
    if hwnd.is_null() {
        return;
    }
    let icon = win32::ico_hicon(16, 16, 16);
    add_icon(hwnd, icon);

    let mut msg: MSG = std::mem::zeroed();
    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    // Only reached if the message loop ends; leave the area clean.
    remove_icon(hwnd);
    DestroyWindow(hwnd);
}

unsafe fn add_icon(hwnd: HWND, hicon: *mut c_void) {
    let mut nid: NotifyIconDataW = std::mem::zeroed();
    nid.cb_size = std::mem::size_of::<NotifyIconDataW>() as u32;
    nid.hwnd = hwnd;
    nid.uid = 1;
    nid.flags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.callback_message = WM_TRAY_CALLBACK;
    nid.hicon = hicon;
    for (i, c) in "千千静听（点击回到主界面）".encode_utf16().enumerate() {
        if i < nid.tip.len() - 1 {
            nid.tip[i] = c;
        }
    }
    Shell_NotifyIconW(NIM_ADD, &mut nid);
}

unsafe fn remove_icon(hwnd: HWND) {
    let mut nid: NotifyIconDataW = std::mem::zeroed();
    nid.cb_size = std::mem::size_of::<NotifyIconDataW>() as u32;
    nid.hwnd = hwnd;
    nid.uid = 1;
    Shell_NotifyIconW(NIM_DELETE, &mut nid);
}

/// Pop a balloon out of the tray icon ("还在后台播放，点图标回到主界面").
///
/// Windows 11 hides new tray icons in the overflow flyout, so without this the
/// icon is easy to lose.
pub fn balloon(text: &str) {
    let class = wide("TtaPlayerTrayWnd");
    let hwnd = win32::find_window_by_class(class.as_ptr());
    if hwnd.is_null() {
        return;
    }
    unsafe {
        let mut nid: NotifyIconDataW = std::mem::zeroed();
        nid.cb_size = std::mem::size_of::<NotifyIconDataW>() as u32;
        nid.hwnd = hwnd;
        nid.uid = 1;
        nid.flags = NIF_INFO;
        for (i, c) in text.encode_utf16().enumerate() {
            if i < nid.info.len() - 1 {
                nid.info[i] = c;
            }
        }
        for (i, c) in "千千静听".encode_utf16().enumerate() {
            if i < nid.info_title.len() - 1 {
                nid.info_title[i] = c;
            }
        }
        nid.info_flags = NIIF_INFO;
        nid.timeout_or_version = 5000;
        Shell_NotifyIconW(NIM_MODIFY, &mut nid);
    }
}

extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> isize {
    match msg {
        WM_TRAY_CALLBACK => {
            // With the classic (version 0) protocol the click message lands in
            // lParam, so a single left click can restore the player.
            match lparam as u32 {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                    CMD.store(CMD_SHOW, Ordering::SeqCst);
                }
                WM_RBUTTONUP | WM_CONTEXTMENU => unsafe { popup_menu(hwnd) },
                _ => {}
            }
            0
        }
        WM_SHOW_REQUEST => {
            CMD.store(CMD_SHOW, Ordering::SeqCst);
            0
        }
        WM_DESTROY => 0,
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe fn popup_menu(hwnd: HWND) {
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }
    let labels = [
        wide("显示主界面"),
        wide(if PLAYING.load(Ordering::Relaxed) { "暂停" } else { "播放" }),
        wide("上一首"),
        wide("下一首"),
        wide("退出千千静听"),
    ];
    AppendMenuW(menu, MF_STRING, 1, labels[0].as_ptr());
    AppendMenuW(menu, MF_STRING, 2, labels[1].as_ptr());
    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
    AppendMenuW(menu, MF_STRING, 3, labels[2].as_ptr());
    AppendMenuW(menu, MF_STRING, 4, labels[3].as_ptr());
    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
    AppendMenuW(menu, MF_STRING, 5, labels[4].as_ptr());
    SetMenuDefaultItem(menu, 1, 0);

    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    // Without the foreground the menu would not dismiss when clicking away.
    SetForegroundWindow(hwnd);
    let pick = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
        pt.x,
        pt.y,
        0,
        hwnd,
        std::ptr::null(),
    );
    DestroyMenu(menu);
    PostMessageW(hwnd, WM_NULL, 0, 0);

    let cmd = match pick {
        1 => Some(CMD_SHOW),
        2 => Some(CMD_TOGGLE),
        3 => Some(CMD_PREV),
        4 => Some(CMD_NEXT),
        5 => Some(CMD_EXIT),
        _ => None,
    };
    if let Some(c) = cmd {
        CMD.store(c, Ordering::SeqCst);
    }
}

/// Ask the running player (possibly hidden in the tray) to show itself.
///
/// Used when a second copy of the exe is launched: that process quits right
/// away, and this message makes the first one restore its windows — which a
/// plain `ShowWindow` could not do, because the app also has to leave its
/// "minimized to tray" state.
pub fn request_show() -> bool {
    let class = wide("TtaPlayerTrayWnd");
    let hwnd = win32::find_window_by_class(class.as_ptr());
    if hwnd.is_null() {
        return false;
    }
    unsafe { PostMessageW(hwnd, WM_SHOW_REQUEST, 0, 0) != 0 }
}
