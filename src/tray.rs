use std::ffi::c_void;
use std::mem::size_of;
use std::process::Command;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::SystemTime;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, SetProcessWorkingSetSize};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE,
    NIM_SETVERSION, NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconFromResourceEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyMenu, DestroyWindow, DispatchMessageW, FindWindowExW, GetCursorPos, GetMessageW,
    GetSystemMetrics, LoadImageW, MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassExW,
    RegisterWindowMessageW, SetForegroundWindow, SetMenuDefaultItem, ShowWindow, TrackPopupMenu,
    TranslateMessage, HICON, HMENU, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG,
    SW_RESTORE, TPM_RETURNCMD, TPM_RIGHTBUTTON, WNDCLASSEXW, WINDOW_EX_STYLE, WINDOW_STYLE,
    IMAGE_FLAGS, IMAGE_ICON, LR_DEFAULTCOLOR, MB_ICONWARNING, MB_OK, SM_CXSMICON, SM_CYSMICON,
};

use crate::autostart;
use crate::config::{self, Action, Config, Group, Settings};
use crate::runner;
use crate::util;

const WM_TRAYICON: u32 = 0x8001; // WM_APP + 1
const WM_NULL_MSG: u32 = 0x0000;
const WM_DESTROY_MSG: u32 = 0x0002;
const WM_CLOSE_MSG: u32 = 0x0010;
const EVT_CONTEXTMENU: u32 = 0x007B; // WM_CONTEXTMENU as tray callback event
const EVT_SELECT: u32 = 0x0400; // NIN_SELECT
const EVT_KEYSELECT: u32 = 0x0401; // NIN_KEYSELECT

enum MenuCmd {
    OpenGui,
    Run { group_id: String, action_id: String },
    ToggleAutostart,
    Quit,
}

struct TrayState {
    config: Config,
    config_mtime: Option<SystemTime>,
    /// HICON stored as isize so the state can live in a static Mutex (Send).
    icon: isize,
}

static STATE: OnceLock<Mutex<TrayState>> = OnceLock::new();

fn state_lock() -> MutexGuard<'static, TrayState> {
    STATE
        .get()
        .expect("tray state not initialised")
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn refresh_config(st: &mut TrayState) {
    let m = config::mtime();
    if m != st.config_mtime {
        if let Some(c) = config::try_load() {
            st.config = c;
        }
        st.config_mtime = m;
    }
}

/// True when the window belongs to a PullPilot process (another editor or app can
/// easily have "PullPilot" in its title, e.g. a repo folder open in Zed).
fn window_is_ours(hwnd: HWND) -> bool {
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return false;
        }
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_FORMAT(0), windows::core::PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        if !ok {
            return false;
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        let found = path.rsplit(['\\', '/']).next().unwrap_or("").to_ascii_lowercase();
        let ours = std::env::current_exe()
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()))
            .unwrap_or_default();
        !ours.is_empty() && found == ours
    }
}

/// Bring the already open GUI window to the front; true when one was found.
pub fn focus_existing_gui() -> bool {
    unsafe {
        let mut prev = HWND::default();
        loop {
            let Ok(hwnd) = FindWindowExW(HWND::default(), prev, PCWSTR::null(), w!("PullPilot")) else {
                break;
            };
            if hwnd.0.is_null() {
                break;
            }
            if window_is_ours(hwnd) {
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
                return true;
            }
            prev = hwnd;
        }
    }
    false
}

/// Ask any open editor window owned by this exe to close. The editor sees the
/// close request in its update loop, flushes a pending save and exits.
fn close_gui_windows() {
    unsafe {
        let mut prev = HWND::default();
        loop {
            let Ok(hwnd) = FindWindowExW(HWND::default(), prev, PCWSTR::null(), w!("PullPilot")) else {
                break;
            };
            if hwnd.0.is_null() {
                break;
            }
            if window_is_ours(hwnd) {
                let _ = PostMessageW(hwnd, WM_CLOSE_MSG, WPARAM(0), LPARAM(0));
            }
            prev = hwnd;
        }
    }
}

fn open_gui() {
    if focus_existing_gui() {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Err(e) = Command::new(exe).arg("--gui").spawn() {
            util::log_line(&format!("could not start GUI: {e}"));
        }
    }
}

fn message_box(hwnd: HWND, text: &str) {
    let t = util::wide(text);
    let c = util::wide("PullPilot");
    unsafe {
        MessageBoxW(hwnd, PCWSTR(t.as_ptr()), PCWSTR(c.as_ptr()), MB_OK | MB_ICONWARNING);
    }
}

