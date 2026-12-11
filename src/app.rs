
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{unbounded, Receiver, Sender};
use eframe::egui;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    IsWindowVisible, SetWindowPos, ShowWindow, SystemParametersInfoW, HWND_TOPMOST, SPI_GETWORKAREA, SWP_SHOWWINDOW, SW_HIDE, SW_SHOW,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

use crate::bios_settings::{self, BiosMap};
use crate::settings::{self, ModeDef, Settings, ACTION_CYCLE, ACTION_MODE_PREFIX, ACTION_PANEL};
use crate::shell::{self, ShellCmd};
use crate::sysinfo::{self, BatteryInfo, InfoLine};
use crate::{autostart, diagnostics, hpbios, log, power, theme, trigger, wmi};

pub const PERF_PAGE: usize = 0;
pub const BATTERY_PAGE: usize = 1;
pub const OPTIONS_PAGE: usize = 2;
pub const DEVICE_PAGE: usize = 3;

pub struct Capture {
    pub action: String,
    pub label: String,
    pub current: String,
    pub preview: Option<String>,
    pub captured: Option<String>,
}

pub enum CaptureResult {
    Save(String),
    Remove,
    Cancel,
}

pub struct UiState {
    pub current: Option<i32>,
    pub supported: Vec<i32>,
    pub status: String,
    pub last_error: String,
    pub busy: bool,
    pub tab: usize,
    pub title: String,
    pub battery: Option<BatteryInfo>,
    pub bios: Option<BiosMap>,
    pub bios_pending: HashSet<String>,
    pub device: Option<Vec<InfoLine>>,
    pub page_error: [Option<String>; 4],
    pub loading: i32,
    pub loading_since: Instant,
    pub loading_until: Option<Instant>,
    pub capture: Option<Capture>,
    pub dark: bool,
}

pub enum ModeJob {
    Refresh,
    Apply { mode: usize, remember: bool, notify: bool, done: Option<Sender<bool>> },
    Cycle,
    Follow,
    SyncPowerPlan,
}

pub enum DataJob {
    LoadTab { tab: usize, quiet: bool },
    ChangeBios { name: String, value: String },
    Diagnostics,
    Autostart(Option<bool>),
}

pub struct App {
    pub settings: Mutex<Settings>,
    pub modes: Vec<ModeDef>,
    pub st: Mutex<UiState>,
    pub ctx: OnceLock<egui::Context>,
    pub panel_hwnd: AtomicIsize,
    pub shell_hwnd: AtomicIsize,
    pub shell_tx: Sender<ShellCmd>,
    pub shell_rx: Receiver<ShellCmd>,
    mode_tx: Sender<ModeJob>,
    mode_rx: Receiver<ModeJob>,
    data_tx: Sender<DataJob>,
    data_rx: Receiver<DataJob>,
    pub visible: AtomicBool,
    hidden_at: Mutex<Option<Instant>>,
    shown_at: Mutex<Option<Instant>>,
    show_epoch: std::sync::atomic::AtomicU64,
    last_toggle: Mutex<Option<Instant>>,
    pub capturing: AtomicBool,
    follow_at: Mutex<Option<Instant>>,
    refresh_queued: AtomicBool,
    tabs_queued: Mutex<HashSet<usize>>,
    pub autostart_on: AtomicBool,
    autostart_launch: bool,
    device_loaded: AtomicBool,
    device_attempts: Mutex<u32>,
}

static APP: OnceLock<App> = OnceLock::new();

