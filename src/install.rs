//! Self-install: put the single-file player into the user's program folder,
//! make the usual shortcuts and register it in "Apps & features".
//!
//! The player ships as one self-contained .exe (logo, icons and fonts are
//! compiled in), so "installing" is mostly a matter of copying that file
//! somewhere permanent and telling Windows about it:
//!
//! * `%LOCALAPPDATA%\Programs\千千静听\tta-player.exe` — per user, so no UAC
//!   prompt is needed;
//! * `桌面\千千静听.lnk`, `开始菜单\程序\千千静听\{千千静听, 卸载千千静听}.lnk`;
//! * `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\TtaPlayer`,
//!   which is what makes the entry appear under 设置 → 应用.
//!
//! Shortcuts are real `.lnk` shell links, written through the `IShellLinkW` /
//! `IPersistFile` vtables (the crate deliberately has no `windows`-crate
//! dependency, so the interfaces are declared by hand).

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const APP_NAME: &str = "千千静听";
pub const EXE_NAME: &str = "tta-player.exe";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\TtaPlayer";
/// Shown in "设置 → 应用" next to the version.
const PUBLISHER: &str = "千千静听";

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// ---------------------------------------------------------------- COM glue

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid {
    d1: u32,
    d2: u16,
    d3: u16,
    d4: [u8; 8],
}

const CLSID_SHELL_LINK: Guid = Guid {
    d1: 0x0002_1401,
    d2: 0,
    d3: 0,
    d4: [0xC0, 0, 0, 0, 0, 0, 0, 0x46],
};
const IID_ISHELL_LINK_W: Guid = Guid {
    d1: 0x0002_14F9,
    d2: 0,
    d3: 0,
    d4: [0xC0, 0, 0, 0, 0, 0, 0, 0x46],
};
const IID_IPERSIST_FILE: Guid = Guid {
    d1: 0x0000_010B,
    d2: 0,
    d3: 0,
    d4: [0xC0, 0, 0, 0, 0, 0, 0, 0x46],
};
/// `FOLDERID_Desktop` — the *user's* desktop, which may live in OneDrive.
const FOLDERID_DESKTOP: Guid = Guid {
    d1: 0xB4BF_CC3A,
    d2: 0xDB2C,
    d3: 0x424C,
    d4: [0xB0, 0x29, 0x7F, 0xE9, 0x9A, 0x87, 0xC6, 0x41],
};
/// `FOLDERID_Programs` — the start menu's "程序" folder.
const FOLDERID_PROGRAMS: Guid = Guid {
    d1: 0xA77F_5D77,
    d2: 0x2E2B,
    d3: 0x44C3,
    d4: [0xA6, 0xA2, 0xAB, 0xA6, 0x01, 0x05, 0x4A, 0x51],
};
/// `FOLDERID_LocalAppData`.
const FOLDERID_LOCAL_APP_DATA: Guid = Guid {
    d1: 0xF1B3_2785,
    d2: 0x6FBA,
    d3: 0x4FCF,
    d4: [0x9D, 0x55, 0x7B, 0x8E, 0x7F, 0x15, 0x70, 0x91],
};

#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(reserved: *mut c_void, coinit: u32) -> i32;
    fn CoCreateInstance(
        rclsid: *const Guid,
        outer: *mut c_void,
        clsctx: u32,
        riid: *const Guid,
        out: *mut *mut c_void,
    ) -> i32;
    fn CoTaskMemFree(p: *mut c_void);
}

#[link(name = "shell32")]
extern "system" {
    fn SHGetKnownFolderPath(
        rfid: *const Guid,
        flags: u32,
        token: *mut c_void,
        out: *mut *mut u16,
    ) -> i32;
}

