use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFY_ICON_INFOTIP_FLAGS, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::app::{self, CaptureResult, DataJob, ModeJob, app, lock};
use crate::{log, theme, trigger, wmi};

pub enum ShellCmd {
    Balloon(String),
    Tooltip(String),
    RegisterTriggers,
    PanelShown,
    PanelHidden,
    StartCapture,
    StopCapture,
}

const WM_SHELL_CMD: u32 = WM_APP + 1;
const WM_HIDE_PANEL: u32 = WM_APP + 2;
const WM_CAPTURE_CANCEL: u32 = WM_APP + 3;
const WM_TRAY: u32 = WM_APP + 10;
const TRAY_ID: u32 = 1;
const TIMER_TRAY: usize = 1;
const TIMER_BIOS_RETRY: usize = 2;
const HOTKEY_ID_BASE: i32 = 100;

#[derive(Default)]
struct State {
    hwnd: HWND,
    hinst: HINSTANCE,
    icon: HICON,
    tray_added: bool,
    tray_phase: u32,
    started: Option<Instant>,
    tooltip: String,
    taskbar_created: u32,
    mouse_hook: Option<HHOOK>,
    kb_hook: Option<HHOOK>,
    hotkeys: HashMap<i32, String>,
    mods_down: Vec<u32>,
    hotkey_retry_remaining: u32,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

pub fn send(cmd: ShellCmd) {
    let a = app();
    let _ = a.shell_tx.send(cmd);
    let h = a.shell_hwnd.load(Ordering::SeqCst);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(h as *mut _)), WM_SHELL_CMD, WPARAM(0), LPARAM(0));
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn copy_into(dst: &mut [u16], s: &str) {
    let max = dst.len().saturating_sub(1);
    let mut n = 0;
    for (i, u) in s.encode_utf16().take(max).enumerate() {
        dst[i] = u;
        n = i + 1;
    }
    dst[n] = 0;
}

pub fn run() {
    unsafe {
        enable_dark_menus();
        let hinst: HINSTANCE = GetModuleHandleW(None).map(|m| m.into()).unwrap_or_default();
        let class = w!("HpPanelShellWindow");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let hwnd = match CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class,
            w!("HP Panel shell"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst),
            None,
        ) {
            Ok(h) => h,
            Err(e) => {
                log::write("shell window", &e.to_string());
                return;
            }
        };

        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        if taskbar_created != 0 {
            let _ = ChangeWindowMessageFilterEx(hwnd, taskbar_created, MSGFLT_ALLOW, None);
        }

        with(|s| {
            s.hwnd = hwnd;
            s.hinst = hinst;
            s.icon = load_icon(hinst);
            s.taskbar_created = taskbar_created;
            s.started = Some(Instant::now());
            s.tooltip = "HP Panel".into();
        });
        app().shell_hwnd.store(hwnd.0 as isize, Ordering::SeqCst);

        SetTimer(Some(hwnd), TIMER_TRAY, 500, None);
        SetTimer(Some(hwnd), TIMER_BIOS_RETRY, 5000, None);
        let failed = register_triggers_inner(false);
        if !failed.is_empty() {
            with(|s| s.hotkey_retry_remaining = 2);
        }
        drain_commands();

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe fn load_icon(hinst: HINSTANCE) -> HICON {
    unsafe {
        let cx = GetSystemMetrics(SM_CXSMICON);
        let cy = GetSystemMetrics(SM_CYSMICON);
        #[allow(clippy::manual_dangling_ptr)]
        let id = PCWSTR(1 as *const u16);
        match LoadImageW(Some(hinst), id, IMAGE_ICON, cx, cy, LR_DEFAULTCOLOR) {
            Ok(h) if !h.0.is_null() => HICON(h.0),
            _ => LoadIconW(None, IDI_APPLICATION).unwrap_or_default(),
        }
    }
}

unsafe fn enable_dark_menus() {
    unsafe {
        let Ok(ux) = LoadLibraryW(w!("uxtheme.dll")) else {
            return;
        };
        if let Some(f) = GetProcAddress(ux, windows::core::PCSTR(135 as *const u8)) {
            let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(f);
            set_mode(1);
        }
        flush_menu_themes();
    }
}

unsafe fn flush_menu_themes() {
    unsafe {
        let Ok(ux) = LoadLibraryW(w!("uxtheme.dll")) else {
            return;
        };
        if let Some(f) = GetProcAddress(ux, windows::core::PCSTR(136 as *const u8)) {
            let flush: unsafe extern "system" fn() = std::mem::transmute(f);
            flush();
        }
    }
}

unsafe fn nid(s: &State) -> NOTIFYICONDATAW {
    let mut n = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: s.hwnd,
        uID: TRAY_ID,
        ..Default::default()
    };
    n.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    n.uCallbackMessage = WM_TRAY;
    n.hIcon = s.icon;
    copy_into(&mut n.szTip, &s.tooltip);
    n
}

