
use std::ffi::c_void;
use std::sync::OnceLock;

use windows::core::{s, w, GUID};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

pub const BEST_PERFORMANCE: GUID = GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238);
pub const BALANCED: GUID = GUID::zeroed();
pub const BEST_POWER_EFFICIENCY: GUID = GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a);

type GetFn = unsafe extern "system" fn(*mut GUID) -> u32;
type SetFn = unsafe extern "system" fn(*const GUID) -> u32;
pub type ModeCallback = unsafe extern "system" fn(i32, *const c_void);
type RegisterFn = unsafe extern "system" fn(u32, ModeCallback, *const c_void, *mut *mut c_void) -> i32;

struct Api {
    get_ac: Option<GetFn>,
    get_dc: Option<GetFn>,
    set_ac: Option<SetFn>,
    set_dc: Option<SetFn>,
    get_effective: Option<GetFn>,
    register: Option<RegisterFn>,
}

fn api() -> &'static Api {
    static API: OnceLock<Api> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let Ok(m) = LoadLibraryW(w!("powrprof.dll")) else {
            return Api { get_ac: None, get_dc: None, set_ac: None, set_dc: None, get_effective: None, register: None };
        };
        macro_rules! f {
            ($name:expr) => {
                GetProcAddress(m, $name).map(|p| std::mem::transmute(p))
            };
        }
        Api {
            get_ac: f!(s!("PowerGetUserConfiguredACPowerMode")),
            get_dc: f!(s!("PowerGetUserConfiguredDCPowerMode")),
            set_ac: f!(s!("PowerSetUserConfiguredACPowerMode")),
            set_dc: f!(s!("PowerSetUserConfiguredDCPowerMode")),
            get_effective: f!(s!("PowerGetEffectiveOverlayScheme")),
            register: f!(s!("PowerRegisterForEffectivePowerModeNotifications")),
        }
    })
}

pub fn on_battery() -> bool {
    let mut s = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut s).is_ok() && s.ACLineStatus == 0 }
}

pub fn name(g: GUID) -> String {
    if g == BEST_PERFORMANCE {
        "Best Performance".into()
    } else if g == BEST_POWER_EFFICIENCY {
        "Best Power Efficiency".into()
    } else if g == BALANCED {
        "Balanced".into()
    } else {
        format!("{g:?}")
    }
}

fn call_get(f: Option<GetFn>) -> GUID {
    let Some(f) = f else { return GUID::zeroed() };
    let mut g = GUID::zeroed();
    if unsafe { f(&mut g) } == 0 {
        g
    } else {
        GUID::zeroed()
    }
}

pub fn configured() -> GUID {
    let a = api();
    call_get(if on_battery() { a.get_dc } else { a.get_ac })
}

pub fn effective() -> GUID {
    call_get(api().get_effective)
}

pub fn set(target: GUID) -> bool {
    let a = api();
    let f = if on_battery() { a.set_dc } else { a.set_ac };
    match f {
        Some(f) => unsafe { f(&target) == 0 },
        None => false,
    }
}

pub fn for_bios_mode(mode: i32) -> GUID {
    match mode {
        0 => BEST_PERFORMANCE,
        4 => BEST_POWER_EFFICIENCY,
        _ => BALANCED,
    }
}

pub fn watch(cb: ModeCallback) -> bool {
    let Some(reg) = api().register else { return false };
    for version in [2u32, 1u32] {
        let mut handle: *mut c_void = std::ptr::null_mut();
        if unsafe { reg(version, cb, std::ptr::null(), &mut handle) } == 0 {
            return true;
        }
    }
    false
}