#[link(name = "advapi32")]
extern "system" {
    fn RegCreateKeyExW(
        key: usize,
        sub: *const u16,
        reserved: u32,
        class: *const u16,
        options: u32,
        sam: u32,
        sa: *const c_void,
        out: *mut usize,
        disposition: *mut u32,
    ) -> i32;
    fn RegSetValueExW(
        key: usize,
        name: *const u16,
        reserved: u32,
        ty: u32,
        data: *const u8,
        len: u32,
    ) -> i32;
    fn RegOpenKeyExW(
        key: usize,
        sub: *const u16,
        options: u32,
        sam: u32,
        out: *mut usize,
    ) -> i32;
    fn RegDeleteTreeW(key: usize, sub: *const u16) -> i32;
    fn RegCloseKey(key: usize) -> i32;
}

const HKEY_CURRENT_USER: usize = 0x8000_0001;
const KEY_READ: u32 = 0x0002_0019;
const KEY_WRITE: u32 = 0x0002_0006;
const REG_SZ: u32 = 1;
const REG_DWORD: u32 = 4;

// ------------------------------------------------------------- paths/probe

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn wide_path(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

fn known_folder(id: &Guid) -> Option<PathBuf> {
    unsafe {
        let mut raw: *mut u16 = std::ptr::null_mut();
        if SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut raw) != 0 || raw.is_null() {
            return None;
        }
        let len = (0..).take_while(|&i| *raw.add(i) != 0).count();
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(raw, len));
        CoTaskMemFree(raw as *mut c_void);
        Some(PathBuf::from(text))
    }
}

/// `%LOCALAPPDATA%\Programs\千千静听` — per-user, writable without admin.
pub fn install_dir() -> Option<PathBuf> {
    known_folder(&FOLDERID_LOCAL_APP_DATA)
        .map(|d| d.join("Programs").join(APP_NAME))
}

pub fn installed_exe() -> Option<PathBuf> {
    install_dir().map(|d| d.join(EXE_NAME))
}

pub fn current_exe() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from(EXE_NAME))
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// True when the running .exe *is* the installed copy.
pub fn running_installed() -> bool {
    match installed_exe() {
        Some(p) => p.exists() && same_file(&current_exe(), &p),
        None => false,
    }
}

fn uninstall_key_exists() -> bool {
    unsafe {
        let sub = wide(UNINSTALL_KEY);
        let mut key: usize = 0;
        let ok = RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_READ, &mut key) == 0;
        if ok {
            RegCloseKey(key);
        }
        ok
    }
}

/// Installed once the program file is in place (or Windows still has the
/// "Apps & features" entry for it).
pub fn is_installed() -> bool {
    installed_exe().map(|p| p.exists()).unwrap_or(false) || uninstall_key_exists()
}

pub fn desktop_link() -> Option<PathBuf> {
    known_folder(&FOLDERID_DESKTOP).map(|d| d.join(format!("{APP_NAME}.lnk")))
}

pub fn start_menu_dir() -> Option<PathBuf> {
    known_folder(&FOLDERID_PROGRAMS).map(|d| d.join(APP_NAME))
}

pub fn start_menu_link() -> Option<PathBuf> {
    start_menu_dir().map(|d| d.join(format!("{APP_NAME}.lnk")))
}

pub fn start_menu_uninstall_link() -> Option<PathBuf> {
    start_menu_dir().map(|d| d.join(format!("卸载{APP_NAME}.lnk")))
}

// ---------------------------------------------------------------- shortcuts