fn tray_add() {
    let n = with(|s| unsafe { nid(s) });
    let ok = unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &n);
        Shell_NotifyIconW(NIM_ADD, &n).as_bool()
    };
    with(|s| s.tray_added = ok);
}

fn tray_remove() {
    let n = with(|s| unsafe { nid(s) });
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &n);
    }
    with(|s| s.tray_added = false);
}

fn tray_tooltip(tip: &str) {
    let mut t: String = tip.chars().take(63).collect();
    if t.is_empty() {
        t = "HP Panel".into();
    }
    let (added, n) = with(|s| {
        s.tooltip = t;
        (s.tray_added, unsafe { nid(s) })
    });
    if added {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &n);
        }
    }
}

fn tray_balloon(msg: &str) {
    let (added, mut n) = with(|s| (s.tray_added, unsafe { nid(s) }));
    if !added {
        return;
    }
    n.uFlags = NIF_INFO;
    copy_into(&mut n.szInfoTitle, "HP Panel");
    copy_into(&mut n.szInfo, msg);
    n.dwInfoFlags = NOTIFY_ICON_INFOTIP_FLAGS(0x80);
    n.Anonymous.uTimeout = 5000;
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &n);
    }
}

fn on_tray_timer() {
    let (hwnd, phase, elapsed) = with(|s| {
        (
            s.hwnd,
            s.tray_phase,
            s.started.map(|t| t.elapsed().as_millis()).unwrap_or(0),
        )
    });
    unsafe {
        match phase {
            0 => {
                let tray = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).unwrap_or_default();
                if tray.0.is_null() && elapsed < 120_000 {
                    return;
                }
                tray_add();
                with(|s| s.tray_phase = 1);
                SetTimer(Some(hwnd), TIMER_TRAY, 4000, None);
            }
            1 | 2 => {
                tray_add();
                with(|s| s.tray_phase += 1);
                SetTimer(Some(hwnd), TIMER_TRAY, 15000, None);
                let retries = with(|s| s.hotkey_retry_remaining);
                if retries > 0 {
                    let failed = register_triggers_inner(false);
                    let retries = with(|s| {
                        s.hotkey_retry_remaining = s.hotkey_retry_remaining.saturating_sub(1);
                        s.hotkey_retry_remaining
                    });
                    if failed.is_empty() || retries == 0 {
                        with(|s| s.hotkey_retry_remaining = 0);
                        if !failed.is_empty() {
                            tray_balloon(&format!("Could not register: {}.", failed.join(", ")));
                        }
                    }
                }
            }
            _ => {
                let _ = KillTimer(Some(hwnd), TIMER_TRAY);
            }
        }
    }
}

fn drain_commands() {
    let rx = app().shell_rx.clone();
    while let Ok(cmd) = rx.try_recv() {
        match cmd {
            ShellCmd::Balloon(m) => tray_balloon(&m),
            ShellCmd::Tooltip(t) => tray_tooltip(&t),
            ShellCmd::RegisterTriggers => register_triggers(),
            ShellCmd::PanelShown => install_mouse_hook(),
            ShellCmd::PanelHidden => remove_mouse_hook(),
            ShellCmd::StartCapture => install_kb_hook(),
            ShellCmd::StopCapture => remove_kb_hook(),
        }
    }
    update_bios_listener();
}