fn make_nid(hwnd: HWND, icon: HICON) -> NOTIFYICONDATAW {
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    nid.uCallbackMessage = WM_TRAYICON;
    nid.hIcon = icon;
    let tip = util::wide("PullPilot");
    let n = tip.len().min(nid.szTip.len());
    nid.szTip[..n].copy_from_slice(&tip[..n]);
    nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    nid
}

unsafe fn add_icon(hwnd: HWND, icon: HICON) -> bool {
    let nid = make_nid(hwnd, icon);
    if !Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
        return false;
    }
    let _ = Shell_NotifyIconW(NIM_SETVERSION, &nid);
    true
}

fn taskbar_created_msg() -> u32 {
    static MSG: OnceLock<u32> = OnceLock::new();
    *MSG.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

unsafe fn load_tray_icon(hinst: HINSTANCE) -> HICON {
    // Prefer the multi-size icon embedded in the exe (windres resource id 1).
    let cx = GetSystemMetrics(SM_CXSMICON);
    let cy = GetSystemMetrics(SM_CYSMICON);
    if let Ok(h) = LoadImageW(hinst, PCWSTR(1 as *const u16), IMAGE_ICON, cx, cy, LR_DEFAULTCOLOR) {
        if !h.0.is_null() {
            return HICON(h.0);
        }
    }
    // Fallback: build the HICON from the .ico bytes compiled into the binary.
    let bytes: &[u8] = include_bytes!("../assets/pullpilot.ico");
    if let Some(e) = util::ico_entry(bytes, 32) {
        if let Ok(h) = CreateIconFromResourceEx(
            e.data,
            true,
            0x0003_0000,
            e.width as i32,
            e.height as i32,
            IMAGE_FLAGS(0),
        ) {
            if !h.0.is_null() {
                return h;
            }
        }
    }
    HICON::default()
}

unsafe fn build_menu(st: &mut TrayState) -> Option<(HMENU, Vec<(u32, MenuCmd)>)> {
    refresh_config(st);
    let hmenu = CreatePopupMenu().ok()?;
    let mut cmds: Vec<(u32, MenuCmd)> = Vec::new();
    let mut next_id: u32 = 100;

    let open_id = next_id;
    next_id += 1;
    let t = util::wide("&Open PullPilot");
    let _ = AppendMenuW(hmenu, MF_STRING, open_id as usize, PCWSTR(t.as_ptr()));
    let _ = SetMenuDefaultItem(hmenu, open_id, 0);
    cmds.push((open_id, MenuCmd::OpenGui));

    let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());

    for group in &st.config.groups {
        let sub = match CreatePopupMenu() {
            Ok(s) => s,
            Err(_) => continue,
        };
        if group.actions.is_empty() {
            let t = util::wide("(no actions)");
            let _ = AppendMenuW(sub, MF_STRING | MF_GRAYED, 0, PCWSTR(t.as_ptr()));
        } else {
            for action in &group.actions {
                let id = next_id;
                next_id += 1;
                let label = if action.name.trim().is_empty() { "Untitled action" } else { action.name.trim() };
                let t = util::wide(label);
                let _ = AppendMenuW(sub, MF_STRING, id as usize, PCWSTR(t.as_ptr()));
                cmds.push((
                    id,
                    MenuCmd::Run { group_id: group.id.clone(), action_id: action.id.clone() },
                ));
            }
        }
        let name = if group.name.trim().is_empty() { "(unnamed group)" } else { group.name.trim() };
        let t = util::wide(name);
        let _ = AppendMenuW(hmenu, MF_POPUP, sub.0 as usize, PCWSTR(t.as_ptr()));
    }

    let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());

    let auto_id = next_id;
    next_id += 1;
    let checked = autostart::is_enabled();
    let t = util::wide("Start with &Windows");
    let _ = AppendMenuW(
        hmenu,
        if checked { MF_STRING | MF_CHECKED } else { MF_STRING },
        auto_id as usize,
        PCWSTR(t.as_ptr()),
    );
    cmds.push((auto_id, MenuCmd::ToggleAutostart));

    let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());

    let quit_id = next_id;
    let t = util::wide("&Quit PullPilot");
    let _ = AppendMenuW(hmenu, MF_STRING, quit_id as usize, PCWSTR(t.as_ptr()));
    cmds.push((quit_id, MenuCmd::Quit));

    Some((hmenu, cmds))
}