/// Write one `.lnk` shell link.
///
/// `icon` is normally the exe itself (index 0): `build.rs` compiles
/// `assets/logo.ico` into the PE resource section, so hiding the icon behind a
/// separate loose `.ico` file is no longer necessary — shortcut, taskbar and
/// file all resolve to the same embedded image.
unsafe fn write_link(
    link: &Path,
    target: &Path,
    args: Option<&str>,
    desc: &str,
    icon: Option<&Path>,
) -> Result<(), String> {
    // RPC_E_CHANGED_MODE just means someone already initialised COM for us.
    CoInitializeEx(std::ptr::null_mut(), 0x2);

    let mut obj: *mut c_void = std::ptr::null_mut();
    let hr = CoCreateInstance(
        &CLSID_SHELL_LINK,
        std::ptr::null_mut(),
        1, // CLSCTX_INPROC_SERVER
        &IID_ISHELL_LINK_W,
        &mut obj,
    );
    if hr != 0 || obj.is_null() {
        return Err(format!("无法创建快捷方式（COM 0x{hr:08X}）"));
    }

    let vt = *(obj as *const *const usize);
    let call_str = |slot: usize, text: &[u16]| -> i32 {
        let f: extern "system" fn(*mut c_void, *const u16) -> i32 =
            std::mem::transmute(*vt.add(slot));
        f(obj, text.as_ptr())
    };

    // IShellLinkW vtable: 9 SetWorkingDirectory, 7 SetDescription,
    // 11 SetArguments, 17 SetIconLocation, 20 SetPath.
    let target_w = wide_path(target);
    call_str(20, &target_w);
    if let Some(dir) = target.parent() {
        call_str(9, &wide_path(dir));
    }
    call_str(7, &wide(desc));
    if let Some(a) = args {
        call_str(11, &wide(a));
    }
    if let Some(ico) = icon {
        let ico_w = wide_path(ico);
        let f: extern "system" fn(*mut c_void, *const u16, i32) -> i32 =
            std::mem::transmute(*vt.add(17));
        f(obj, ico_w.as_ptr(), 0);
    }

    // Persist through IPersistFile::Save.
    let query: extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32 =
        std::mem::transmute(*vt.add(0));
    let mut file: *mut c_void = std::ptr::null_mut();
    let hr = query(obj, &IID_IPERSIST_FILE, &mut file);
    if hr != 0 || file.is_null() {
        let release: extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(*vt.add(2));
        release(obj);
        return Err(format!("无法写入快捷方式（COM 0x{hr:08X}）"));
    }
    let fvt = *(file as *const *const usize);
    let save: extern "system" fn(*mut c_void, *const u16, i32) -> i32 =
        std::mem::transmute(*fvt.add(6));
    let link_w = wide_path(link);
    let hr = save(file, link_w.as_ptr(), 1);
    let release_f: extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(*fvt.add(2));
    release_f(file);
    let release_o: extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(*vt.add(2));
    release_o(obj);
    if hr != 0 {
        return Err(format!("无法写入快捷方式（COM 0x{hr:08X}）"));
    }
    Ok(())
}

// ----------------------------------------------------------------- registry

fn reg_write_strings(key: usize, values: &[(&str, &str)]) {
    for (name, value) in values {
        let n = wide(name);
        let v = wide(value);
        unsafe {
            RegSetValueExW(
                key,
                n.as_ptr(),
                0,
                REG_SZ,
                v.as_ptr() as *const u8,
                (v.len() * 2) as u32,
            );
        }
    }
}

fn reg_write_dwords(key: usize, values: &[(&str, u32)]) {
    for (name, value) in values {
        let n = wide(name);
        let bytes = value.to_le_bytes();
        unsafe {
            RegSetValueExW(key, n.as_ptr(), 0, REG_DWORD, bytes.as_ptr(), 4);
        }
    }
}