fn register_triggers() {
    let failed = register_triggers_inner(true);
    if failed.is_empty() {
        with(|s| s.hotkey_retry_remaining = 0);
    }
}

fn register_triggers_inner(notify_failures: bool) -> Vec<String> {
    let hwnd = with(|s| s.hwnd);
    let old: Vec<i32> = with(|s| s.hotkeys.drain().map(|(k, _)| k).collect());
    unsafe {
        for id in old {
            let _ = UnregisterHotKey(Some(hwnd), id);
        }
    }
    let triggers = lock(&app().settings).triggers.clone();
    let mut failed = Vec::new();
    let mut assigned = HashSet::new();
    let mut id = HOTKEY_ID_BASE;
    for (action, spec) in triggers {
        if spec.trim().is_empty() || trigger::is_bios(&spec) {
            continue;
        }
        let normalized = spec.trim().to_ascii_lowercase();
        if !assigned.insert(normalized) {
            continue;
        }
        id += 1;
        let ok = match trigger::parse_keyboard(&spec) {
            Some((mods, vk)) => unsafe {
                RegisterHotKey(Some(hwnd), id, HOT_KEY_MODIFIERS(mods | 0x4000), vk).is_ok()
            },
            None => false,
        };
        if ok {
            with(|s| s.hotkeys.insert(id, action.clone()));
        } else {
            failed.push(format!("{} ({spec})", app::action_label(&action)));
        }
    }
    if notify_failures && !failed.is_empty() {
        tray_balloon(&format!("Could not register: {}.", failed.join(", ")));
    }
    update_bios_listener();
    failed
}

static BIOS_STOP: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);
static BIOS_FAILURES: AtomicU32 = AtomicU32::new(0);

fn restart_bios_listener() {
    if let Some(stop) = lock(&BIOS_STOP).take() {
        stop.store(true, Ordering::SeqCst);
    }
    let _ = std::thread::Builder::new()
        .name("hpqBEvnt-resume".into())
        .spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(1500));
            update_bios_listener();
        });
}

fn update_bios_listener() {
    let a = app();
    let need = a.capturing.load(Ordering::SeqCst)
        || lock(&a.settings)
            .triggers
            .values()
            .any(|s| trigger::is_bios(s));
    let mut slot = lock(&BIOS_STOP);
    match (need, slot.is_some()) {
        (true, false) => {
            let stop = Arc::new(AtomicBool::new(false));
            *slot = Some(stop.clone());
            let _ = std::thread::Builder::new()
                .name("hpqBEvnt".into())
                .spawn(move || {
                    wmi::com_init_mta();
                    let r = wmi::Wmi::connect(r"root\wmi").and_then(|w| {
                        w.watch_events("SELECT * FROM hpqBEvnt", &stop, |o| {
                            BIOS_FAILURES.store(0, Ordering::SeqCst);
                            let id = o.get("EventID").as_i64().unwrap_or(0) as u32;
                            let data = o.get("EventData").as_i64().unwrap_or(0) as u32;
                            app::on_bios_event(id, data);
                        })
                    });
                    if let Err(e) = r {
                        log::write("hpqBEvnt", &format!("{e:#}"));
                        if !stop.load(Ordering::SeqCst) {
                            let failures = BIOS_FAILURES.fetch_add(1, Ordering::SeqCst) + 1;
                            if failures == 4 {
                                app::balloon("Could not listen to HP key events (hpqBEvnt).");
                            }
                        }
                    }
                    let mut slot = lock(&BIOS_STOP);
                    if slot
                        .as_ref()
                        .map(|s| Arc::ptr_eq(s, &stop))
                        .unwrap_or(false)
                    {
                        *slot = None;
                    }
                });
        }
        (false, true) => {
            if let Some(s) = slot.take() {
                s.store(true, Ordering::SeqCst);
            }
        }
        _ => {}
    }
}

