#![windows_subsystem = "windows"]

mod app;
mod autostart;
mod bios_settings;
mod diagnostics;
mod hpbios;
mod log;
mod power;
mod settings;
mod shell;
mod sysinfo;
mod theme;
mod trigger;
mod ui;
mod wmi;

use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

fn fail(msg: &str) -> i32 {
    let m = HSTRING::from(msg);
    unsafe {
        MessageBoxW(None, PCWSTR(m.as_ptr()), w!("HP Panel"), MB_OK | MB_ICONERROR);
    }
    1
}

fn main() {
    std::process::exit(real_main());
}

fn real_main() -> i32 {
    log::install_panic_hook();
    let args: Vec<String> = std::env::args().skip(1).collect();

    if let Some(i) = args.iter().position(|a| a == "--autostart") {
        let on = args.get(i + 1).map(|v| v.eq_ignore_ascii_case("on")).unwrap_or(false);
        let (ok, msg) = autostart::set(on);
        return if ok { 0 } else { fail(&msg) };
    }

    unsafe {
        match CreateMutexW(None, true, w!("Global\\HpPanel.SingleInstance")) {
            Ok(h) => {
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    return 0;
                }
                let _ = h;
            }
            Err(_) => return 0,
        }
    }

    settings::clean_temp();

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    wmi::com_init_security();

    let tray_only = args.iter().any(|a| a == "--tray");
    app::init(tray_only);

    let viewport = egui::ViewportBuilder::default()
        .with_title("HP Panel")
        .with_app_id("HpPanel")
        .with_inner_size([400.0, 640.0])
        .with_position([-32000.0, -32000.0])
        .with_decorations(false)
        .with_resizable(false)
        .with_window_level(egui::WindowLevel::AlwaysOnTop)
        .with_taskbar(false)
        .with_visible(false)
        .with_drag_and_drop(false);
    let options = eframe::NativeOptions {
        viewport,
        centered: false,
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };

    let result = eframe::run_native(
        "HP Panel",
        options,
        Box::new(move |cc| {
            let a = app::app();
            let _ = a.ctx.set(cc.egui_ctx.clone());
            if let Ok(h) = cc.window_handle() {
                if let RawWindowHandle::Win32(wh) = h.as_raw() {
                    let hwnd = wh.hwnd.get();
                    a.panel_hwnd.store(hwnd, std::sync::atomic::Ordering::SeqCst);
                    let dark = app::lock(&a.st).dark;
                    theme::style_window(HWND(hwnd as *mut _), &theme::palette(dark));
                }
            }
            let ui = ui::PanelUi::new(&cc.egui_ctx);
            app::start(!tray_only);
            Ok(Box::new(ui))
        }),
    );
    if let Err(e) = result {
        log::write("eframe", &e.to_string());
        return fail(&format!("Could not start the UI: {e}"));
    }
    0
}