/// Add (or refresh) the "设置 → 应用" entry.
fn register_uninstall(dir: &Path, exe: &Path, exe_bytes: u64) -> Result<(), String> {
    let sub = wide(UNINSTALL_KEY);
    let mut key: usize = 0;
    let mut disp: u32 = 0;
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            sub.as_ptr(),
            0,
            std::ptr::null(),
            0,
            KEY_WRITE,
            std::ptr::null(),
            &mut key,
            &mut disp,
        )
    };
    if rc != 0 || key == 0 {
        return Err(format!("无法写入注册表（{rc}）"));
    }
    let exe_q = format!("\"{}\"", exe.display());
    let uninstall_cmd = format!("{exe_q} --uninstall");
    reg_write_strings(
        key,
        &[
            ("DisplayName", APP_NAME),
            ("DisplayVersion", VERSION),
            ("Publisher", PUBLISHER),
            ("InstallLocation", &dir.display().to_string()),
            ("DisplayIcon", &format!("{},0", exe.display())),
            ("UninstallString", &uninstall_cmd),
            ("QuietUninstallString", &uninstall_cmd),
            ("Comments", "千千静听复刻版：Rust + egui 实现的 TTPlayer 风格播放器"),
        ],
    );
    reg_write_dwords(
        key,
        &[
            ("NoModify", 1),
            ("NoRepair", 1),
            ("EstimatedSize", (exe_bytes / 1024).max(1) as u32),
        ],
    );
    unsafe { RegCloseKey(key) };
    Ok(())
}

// ------------------------------------------------------------------ install