pub fn app() -> &'static App {
    APP.get().expect("app not initialized")
}

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn init(autostart_launch: bool) {
    let settings = Settings::load();
    let modes = settings.build_modes();
    let title = settings.device_name.clone().unwrap_or_else(|| "HP Panel".into());
    let (shell_tx, shell_rx) = unbounded();
    let (mode_tx, mode_rx) = unbounded();
    let (data_tx, data_rx) = unbounded();
    let app = App {
        settings: Mutex::new(settings),
        modes,
        st: Mutex::new(UiState {
            current: None,
            supported: vec![],
            status: "Reading state...".into(),
            last_error: String::new(),
            busy: false,
            tab: 0,
            title,
            battery: None,
            bios: None,
            bios_pending: HashSet::new(),
            device: None,
            page_error: Default::default(),
            loading: 0,
            loading_since: Instant::now(),
            loading_until: None,
            capture: None,
            dark: theme::detect_dark(),
        }),
        ctx: OnceLock::new(),
        panel_hwnd: AtomicIsize::new(0),
        shell_hwnd: AtomicIsize::new(0),
        shell_tx,
        shell_rx,
        mode_tx,
        mode_rx,
        data_tx,
        data_rx,
        visible: AtomicBool::new(false),
        hidden_at: Mutex::new(None),
        shown_at: Mutex::new(None),
        show_epoch: std::sync::atomic::AtomicU64::new(0),
        last_toggle: Mutex::new(None),
        capturing: AtomicBool::new(false),
        follow_at: Mutex::new(None),
        refresh_queued: AtomicBool::new(false),
        tabs_queued: Mutex::new(HashSet::new()),
        autostart_on: AtomicBool::new(false),
        autostart_launch,
        device_loaded: AtomicBool::new(false),
        device_attempts: Mutex::new(0),
    };
    let _ = APP.set(app);
}

pub fn start(show_on_start: bool) {
    spawn("mode worker", mode_worker);
    spawn("data worker", data_worker);
    spawn("shell", shell::run);
    spawn("scheduler", scheduler);
    if !power::watch(on_power_mode_changed) {
        log::write("power mode register", "PowerRegisterForEffectivePowerModeNotifications failed");
    }
    send_data(DataJob::Autostart(None));
    spawn("initial", move || initial(show_on_start));
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    let n = name.to_string();
    let _ = thread::Builder::new().name(n).spawn(f);
}

pub fn repaint() {
    if let Some(c) = app().ctx.get() {
        c.request_repaint();
    }
}

pub fn send_mode(job: ModeJob) {
    if let ModeJob::Refresh = job {
        if app().refresh_queued.swap(true, Ordering::SeqCst) {
            return;
        }
    }
    let _ = app().mode_tx.send(job);
}

pub fn send_data(job: DataJob) {
    if let DataJob::LoadTab { tab, .. } = job {
        if !lock(&app().tabs_queued).insert(tab) {
            return;
        }
    }
    let _ = app().data_tx.send(job);
}

pub fn balloon(msg: impl Into<String>) {
    shell::send(ShellCmd::Balloon(msg.into()));
}

pub fn action_label(action: &str) -> String {
    match action {
        ACTION_PANEL => "Open / close panel".into(),
        ACTION_CYCLE => "Next mode".into(),
        a => format!("Switch to {}", a.strip_prefix(ACTION_MODE_PREFIX).unwrap_or(a)),
    }
}

pub fn all_actions() -> Vec<String> {
    let mut v = vec![ACTION_PANEL.to_string(), ACTION_CYCLE.to_string()];
    v.extend(app().modes.iter().map(|m| format!("{ACTION_MODE_PREFIX}{}", m.name)));
    v
}

pub fn run_action(action: &str) {
    if app().capturing.load(Ordering::SeqCst) {
        return;
    }
    if action.eq_ignore_ascii_case(ACTION_PANEL) {
        toggle_panel();
    } else if action.eq_ignore_ascii_case(ACTION_CYCLE) {
        send_mode(ModeJob::Cycle);
    } else if let Some(name) = action.strip_prefix(ACTION_MODE_PREFIX) {
        if let Some(i) = app().modes.iter().position(|m| m.name == name) {
            send_mode(ModeJob::Apply { mode: i, remember: true, notify: true, done: None });
        }
    }
}