fn install_mouse_hook() {
    with(|s| unsafe {
        if s.mouse_hook.is_none() {
            match SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), Some(s.hinst), 0) {
                Ok(h) => s.mouse_hook = Some(h),
                Err(e) => log::write("mouse hook", &e.to_string()),
            }
        }
    });
}

fn remove_mouse_hook() {
    with(|s| unsafe {
        if let Some(h) = s.mouse_hook.take() {
            let _ = UnhookWindowsHookEx(h);
        }
    });
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if code >= 0 {
            let msg = wparam.0 as u32;
            if msg == WM_LBUTTONDOWN || msg == WM_RBUTTONDOWN || msg == WM_MBUTTONDOWN {
                let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
                if app::is_visible()
                    && !app().capturing.load(Ordering::SeqCst)
                    && !app::shown_recently(300)
                {
                    let mut r = RECT::default();
                    let hwnd = app::panel_hwnd();
                    if GetWindowRect(hwnd, &mut r).is_ok() {
                        let p = info.pt;
                        let inside =
                            p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom;
                        if !inside {
                            let sh = with(|s| s.hwnd);
                            let _ = PostMessageW(Some(sh), WM_HIDE_PANEL, WPARAM(0), LPARAM(0));
                        }
                    }
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

fn install_kb_hook() {
    with(|s| unsafe {
        s.mods_down.clear();
        if s.kb_hook.is_none() {
            match SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_proc), Some(s.hinst), 0) {
                Ok(h) => s.kb_hook = Some(h),
                Err(e) => log::write("keyboard hook", &e.to_string()),
            }
        }
    });
    update_bios_listener();
}

fn remove_kb_hook() {
    with(|s| unsafe {
        if let Some(h) = s.kb_hook.take() {
            let _ = UnhookWindowsHookEx(h);
        }
        s.mods_down.clear();
    });
    update_bios_listener();
}

fn current_mods() -> u32 {
    with(|s| {
        s.mods_down
            .iter()
            .fold(0, |m, &vk| m | trigger::modifier_flag(vk))
    })
}

unsafe extern "system" fn kb_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        const LLKHF_INJECTED: u32 = 0x10;
        if code >= 0 && app().capturing.load(Ordering::SeqCst) {
            let k = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            if k.flags.0 & LLKHF_INJECTED == 0 {
                let msg = wparam.0 as u32;
                let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
                let up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
                let vk = k.vkCode;
                if trigger::is_modifier(vk) {
                    with(|s| {
                        if down && !s.mods_down.contains(&vk) {
                            s.mods_down.push(vk);
                        } else if up {
                            s.mods_down.retain(|&x| x != vk);
                        }
                    });
                    let m = current_mods();
                    app::set_capture_preview(if m == 0 {
                        None
                    } else {
                        Some(trigger::format(m, 0))
                    });
                    return LRESULT(1);
                }
                if down {
                    let mods = current_mods();
                    if vk == 0x1B && mods == 0 {
                        let sh = with(|s| s.hwnd);
                        let _ = PostMessageW(Some(sh), WM_CAPTURE_CANCEL, WPARAM(0), LPARAM(0));
                    } else {
                        app::set_captured(trigger::format(mods, vk));
                    }
                    return LRESULT(1);
                }
                if up {
                    return LRESULT(1);
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

const ID_MODE: usize = 1000;
const ID_OPEN: usize = 1100;
const ID_HOTKEY: usize = 1200;
const ID_HOTKEY_RESET: usize = 1299;
const ID_AUTOSTART: usize = 1300;
const ID_RESTORE: usize = 1301;
const ID_FOLLOW: usize = 1302;
const ID_DIAG: usize = 1400;
const ID_SETTINGS: usize = 1401;
const ID_RESET_ALL: usize = 1500;
const ID_EXIT: usize = 1501;

unsafe fn append(menu: HMENU, flags: MENU_ITEM_FLAGS, id: usize, text: &str) {
    unsafe {
        let t = wide(text);
        let _ = AppendMenuW(menu, flags, id, PCWSTR(t.as_ptr()));
    }
}

unsafe fn checked(on: bool) -> MENU_ITEM_FLAGS {
    if on {
        MF_STRING | MF_CHECKED
    } else {
        MF_STRING
    }
}

fn show_menu() {
    let hwnd = with(|s| s.hwnd);
    let mut anchor = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut anchor);
    }
    loop {
        let cmd = unsafe { track_menu(hwnd, anchor) };
        if !handle_menu(cmd) {
            break;
        }
    }
}

unsafe fn track_menu(hwnd: HWND, anchor: POINT) -> usize {
    unsafe {
        let a = app();
        let (current, supported) = {
            let st = lock(&a.st);
            (st.current, st.supported.clone())
        };
        let s = lock(&a.settings).clone();
        let actions = app::all_actions();

        let Ok(menu) = CreatePopupMenu() else {
            return 0;
        };
        for (i, m) in a.modes.iter().enumerate() {
            let mut f = checked(m.matches(current));
            if !supported.is_empty() && !supported.contains(&m.number) {
                f |= MF_GRAYED;
            }
            append(menu, f, ID_MODE + i, &m.name);
        }
        append(menu, MF_SEPARATOR, 0, "");
        append(menu, MF_STRING, ID_OPEN, "Open panel");

        if let Ok(sub) = CreatePopupMenu() {
            for (i, action) in actions.iter().enumerate() {
                let text = format!(
                    "{}:\t{}",
                    app::action_label(action),
                    trigger::describe(&s.trigger_for(action))
                );
                append(sub, MF_STRING, ID_HOTKEY + i, &text);
            }
            append(sub, MF_SEPARATOR, 0, "");
            append(sub, MF_STRING, ID_HOTKEY_RESET, "Reset to defaults");
            append(menu, MF_POPUP, sub.0 as usize, "Hotkeys and buttons");
        }

        append(menu, MF_SEPARATOR, 0, "");
        append(
            menu,
            checked(a.autostart_on.load(Ordering::SeqCst)),
            ID_AUTOSTART,
            "Start with Windows",
        );
        append(
            menu,
            checked(s.restore_last_mode_on_start),
            ID_RESTORE,
            "Restore last mode at startup",
        );
        append(
            menu,
            checked(s.follow_windows_power_mode),
            ID_FOLLOW,
            "Follow Windows power mode",
        );
        append(menu, MF_SEPARATOR, 0, "");
        append(menu, MF_STRING, ID_DIAG, "Save diagnostics...");
        append(menu, MF_STRING, ID_SETTINGS, "Open settings file");
        append(menu, MF_SEPARATOR, 0, "");
        append(
            menu,
            MF_STRING,
            ID_RESET_ALL,
            "Reset and remove all data...",
        );
        append(menu, MF_STRING, ID_EXIT, "Exit");

        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_RIGHTALIGN | TPM_NONOTIFY,
            anchor.x,
            anchor.y,
            None,
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        cmd.0.max(0) as usize
    }
}

fn handle_menu(cmd: usize) -> bool {
    let a = app();
    let n_modes = a.modes.len();
    let actions = app::all_actions();
    match cmd {
        0 => false,
        c if (ID_MODE..ID_MODE + n_modes).contains(&c) => {
            app::send_mode(ModeJob::Apply {
                mode: c - ID_MODE,
                remember: true,
                notify: false,
                done: None,
            });
            false
        }
        ID_OPEN => {
            if !app::is_visible() {
                app::show_panel();
            }
            false
        }
        c if (ID_HOTKEY..ID_HOTKEY + actions.len()).contains(&c) => {
            app::start_capture(&actions[c - ID_HOTKEY]);
            false
        }
        ID_HOTKEY_RESET => {
            app::reset_triggers();
            false
        }
        ID_AUTOSTART => {
            let want = !a.autostart_on.load(Ordering::SeqCst);
            a.autostart_on.store(want, Ordering::SeqCst);
            app::send_data(DataJob::Autostart(Some(want)));
            false
        }
        ID_RESTORE => {
            let mut s = lock(&a.settings);
            s.restore_last_mode_on_start = !s.restore_last_mode_on_start;
            s.save();
            false
        }
        ID_FOLLOW => {
            let on = {
                let mut s = lock(&a.settings);
                s.follow_windows_power_mode = !s.follow_windows_power_mode;
                s.save();
                s.follow_windows_power_mode
            };
            if on {
                app::arm_follow();
            }
            false
        }
        ID_DIAG => {
            app::send_data(DataJob::Diagnostics);
            false
        }
        ID_SETTINGS => {
            app::open_settings();
            false
        }
        ID_RESET_ALL => {
            reset_all();
            false
        }
        ID_EXIT => {
            exit_app();
            false
        }
        _ => false,
    }
}

fn message_box(text: &str, flags: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    let hwnd = with(|s| s.hwnd);
    let t = wide(text);
    unsafe {
        MessageBoxW(
            Some(hwnd),
            PCWSTR(t.as_ptr()),
            w!("HP Panel - reset"),
            flags | MB_TOPMOST | MB_SETFOREGROUND,
        )
    }
}

fn reset_all() {
    let answer = message_box(
        "This removes the autostart task, the settings file and all temporary files created by HP Panel, then closes the app.\n\nBIOS settings and Windows power settings are not touched.",
        MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2,
    );
    if answer != IDOK {
        return;
    }
    let problems = app::reset_all_data();
    if !problems.is_empty() {
        message_box(
            &format!("Some items could not be removed:\n{}", problems.join("\n")),
            MB_OK | MB_ICONWARNING,
        );
    }
    exit_app();
}

pub fn exit_app() {
    remove_mouse_hook();
    remove_kb_hook();
    tray_remove();
    std::process::exit(0);
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let r = std::panic::catch_unwind(|| handle(hwnd, msg, wparam, lparam));
        match r {
            Ok(Some(v)) => v,
            Ok(None) => DefWindowProcW(hwnd, msg, wparam, lparam),
            Err(_) => {
                log::write("shell wndproc", &format!("panic in message 0x{msg:X}"));
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
    }
}

unsafe fn handle(_hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    unsafe {
        let taskbar_created =
            STATE.with(|s| s.try_borrow().map(|s| s.taskbar_created).unwrap_or(0));
        match msg {
            WM_SHELL_CMD => {
                drain_commands();
                Some(LRESULT(0))
            }
            WM_HIDE_PANEL => {
                if !app().capturing.load(Ordering::SeqCst) {
                    app::hide_panel();
                }
                Some(LRESULT(0))
            }
            WM_CAPTURE_CANCEL => {
                app::finish_capture(CaptureResult::Cancel);
                Some(LRESULT(0))
            }
            WM_TRAY => {
                match (lparam.0 as u32) & 0xFFFF {
                    WM_LBUTTONUP => app::toggle_panel(),
                    WM_RBUTTONUP => show_menu(),
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_HOTKEY => {
                let id = wparam.0 as i32;
                if let Some(action) = with(|s| s.hotkeys.get(&id).cloned()) {
                    app::run_action(&action);
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_TRAY => {
                on_tray_timer();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_BIOS_RETRY => {
                update_bios_listener();
                Some(LRESULT(0))
            }
            WM_POWERBROADCAST => {
                if wparam.0 == 0x0A || wparam.0 == 0x12 {
                    app::on_power_status_changed();
                    restart_bios_listener();
                }
                Some(LRESULT(1))
            }
            WM_SETTINGCHANGE => {
                let area = if lparam.0 != 0 {
                    PCWSTR(lparam.0 as *const u16)
                        .to_string()
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                if area == "ImmersiveColorSet" {
                    let dark = theme::detect_dark();
                    let changed = {
                        let mut st = lock(&app().st);
                        let c = st.dark != dark;
                        st.dark = dark;
                        c
                    };
                    if changed {
                        theme::style_window(app::panel_hwnd(), &theme::palette(dark));
                        flush_menu_themes();
                        app::repaint();
                    }
                }
                None
            }
            m if taskbar_created != 0 && m == taskbar_created => {
                if with(|s| s.tray_phase) > 0 {
                    tray_add();
                }
                Some(LRESULT(0))
            }
            _ => None,
        }
    }
}