/// Anything the dialog needs to say while the install runs in the background.
pub enum Event {
    Step(&'static str),
    Done(Result<(), String>),
}

/// Cross-thread mailbox between the installer thread and the UI. A queue
/// (rather than a channel handle stored in the app state) keeps the app struct
/// free of Windows-only types.
static EVENTS: Mutex<Vec<Event>> = Mutex::new(Vec::new());

fn push_event(ev: Event) {
    if let Ok(mut q) = EVENTS.lock() {
        q.push(ev);
    }
}

/// Next message from the installer thread, if any.
pub fn next_event() -> Option<Event> {
    let mut q = EVENTS.lock().ok()?;
    if q.is_empty() {
        None
    } else {
        Some(q.remove(0))
    }
}

/// Install (or repair) the per-user copy of the player.
///
/// `inherit_layout` carries the current playlist / window layout over to the
/// installed copy, so "install" does not feel like losing the session.
pub fn install(
    desktop: bool,
    start_menu: bool,
    inherit_layout: bool,
    progress: impl Fn(&'static str),
) -> Result<(), String> {
    let dir = install_dir().ok_or_else(|| "找不到用户程序目录".to_string())?;
    let exe = dir.join(EXE_NAME);
    let here = current_exe();

    progress("正在复制程序文件…");
    std::fs::create_dir_all(&dir).map_err(|e| format!("无法创建 {}：{e}", dir.display()))?;

    if !same_file(&here, &exe) {
        // Copy next to the target first, then rename: a partially copied .exe
        // must never end up as the installed program.
        let tmp = dir.join("tta-player.exe.new");
        std::fs::copy(&here, &tmp).map_err(|e| format!("复制程序文件失败：{e}"))?;
        std::fs::rename(&tmp, &exe).map_err(|e| format!("写入程序文件失败：{e}"))?;
    }

    // No loose .ico any more: `build.rs` embeds the icon into the executable,
    // so the shortcuts take it straight from there and the exe, the Start menu
    // and the taskbar finally show the same logo.
    let icon = exe.clone();

    if inherit_layout {
        let target = dir.join("tta-player-layout.json");
        if !target.exists() {
            if let Some(src) = here.parent().map(|d| d.join("tta-player-layout.json")) {
                let _ = std::fs::copy(src, &target);
            }
        }
    }

    if desktop || start_menu {
        progress("正在创建快捷方式…");
        if desktop {
            if let Some(link) = desktop_link() {
                unsafe { write_link(&link, &exe, None, APP_NAME, Some(&icon))? };
            }
        }
        if start_menu {
            if let Some(dir_link) = start_menu_dir() {
                std::fs::create_dir_all(&dir_link)
                    .map_err(|e| format!("无法创建开始菜单文件夹：{e}"))?;
                if let Some(link) = start_menu_link() {
                    unsafe { write_link(&link, &exe, None, APP_NAME, Some(&icon))? };
                }
                if let Some(link) = start_menu_uninstall_link() {
                    unsafe {
                        write_link(
                            &link,
                            &exe,
                            Some("--uninstall"),
                            &format!("卸载{APP_NAME}"),
                            Some(&icon),
                        )?
                    };
                }
            }
        }
    }

    progress("正在登记卸载信息…");
    let size = std::fs::metadata(&exe).map(|m| m.len()).unwrap_or(0);
    register_uninstall(&dir, &exe, size)?;

    progress("安装完成");
    Ok(())
}

/// Install on a background thread; progress arrives through [`next_event`].
pub fn install_async(desktop: bool, start_menu: bool, inherit_layout: bool) {
    std::thread::spawn(move || {
        let result = install(desktop, start_menu, inherit_layout, |s| {
            push_event(Event::Step(s));
        });
        push_event(Event::Done(result));
    });
}

// ---------------------------------------------------------------- uninstall

fn remove_file_if_exists(p: &Path) {
    if p.exists() {
        let _ = std::fs::remove_file(p);
    }
}

/// Run a `cmd.exe` line in the background with no console window.
///
/// `timeout` is deliberately avoided as a delay: it needs a console to read
/// from and fails immediately under `CREATE_NO_WINDOW`, which made the
/// "delete the folder after we exit" step race the still-running .exe.
/// `ping` waits just as well and works headless.
fn spawn_hidden(line: String) {
    let mut cmd = std::process::Command::new("cmd");
    cmd.arg("/c").raw_arg(line).creation_flags(CREATE_NO_WINDOW);
    let _ = cmd.spawn();
}

/// Remove shortcuts and the registry entry, then let a detached `cmd` delete
/// the program folder once this process is gone (the running .exe cannot
/// delete itself).
pub fn uninstall() -> Result<(), String> {
    let dir = install_dir().ok_or_else(|| "找不到安装目录".to_string())?;
    if let Some(link) = desktop_link() {
        remove_file_if_exists(&link);
    }
    if let Some(sm) = start_menu_dir() {
        if sm.exists() {
            let _ = std::fs::remove_dir_all(&sm);
        }
    }
    unsafe {
        let sub = wide(UNINSTALL_KEY);
        RegDeleteTreeW(HKEY_CURRENT_USER, sub.as_ptr());
    }
    // Builds before the icon moved into the exe dropped a loose `logo.ico`
    // here; clean it up if an old install left one behind.
    remove_file_if_exists(&dir.join("logo.ico"));

    // ~3 s, then a second attempt ~4 s later in case antivirus held the file.
    let d = dir.display().to_string();
    spawn_hidden(format!(
        "ping -n 4 127.0.0.1 >nul & rmdir /s /q \"{d}\" & \
         if exist \"{d}\" ping -n 5 127.0.0.1 >nul & if exist \"{d}\" rmdir /s /q \"{d}\""
    ));
    Ok(())
}

/// Start the freshly installed copy once this process has released the
/// single-instance lock, then quit.
pub fn relaunch_installed(exe: &Path) -> ! {
    spawn_hidden(format!(
        "ping -n 3 127.0.0.1 >nul & start \"\" \"{}\"",
        exe.display()
    ));
    std::process::exit(0);
}

/// True when another copy of the player currently owns the single-instance
/// mutex (uninstalling underneath a running player would fail).
pub fn another_instance_running() -> bool {
    unsafe {
        let name = wide("Local\\tta-player-single-instance");
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if handle.is_null() {
            return false;
        }
        const ERROR_ALREADY_EXISTS: u32 = 183;
        let exists = GetLastError() == ERROR_ALREADY_EXISTS;
        // Drop our handle either way: if we created it, it must not stay
        // locked, or the player could not start afterwards.
        CloseHandle(handle);
        exists
    }
}

#[link(name = "user32")]
extern "system" {
    fn MessageBoxW(hwnd: *mut c_void, text: *const u16, caption: *const u16, ty: u32) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateMutexW(attrs: *const c_void, owner: i32, name: *const u16) -> *mut c_void;
    fn CloseHandle(h: *mut c_void) -> i32;
    fn GetLastError() -> u32;
}

// -------------------------------------------------------------- first run

/// Should the "安装千千静听" card come up on this launch?
///
/// `portable` is the user's stored answer ("直接使用便携版，别再问了").
/// Development builds skip the card (they run from `target\`), unless
/// `TTA_FORCE_INSTALL_ASK=1` or `--install` asks for it explicitly.
pub fn should_prompt(portable: bool) -> bool {
    if std::env::var_os("TTA_FORCE_INSTALL_ASK").is_some()
        || std::env::args().any(|a| a == "--install")
    {
        return true;
    }
    if cfg!(debug_assertions) {
        return false;
    }
    if portable || running_installed() {
        return false;
    }
    !is_installed()
}

// ------------------------------------------------------------------- native

const MB_OK: u32 = 0x0000;
const MB_YESNO: u32 = 0x0004;
const MB_ICONQUESTION: u32 = 0x0020;
const MB_ICONINFORMATION: u32 = 0x0040;
const IDYES: i32 = 6;

/// Tiny native message box — used by `--uninstall`, which runs before any
/// window exists.
pub fn message_box(title: &str, text: &str, flags: u32) -> i32 {
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            wide(text).as_ptr(),
            wide(title).as_ptr(),
            flags,
        )
    }
}