pub fn on_bios_event(id: u32, data: u32) {
    let a = app();
    if a.capturing.load(Ordering::SeqCst) {
        set_captured(trigger::format_bios(id, data));
        return;
    }
    let triggers = lock(&a.settings).triggers.clone();
    for (action, spec) in triggers {
        if trigger::parse_bios(&spec) == Some((id, data)) {
            run_action(&action);
            break;
        }
    }
}


pub fn panel_hwnd() -> HWND {
    HWND(app().panel_hwnd.load(Ordering::SeqCst) as *mut _)
}

pub fn is_visible() -> bool {
    app().visible.load(Ordering::SeqCst)
}

pub fn show_panel() {
    let a = app();
    let hwnd = panel_hwnd();
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        let mut wa = RECT::default();
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut wa as *mut RECT as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        if wa.right <= wa.left {
            wa = RECT { left: 0, top: 0, right: 1280, bottom: 720 };
        }
        let dpi = GetDpiForWindow(hwnd).max(96) as i32;
        let s = |v: i32| v * dpi / 96;
        let w = s(400);
        let h = s(640).min(wa.bottom - wa.top - s(24));
        let x = wa.right - w - s(12);
        let y = wa.bottom - h - s(12);
        a.show_epoch.fetch_add(1, Ordering::SeqCst);
        *lock(&a.shown_at) = Some(Instant::now());
        a.visible.store(true, Ordering::SeqCst);
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_SHOWWINDOW);
        let _ = ShowWindow(hwnd, SW_SHOW);
    }
    theme::keep_on_top(hwnd);
    theme::force_foreground(hwnd);
    {
        let mut st = lock(&a.st);
        if st.capture.is_none() {
            st.tab = 0;
        }
    }
    shell::send(ShellCmd::PanelShown);
    send_mode(ModeJob::Refresh);
    send_data(DataJob::LoadTab { tab: PERF_PAGE, quiet: false });
    repaint();
}

pub fn hide_panel() {
    let a = app();
    if !a.visible.swap(false, Ordering::SeqCst) {
        return;
    }
    let hwnd = panel_hwnd();
    if !hwnd.0.is_null() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
    *lock(&a.hidden_at) = Some(Instant::now());
    shell::send(ShellCmd::PanelHidden);
}

pub fn show_epoch() -> u64 {
    app().show_epoch.load(Ordering::SeqCst)
}

pub fn shown_recently(ms: u64) -> bool {
    lock(&app().shown_at).map(|t| t.elapsed() < Duration::from_millis(ms)).unwrap_or(false)
}