fn run_from_menu(hwnd: HWND, group_id: &str, action_id: &str) {
    let found: Option<(Settings, Group, Action)> = {
        let mut guard = state_lock();
        refresh_config(&mut guard);
        let mut out = None;
        'outer: for g in &guard.config.groups {
            if g.id == group_id {
                for a in &g.actions {
                    if a.id == action_id {
                        out = Some((guard.config.settings.clone(), g.clone(), a.clone()));
                        break 'outer;
                    }
                }
            }
        }
        out
    };
    match found {
        None => util::log_line(&format!("action not found: {group_id}/{action_id}")),
        Some((settings, group, action)) => {
            if let Err(e) = runner::run_action(&settings, &group, &action) {
                util::log_line(&format!("run failed: {e}"));
                message_box(hwnd, &e);
            }
        }
    }
}

unsafe fn show_menu(hwnd: HWND) {
    let built = {
        let mut guard = state_lock();
        build_menu(&mut guard)
    };
    let Some((hmenu, cmds)) = built else {
        return;
    };
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd);
    let sel = TrackPopupMenu(hmenu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, None);
    let _ = PostMessageW(hwnd, WM_NULL_MSG, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(hmenu);
    let sel = sel.0 as u32;
    if sel == 0 {
        return;
    }
    match cmds.iter().find(|(id, _)| *id == sel).map(|(_, c)| c) {
        Some(MenuCmd::OpenGui) => open_gui(),
        Some(MenuCmd::ToggleAutostart) => {
            let cur = autostart::is_enabled();
            if let Err(e) = autostart::set_enabled(!cur) {
                util::log_line(&format!("autostart toggle failed: {e}"));
                message_box(hwnd, &e);
            }
        }
        Some(MenuCmd::Quit) => {
            close_gui_windows();
            let _ = DestroyWindow(hwnd);
        }
        Some(MenuCmd::Run { group_id, action_id }) => run_from_menu(hwnd, group_id, action_id),
        None => {}
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TRAYICON => {
            let event = (lparam.0 & 0xFFFF) as u32;
            match event {
                EVT_CONTEXTMENU => show_menu(hwnd),
                EVT_SELECT | EVT_KEYSELECT => open_gui(),
                _ => {}
            }
            LRESULT(0)
        }
        WM_CLOSE_MSG => {
            close_gui_windows();
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY_MSG => {
            if let Some(st) = STATE.get() {
                let guard = st.lock().unwrap_or_else(|e| e.into_inner());
                let nid = make_nid(hwnd, HICON(guard.icon as *mut c_void));
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => {
            let tc = taskbar_created_msg();
            if tc != 0 && msg == tc {
                if let Some(st) = STATE.get() {
                    let guard = st.lock().unwrap_or_else(|e| e.into_inner());
                    let _ = add_icon(hwnd, HICON(guard.icon as *mut c_void));
                }
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    }
}

pub fn run() {
    unsafe {
        // Single instance: the mutex is intentionally kept for the process lifetime.
        // Launching the exe again while the tray is already running opens (or
        // focuses) the editor, so the Start Menu shortcut stays useful.
        if let Ok(handle) = CreateMutexW(None, false, w!("Local\\PullPilot.Tray")) {
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(handle);
                open_gui();
                return;
            }
            let _ = handle;
        }

        let hmod = match GetModuleHandleW(None) {
            Ok(h) => h,
            Err(_) => return,
        };
        let hinst = HINSTANCE(hmod.0);
        let icon = load_tray_icon(hinst);

        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: Default::default(),
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: icon,
            hCursor: Default::default(),
            hbrBackground: Default::default(),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: w!("PullPilotTrayHost"),
            hIconSm: icon,
        };
        RegisterClassExW(&wc);

        let hwnd = match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("PullPilotTrayHost"),
            w!("PullPilot Tray Host"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            HWND::default(),
            HMENU::default(),
            hinst,
            None,
        ) {
            Ok(h) => h,
            Err(e) => {
                util::log_line(&format!("CreateWindowExW failed: {e}"));
                return;
            }
        };

        let config = config::load_or_seed();
        let m = config::mtime();
        let _ = STATE.set(Mutex::new(TrayState { config, config_mtime: m, icon: icon.0 as isize }));

        if !add_icon(hwnd, icon) {
            util::log_line("Shell_NotifyIconW(NIM_ADD) failed");
        }

        // Hand the unused startup pages back to Windows (same as "Empty Working Set" in
        // Task Manager): the idle daemon then really shows its ~2 MB private footprint.
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
    }
}