/// The whole `--uninstall` flow: confirm, remove, explain.
pub fn uninstall_flow() {
    if !is_installed() {
        message_box(
            APP_NAME,
            "没有检测到已安装的千千静听。\r\n\r\n便携版直接删除程序文件即可。",
            MB_OK | MB_ICONINFORMATION,
        );
        return;
    }
    if another_instance_running() {
        message_box(
            APP_NAME,
            "千千静听正在运行。\r\n\r\n请先从托盘图标或主窗口退出程序，再重新运行卸载。",
            MB_OK | MB_ICONINFORMATION,
        );
        return;
    }
    let answer = message_box(
        &format!("卸载{APP_NAME}"),
        &format!(
            "确定要从这台电脑上卸载{APP_NAME}吗？\r\n\r\n\
             将删除程序文件、桌面与开始菜单快捷方式，\r\n\
             以及保存的播放列表和窗口布局。"
        ),
        MB_YESNO | MB_ICONQUESTION,
    );
    if answer != IDYES {
        return;
    }
    let _ = match uninstall() {
        Ok(()) => message_box(
            APP_NAME,
            "已卸载。\r\n\r\n程序文件夹会在几秒后清理完毕。",
            MB_OK | MB_ICONINFORMATION,
        ),
        Err(e) => message_box(
            &format!("卸载{APP_NAME}"),
            &format!("卸载没有完成：\r\n{e}"),
            MB_OK | MB_ICONINFORMATION,
        ),
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_dir_is_under_local_app_data() {
        let dir = install_dir().expect("known folder");
        assert!(dir.ends_with(format!("Programs\\{APP_NAME}")));
    }

    #[test]
    fn shortcut_paths_have_the_expected_names() {
        assert!(desktop_link().unwrap().ends_with(format!("{APP_NAME}.lnk")));
        assert!(start_menu_link().unwrap().ends_with(format!("{APP_NAME}.lnk")));
        assert!(start_menu_uninstall_link()
            .unwrap()
            .ends_with(format!("卸载{APP_NAME}.lnk")));
    }

    #[test]
    fn event_queue_is_fifo() {
        push_event(Event::Step("a"));
        push_event(Event::Step("b"));
        match next_event() {
            Some(Event::Step("a")) => {}
            _ => panic!("first event should be `a`"),
        }
        match next_event() {
            Some(Event::Step("b")) => {}
            _ => panic!("second event should be `b`"),
        }
        // Drain whatever a previous test may have left behind.
        while next_event().is_some() {}
    }
}