pub fn ensure_hidden() {
    let hwnd = panel_hwnd();
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        if IsWindowVisible(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

pub fn toggle_panel() {
    let a = app();
    {
        let mut last = lock(&a.last_toggle);
        if last.map(|t| t.elapsed() < Duration::from_millis(120)).unwrap_or(false) {
            return;
        }
        *last = Some(Instant::now());
    }
    if is_visible() {
        hide_panel();
        return;
    }
    let just_hidden = lock(&a.hidden_at).map(|t| t.elapsed() < Duration::from_millis(300)).unwrap_or(false);
    if just_hidden {
        return;
    }
    show_panel();
}

pub fn select_tab(tab: usize) {
    lock(&app().st).tab = tab;
    send_data(DataJob::LoadTab { tab, quiet: false });
    repaint();
}


pub fn start_capture(action: &str) {
    let a = app();
    let current = lock(&a.settings).trigger_for(action);
    lock(&a.st).capture = Some(Capture {
        action: action.to_string(),
        label: action_label(action),
        current: trigger::describe(&current),
        preview: None,
        captured: None,
    });
    a.capturing.store(true, Ordering::SeqCst);
    shell::send(ShellCmd::StartCapture);
    if !is_visible() {
        show_panel();
    } else {
        theme::force_foreground(panel_hwnd());
    }
    repaint();
}

pub fn set_capture_preview(preview: Option<String>) {
    if let Some(c) = lock(&app().st).capture.as_mut() {
        if c.captured.is_none() {
            c.preview = preview;
        }
    }
    repaint();
}

pub fn set_captured(spec: String) {
    if let Some(c) = lock(&app().st).capture.as_mut() {
        c.captured = Some(spec);
        c.preview = None;
    }
    repaint();
}

pub fn finish_capture(result: CaptureResult) {
    let a = app();
    let Some(cap) = lock(&a.st).capture.take() else { return };
    a.capturing.store(false, Ordering::SeqCst);
    shell::send(ShellCmd::StopCapture);
    {
        let mut s = lock(&a.settings);
        match result {
            CaptureResult::Cancel => {}
            CaptureResult::Remove => {
                s.set_trigger(&cap.action, "");
                s.save();
            }
            CaptureResult::Save(spec) => {
                let keys: Vec<String> = s.triggers.keys().cloned().collect();
                for k in keys {
                    if !k.eq_ignore_ascii_case(&cap.action) && s.triggers[&k].eq_ignore_ascii_case(&spec) {
                        s.triggers.insert(k, String::new());
                    }
                }
                s.set_trigger(&cap.action, &spec);
                s.save();
            }
        }
    }
    shell::send(ShellCmd::RegisterTriggers);
    repaint();
}

pub fn reset_triggers() {
    {
        let mut s = lock(&app().settings);
        s.triggers = settings::default_triggers();
        s.save();
    }
    shell::send(ShellCmd::RegisterTriggers);
}


fn loading(delta: i32) {
    let mut st = lock(&app().st);
    if delta > 0 && st.loading == 0 {
        st.loading_since = Instant::now();
    }
    st.loading = (st.loading + delta).max(0);
    if st.loading == 0 {
        st.loading_until = Some(st.loading_since + Duration::from_millis(700));
    }
    drop(st);
    repaint();
}


fn mode_worker() {
    wmi::com_init_mta();
    let rx = app().mode_rx.clone();
    for job in rx.iter() {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match job {
            ModeJob::Refresh => {
                app().refresh_queued.store(false, Ordering::SeqCst);
                refresh();
            }
            ModeJob::Apply { mode, remember, notify, done } => {
                let ok = apply(mode, remember, notify);
                if let Some(d) = done {
                    let _ = d.send(ok);
                }
            }
            ModeJob::Cycle => cycle(),
            ModeJob::Follow => follow_windows(),
            ModeJob::SyncPowerPlan => {
                if lock(&app().settings).sync_windows_power_mode {
                    if let Ok(Some(m)) = hpbios::current_mode() {
                        power::set(power::for_bios_mode(m));
                    }
                }
                refresh();
            }
        }));
        if r.is_err() {
            log::write("mode worker", "job panicked");
        }
    }
}

fn refresh() {
    let a = app();
    let result = hpbios::current_mode().and_then(|c| Ok((c, hpbios::supported_modes()?)));
    {
        let mut st = lock(&a.st);
        match result {
            Ok((cur, sup)) => {
                st.current = cur;
                st.supported = sup;
                st.last_error.clear();
            }
            Err(e) => st.last_error = format!("{e:#}"),
        }
    }
    update_status();
}

fn update_status() {
    let a = app();
    let mut st = lock(&a.st);
    let def = a.modes.iter().find(|m| m.matches(st.current));
    let source = if power::on_battery() { "Battery" } else { "AC" };
    if !st.busy {
        st.status = if !st.last_error.is_empty() {
            format!("Error: {}", st.last_error)
        } else {
            let name = def
                .map(|d| d.name.clone())
                .or_else(|| st.current.map(|c| format!("Mode {c}")))
                .unwrap_or_else(|| "Unknown".into());
            format!("{name}  |  {source}  |  Windows: {}", power::name(power::configured()))
        };
    }
    let tip = format!("HP Panel - {}", def.map(|d| d.name.as_str()).unwrap_or("unknown mode"));
    drop(st);
    shell::send(ShellCmd::Tooltip(tip));
    repaint();
}

