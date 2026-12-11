
use eframe::egui::Color32;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::Input::KeyboardAndMouse::{keybd_event, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    SetForegroundWindow, SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    SW_SHOWNORMAL,
};

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub bg: Color32,
    pub card: Color32,
    pub card_hover: Color32,
    pub border: Color32,
    pub text: Color32,
    pub sub_text: Color32,
    pub muted: Color32,
    pub menu: Color32,
}

pub const DARK: Palette = Palette {
    dark: true,
    bg: Color32::from_rgb(32, 32, 32),
    card: Color32::from_rgb(43, 43, 43),
    card_hover: Color32::from_rgb(55, 55, 55),
    border: Color32::from_rgb(62, 62, 62),
    text: Color32::WHITE,
    sub_text: Color32::from_rgb(190, 190, 190),
    muted: Color32::from_rgb(125, 125, 125),
    menu: Color32::from_rgb(44, 44, 44),
};

pub const LIGHT: Palette = Palette {
    dark: false,
    bg: Color32::from_rgb(243, 243, 243),
    card: Color32::from_rgb(255, 255, 255),
    card_hover: Color32::from_rgb(249, 249, 249),
    border: Color32::from_rgb(222, 222, 222),
    text: Color32::from_rgb(27, 27, 27),
    sub_text: Color32::from_rgb(96, 96, 96),
    muted: Color32::from_rgb(160, 160, 160),
    menu: Color32::from_rgb(252, 252, 252),
};

impl Palette {
    pub fn accent(&self) -> Color32 {
        if self.dark {
            Color32::from_rgb(96, 205, 255)
        } else {
            Color32::from_rgb(0, 103, 192)
        }
    }

    pub fn on_accent(&self) -> Color32 {
        if self.dark {
            Color32::BLACK
        } else {
            Color32::WHITE
        }
    }
}

pub fn palette(dark: bool) -> Palette {
    if dark {
        DARK
    } else {
        LIGHT
    }
}

pub fn blend(base: Color32, overlay: Color32, amount: f32) -> Color32 {
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * amount).round() as u8;
    Color32::from_rgb(mix(base.r(), overlay.r()), mix(base.g(), overlay.g()), mix(base.b(), overlay.b()))
}

pub fn fade(c: Color32, alpha: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (c.a() as f32 * alpha) as u8)
}

fn read_dword(name: &str) -> Option<u32> {
    let mut v: u32 = 0;
    let mut size: u32 = 4;
    let n = HSTRING::from(name);
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            PCWSTR(n.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    if r.is_ok() {
        Some(v)
    } else {
        None
    }
}

pub fn detect_dark() -> bool {
    match read_dword("SystemUsesLightTheme").or_else(|| read_dword("AppsUseLightTheme")) {
        Some(v) => v == 0,
        None => true,
    }
}

pub fn style_window(hwnd: HWND, p: &Palette) {
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        let round: i32 = 2;
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(33), &round as *const i32 as *const _, 4);
        let dark: i32 = p.dark as i32;
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(20), &dark as *const i32 as *const _, 4);
        let b = p.border;
        let border: u32 = b.r() as u32 | ((b.g() as u32) << 8) | ((b.b() as u32) << 16);
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(34), &border as *const u32 as *const _, 4);
    }
}

pub fn force_foreground(hwnd: HWND) {
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        if SetForegroundWindow(hwnd).as_bool() {
            return;
        }
        keybd_event(0x12, 0, KEYBD_EVENT_FLAGS(0), 0);
        keybd_event(0x12, 0, KEYEVENTF_KEYUP, 0);
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn keep_on_top(hwnd: HWND) {
    unsafe {
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
}

pub fn open_path(path: &std::path::Path) {
    let p = HSTRING::from(path.as_os_str());
    unsafe {
        ShellExecuteW(None, w!("open"), PCWSTR(p.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}
