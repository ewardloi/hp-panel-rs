
use std::collections::HashMap;

use anyhow::{anyhow, bail, Result};

use crate::wmi::{Var, Wmi};

const SCOPE: &str = r"root\HP\InstrumentedBIOS";

pub struct BiosOption {
    pub name: &'static str,
    pub title: &'static str,
    pub hint: &'static str,
    pub on_value: Option<&'static str>,
    pub off_value: Option<&'static str>,
}

impl BiosOption {
    pub fn is_toggle(&self) -> bool {
        self.on_value.is_some()
    }
}

const fn opt(name: &'static str, title: &'static str, hint: &'static str, on: Option<&'static str>, off: Option<&'static str>) -> BiosOption {
    BiosOption { name, title, hint, on_value: on, off_value: off }
}

pub static WRITABLE: [BiosOption; 9] = [
    opt("Fan Always On", "Fan always on", "Keep the fan spinning even when idle", Some("Enable"), Some("Disable")),
    opt(
        "Battery Health Manager",
        "Protect battery health",
        "Limits the maximum charge to slow battery wear",
        Some("Maximize my battery health On"),
        Some("Maximize my battery health Off"),
    ),
    opt("Adaptive Battery Extender", "Adaptive battery extender", "Saves charge cycles when the battery is mostly idle", Some("Enable"), Some("Disable")),
    opt("Power on when Lid is opened", "Power on when lid opens", "Start the laptop by opening the lid", Some("Enable"), Some("Disable")),
    opt("Keyboard Backlight Timeout", "Keyboard backlight timeout", "Turn the backlight off after inactivity", None, None),
    opt("USB Boot", "Boot from USB", "Allow starting from USB drives", Some("Enable"), Some("Disable")),
    opt("Network Boot", "Network boot", "Allow starting from the network (PXE)", Some("Enable"), Some("Disable")),
    opt("Network Boot Protocol", "Network boot protocol", "IP version used for network boot", None, None),
    opt("POST Hotkey Delay (sec)", "Startup hotkey delay", "Seconds to wait for F-keys at power on", None, None),
];

pub static INFO: [(&str, &str); 7] = [
    ("Adaptive Battery Extender Status", "Battery extender"),
    ("Battery Remaining Time", "Remaining time in BIOS"),
    ("MSFT Copilot Key", "Copilot key"),
    ("Keyboard Type", "Keyboard type"),
    ("Secure Boot", "Secure Boot"),
    ("TPM State", "TPM"),
    ("TPM Solution", "TPM type"),
];

pub fn option(name: &str) -> Option<&'static BiosOption> {
    WRITABLE.iter().find(|o| o.name.eq_ignore_ascii_case(name))
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct BiosValue {
    pub name: String,
    pub value: String,
    pub possible: Vec<String>,
    pub read_only: bool,
}

pub type BiosMap = HashMap<String, BiosValue>;

pub fn read_enumerations() -> Result<BiosMap> {
    let wmi = Wmi::connect(SCOPE)?;
    let mut map = HashMap::new();
    for o in wmi.query("SELECT * FROM HPBIOS_BIOSEnumeration")? {
        let name = o.get("Name").as_str().unwrap_or_default().trim().to_string();
        if name.is_empty() {
            continue;
        }
        let value = o.get("CurrentValue").as_str().unwrap_or_default().trim().to_string();
        let possible = o
            .get("PossibleValues")
            .as_strs()
            .into_iter()
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
            .collect();
        let read_only = o.get("IsReadOnly").as_i64().map(|v| v != 0).unwrap_or(false);
        map.insert(name.to_lowercase(), BiosValue { name, value, possible, read_only });
    }
    Ok(map)
}

pub fn read_strings() -> Result<HashMap<String, String>> {
    let wmi = Wmi::connect(SCOPE)?;
    let mut map = HashMap::new();
    for o in wmi.query("SELECT * FROM HPBIOS_BIOSString")? {
        let name = o.get("Name").as_str().unwrap_or_default().trim().to_string();
        if name.is_empty() {
            continue;
        }
        map.insert(name.to_lowercase(), o.get("Value").as_str().unwrap_or_default().trim().to_string());
    }
    Ok(map)
}

pub fn set(name: &str, value: &str) -> Result<()> {
    if option(name).is_none() {
        bail!("'{name}' is not on the allowed list.");
    }
    let wmi = Wmi::connect(SCOPE)?;
    let inst = wmi
        .instances("HPBIOS_BIOSSettingInterface")?
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("HPBIOS_BIOSSettingInterface not found."))?;
    let path = inst
        .get("__RELPATH")
        .as_str()
        .ok_or_else(|| anyhow!("HPBIOS_BIOSSettingInterface has no path"))?;
    let p = wmi.method_params("HPBIOS_BIOSSettingInterface", "SetBIOSSetting")?;
    p.put("Name", &Var::str(name))?;
    p.put("Value", &Var::str(value))?;
    p.put("Password", &Var::str(""))?;
    let r = wmi.exec(&path, "SetBIOSSetting", &p)?;
    let code = r.get("Return").as_i64().unwrap_or(0) as u32;
    if code != 0 {
        bail!("BIOS refused '{name}' = '{value}': {}", describe(code));
    }
    Ok(())
}

fn describe(code: u32) -> String {
    match code {
        1 => "not supported (1)".into(),
        2 => "unspecified error (2)".into(),
        3 => "timeout (3)".into(),
        4 => "failed (4)".into(),
        5 => "invalid parameter (5)".into(),
        6 => "access denied - a BIOS password is set (6)".into(),
        _ => format!("code {code}"),
    }
}