fn apply(idx: usize, remember: bool, notify: bool) -> bool {
    let a = app();
    let Some(mode) = a.modes.get(idx).cloned() else { return false };
    {
        let mut st = lock(&a.st);
        if st.busy {
            return false;
        }
        st.busy = true;
        st.status = "Applying...".into();
    }
    repaint();
    let sync = lock(&a.settings).sync_windows_power_mode;
    let ok = match hpbios::set_mode(mode.number, sync) {
        Ok(()) => {
            lock(&a.st).last_error.clear();
            if remember {
                let mut s = lock(&a.settings);
                s.last_mode = Some(mode.name.clone());
                s.save();
            }
            if notify && !is_visible() {
                balloon(format!("Mode applied: {}", mode.name));
            }
            true
        }
        Err(e) => {
            let msg = format!("{e:#}");
            lock(&a.st).last_error = msg.clone();
            balloon(format!("{}: {msg}", mode.name));
            false
        }
    };
    lock(&a.st).busy = false;
    let err = lock(&a.st).last_error.clone();
    refresh();
    if !ok {
        lock(&a.st).last_error = err;
        update_status();
    }
    ok
}

fn cycle() {
    let a = app();
    refresh();
    let (cur, sup) = {
        let st = lock(&a.st);
        (st.current, st.supported.clone())
    };
    let available: Vec<usize> = (0..a.modes.len()).filter(|&i| sup.contains(&a.modes[i].number)).collect();
    if available.is_empty() {
        return;
    }
    let pos = available.iter().position(|&i| a.modes[i].matches(cur));
    let next = match pos {
        Some(p) => available[(p + 1) % available.len()],
        None => available[0],
    };
    apply(next, true, true);
}

pub fn arm_follow() {
    let a = app();
    if !lock(&a.settings).follow_windows_power_mode {
        return;
    }
    *lock(&a.follow_at) = Some(Instant::now() + Duration::from_millis(1500));
}

fn follow_windows() {
    let a = app();
    if !lock(&a.settings).follow_windows_power_mode {
        return;
    }
    if lock(&a.st).busy || a.capturing.load(Ordering::SeqCst) {
        arm_follow();
        return;
    }
    let overlay = power::effective();
    let Ok(Some(cur)) = hpbios::current_mode() else { return };
    let supported = hpbios::supported_modes().unwrap_or_default();
    if power::for_bios_mode(cur) == overlay {
        return;
    }
    let number = if overlay == power::BEST_PERFORMANCE {
        0
    } else if overlay == power::BEST_POWER_EFFICIENCY {
        4
    } else {
        1
    };
    let Some(idx) = a.modes.iter().position(|m| m.number == number) else { return };
    if a.modes[idx].matches(Some(cur)) {
        return;
    }
    if !supported.is_empty() && !supported.contains(&a.modes[idx].number) {
        return;
    }
    apply(idx, false, false);
}

unsafe extern "system" fn on_power_mode_changed(_mode: i32, _ctx: *const std::ffi::c_void) {
    if APP.get().is_some() {
        arm_follow();
    }
}

pub fn on_power_status_changed() {
    if lock(&app().settings).follow_windows_power_mode {
        arm_follow();
        return;
    }
    spawn("power status", || {
        thread::sleep(Duration::from_millis(1500));
        send_mode(ModeJob::SyncPowerPlan);
    });
}

fn scheduler() {
    let a = app();
    let mut next_poll = Instant::now();
    loop {
        thread::sleep(Duration::from_millis(200));
        let now = Instant::now();
        if is_visible() && now >= next_poll {
            if !lock(&a.st).busy {
                send_mode(ModeJob::Refresh);
            }
            if lock(&a.st).tab == BATTERY_PAGE {
                send_data(DataJob::LoadTab { tab: BATTERY_PAGE, quiet: true });
            }
            let s = lock(&a.settings);
            let secs = if power::on_battery() { s.poll_interval_on_battery_seconds } else { s.poll_interval_seconds };
            next_poll = now + Duration::from_secs(secs.clamp(1, 300) as u64);
        } else if !is_visible() {
            next_poll = now;
        }
        let due = {
            let mut f = lock(&a.follow_at);
            match *f {
                Some(t) if now >= t => {
                    *f = None;
                    true
                }
                _ => false,
            }
        };
        if due {
            send_mode(ModeJob::Follow);
        }
    }
}

fn initial(show_on_start: bool) {
    let a = app();
    send_mode(ModeJob::Refresh);
    send_data(DataJob::LoadTab { tab: DEVICE_PAGE, quiet: true });

    let last = lock(&a.settings).last_mode.clone();
    let restore = lock(&a.settings).restore_last_mode_on_start;
    let follow = lock(&a.settings).follow_windows_power_mode;
    match last {
        Some(last) if a.autostart_launch && restore => {
            if let Some(idx) = a.modes.iter().position(|m| m.name == last) {
                let windows_disagrees = follow && power::for_bios_mode(a.modes[idx].number) != power::effective();
                if windows_disagrees {
                    arm_follow();
                } else {
                    spawn("restore", move || restore_last_mode(idx));
                }
            }
        }
        _ => arm_follow(),
    }

    if show_on_start {
        show_panel();
    }
}

fn restore_last_mode(idx: usize) {
    let a = app();
    for attempt in 0..3 {
        thread::sleep(Duration::from_millis(if attempt == 0 { 6000 } else { 5000 }));
        let (tx, rx) = crossbeam_channel::bounded(1);
        send_mode(ModeJob::Apply { mode: idx, remember: false, notify: false, done: Some(tx) });
        if rx.recv().unwrap_or(false) {
            break;
        }
    }
    thread::sleep(Duration::from_secs(30));
    let name = a.modes[idx].name.clone();
    let still_wanted = lock(&a.settings).last_mode.as_deref() == Some(name.as_str());
    let (cur, busy) = {
        let st = lock(&a.st);
        (st.current, st.busy)
    };
    if still_wanted && !a.modes[idx].matches(cur) && !busy {
        send_mode(ModeJob::Apply { mode: idx, remember: false, notify: false, done: None });
    }
}


fn data_worker() {
    wmi::com_init_mta();
    let rx = app().data_rx.clone();
    for job in rx.iter() {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match job {
            DataJob::LoadTab { tab, quiet } => {
                load_tab(tab, quiet);
                lock(&app().tabs_queued).remove(&tab);
            }
            DataJob::ChangeBios { name, value } => change_bios(&name, &value),
            DataJob::Diagnostics => {
                let last = lock(&app().st).last_error.clone();
                match diagnostics::save(&last) {
                    Ok(p) => theme::open_path(&p),
                    Err(e) => balloon(format!("Diagnostics failed: {e:#}")),
                }
            }
            DataJob::Autostart(want) => {
                if let Some(want) = want {
                    let (ok, msg) = autostart::set(want);
                    let _ = ok;
                    balloon(msg);
                }
                app().autostart_on.store(autostart::is_enabled(), Ordering::SeqCst);
            }
        }));
        if r.is_err() {
            log::write("data worker", "job panicked");
        }
    }
}

fn load_tab(tab: usize, quiet: bool) {
    if !quiet {
        loading(1);
    }
    let attempts = if quiet { 1 } else { 4 };
    let mut last: Option<String> = None;
    for attempt in 0..attempts {
        if attempt > 0 {
            thread::sleep(Duration::from_millis(700 * attempt as u64));
        }
        match load_tab_once(tab) {
            Ok(()) => {
                last = None;
                break;
            }
            Err(e) => {
                let msg = format!("{e:#}");
                log::write(&format!("load tab {tab}, attempt {}", attempt + 1), &msg);
                last = Some(msg);
            }
        }
    }
    if let Some(msg) = last {
        if !quiet {
            let mut st = lock(&app().st);
            st.last_error = msg.clone();
            st.page_error[tab] = Some(msg.clone());
            drop(st);
            balloon(msg);
        }
    }
    if !quiet {
        loading(-1);
    }
    repaint();
}

fn load_tab_once(tab: usize) -> anyhow::Result<()> {
    match tab {
        PERF_PAGE | OPTIONS_PAGE => update_bios(Some(bios_settings::read_enumerations()?)),
        BATTERY_PAGE => {
            let b = sysinfo::read_battery();
            {
                let mut st = lock(&app().st);
                st.battery = Some(b);
                st.page_error[BATTERY_PAGE] = None;
            }
            update_bios(Some(bios_settings::read_enumerations()?));
        }
        DEVICE_PAGE => load_device()?,
        _ => {}
    }
    Ok(())
}

fn update_bios(values: Option<BiosMap>) {
    let mut st = lock(&app().st);
    st.bios = values;
    st.bios_pending.clear();
    st.page_error[PERF_PAGE] = None;
    st.page_error[OPTIONS_PAGE] = None;
    drop(st);
    repaint();
}

fn load_device() -> anyhow::Result<()> {
    let a = app();
    if a.device_loaded.load(Ordering::SeqCst) {
        return Ok(());
    }
    let strings = bios_settings::read_strings().unwrap_or_default();
    let bat = sysinfo::read_battery();
    if strings.is_empty() {
        let mut n = lock(&a.device_attempts);
        *n += 1;
        if *n < 3 {
            anyhow::bail!("The BIOS did not return device data.");
        }
    }
    let lines = sysinfo::read_device(&strings, &bat);
    if lines.len() < 3 {
        anyhow::bail!("Device information is incomplete.");
    }
    let title = lines
        .iter()
        .find(|l| l.group == "Device" && l.label == "Model")
        .map(|l| l.value.replace("HP ", "").replace(" Laptop", ""));
    {
        let mut st = lock(&a.st);
        st.device = Some(lines);
        st.battery.get_or_insert(bat);
        st.page_error[DEVICE_PAGE] = None;
        if let Some(t) = &title {
            st.title = t.clone();
        }
    }
    a.device_loaded.store(true, Ordering::SeqCst);
    if let Some(t) = title {
        let mut s = lock(&a.settings);
        if s.device_name.as_deref() != Some(t.as_str()) {
            s.device_name = Some(t);
            s.save();
        }
    }
    repaint();
    Ok(())
}

pub fn request_bios_change(name: &str, value: &str) {
    {
        let mut st = lock(&app().st);
        st.bios_pending.insert(name.to_lowercase());
        if let Some(v) = st.bios.as_mut().and_then(|m| m.get_mut(&name.to_lowercase())) {
            v.value = value.to_string();
        }
    }
    send_data(DataJob::ChangeBios { name: name.into(), value: value.into() });
    repaint();
}

fn change_bios(name: &str, value: &str) {
    loading(1);
    if let Err(e) = bios_settings::set(name, value) {
        balloon(format!("{e:#}"));
    }
    match bios_settings::read_enumerations() {
        Ok(m) => update_bios(Some(m)),
        Err(_) => update_bios(None),
    }
    loading(-1);
}


pub fn open_settings() {
    lock(&app().settings).save();
    theme::open_path(&settings::file_path());
}

pub fn reset_all_data() -> Vec<String> {
    let mut problems = Vec::new();
    if autostart::is_enabled() {
        let (ok, msg) = autostart::set(false);
        if !ok {
            problems.push(msg);
        }
    }
    settings::SAVING_DISABLED.store(true, Ordering::SeqCst);
    for dir in [settings::dir_path(), settings::temp_dir_path()] {
        if dir.exists() {
            if let Err(e) = std::fs::remove_dir_all(&dir) {
                problems.push(e.to_string());
            }
        }
    }
    problems
}
