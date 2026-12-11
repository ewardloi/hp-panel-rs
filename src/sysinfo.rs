
use std::collections::HashMap;

use crate::wmi::{Obj, Wmi};

#[derive(Clone, Debug, Default)]
pub struct BatteryInfo {
    pub percent: Option<i32>,
    pub charging: Option<bool>,
    pub discharging: Option<bool>,
    pub on_ac: Option<bool>,
    pub design_mwh: Option<f64>,
    pub full_mwh: Option<f64>,
    pub remaining_mwh: Option<f64>,
    pub rate_mw: Option<f64>,
    pub cycles: Option<i32>,
    pub run_time_minutes: Option<i32>,
    pub serial: Option<String>,
    pub name: Option<String>,
}

impl BatteryInfo {
    pub fn health_percent(&self) -> Option<f64> {
        match (self.design_mwh, self.full_mwh) {
            (Some(d), Some(f)) if d > 0.0 && f > 0.0 => Some((f / d * 100.0).min(100.0)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct InfoLine {
    pub group: String,
    pub label: String,
    pub value: String,
}

fn first(wmi: &Option<Wmi>, wql: &str) -> Option<Obj> {
    wmi.as_ref()?.query(wql).ok()?.into_iter().next()
}

fn all(wmi: &Option<Wmi>, wql: &str) -> Vec<Obj> {
    wmi.as_ref().and_then(|w| w.query(wql).ok()).unwrap_or_default()
}

pub fn read_battery() -> BatteryInfo {
    let cim = Wmi::connect(r"root\cimv2").ok();
    let wmi = Wmi::connect(r"root\wmi").ok();
    let mut b = BatteryInfo::default();

    if let Some(o) = first(&cim, "SELECT * FROM Win32_Battery") {
        b.percent = o.get("EstimatedChargeRemaining").as_i64().map(|v| v as i32);
        b.run_time_minutes = o.get("EstimatedRunTime").as_i64().filter(|&v| v < 71582788).map(|v| v as i32);
        b.name = o.get("Name").as_str().map(|s| s.trim().to_string());
    }

    if let Some(o) = first(&wmi, "SELECT * FROM BatteryStatus") {
        b.charging = o.get("Charging").as_bool();
        b.discharging = o.get("Discharging").as_bool();
        b.on_ac = o.get("PowerOnline").as_bool();
        b.remaining_mwh = o.get("RemainingCapacity").as_f64();
        let ch = o.get("ChargeRate").as_f64();
        let dis = o.get("DischargeRate").as_f64();
        b.rate_mw = if b.charging == Some(true) {
            ch
        } else if b.discharging == Some(true) {
            dis
        } else {
            Some(0.0)
        };
    }

    if let Some(o) = first(&wmi, "SELECT * FROM BatteryStaticData") {
        b.design_mwh = o.get("DesignedCapacity").as_f64();
        b.serial = o.get("SerialNumber").as_str().map(|s| s.trim().to_string());
    }

    if let Some(o) = first(&wmi, "SELECT * FROM BatteryFullChargedCapacity") {
        b.full_mwh = o.get("FullChargedCapacity").as_f64();
    }

    if let Some(o) = first(&wmi, "SELECT * FROM BatteryCycleCount") {
        b.cycles = o.get("CycleCount").as_i64().map(|v| v as i32).filter(|&v| v != 0);
    }
    b
}

pub fn read_device(bios: &HashMap<String, String>, bat: &BatteryInfo) -> Vec<InfoLine> {
    let mut l = Vec::new();
    let mut add = |g: &str, label: &str, v: Option<String>| {
        if let Some(v) = v {
            let v = v.trim();
            if !v.is_empty() {
                l.push(InfoLine { group: g.into(), label: label.into(), value: v.into() });
            }
        }
    };
    let b = |key: &str| bios.get(&key.to_lowercase()).cloned().unwrap_or_default();
    let prefer = |bios_val: String, fallback: Option<String>| if bios_val.trim().is_empty() { fallback } else { Some(bios_val) };

    let cim = Wmi::connect(r"root\cimv2").ok();

    let cs = first(&cim, "SELECT * FROM Win32_ComputerSystem");
    let cs_str = |name: &str| cs.as_ref().and_then(|o| o.get(name).as_str());
    add("Device", "Model", prefer(b("Product Name"), cs_str("Model")));
    add("Device", "Product number", prefer(b("Product Number"), cs_str("SystemSKUNumber")));
    add("Device", "Serial number", Some(b("Serial Number")));
    add("Device", "Family", prefer(b("System Family"), cs_str("SystemFamily")));
    add("Device", "UUID", Some(format_uuid(&b("UUID"))));
    add("Device", "Board ID", Some(b("System Board ID")));
    add("Device", "Board CT number", Some(b("System Board CT Number")));
    add("Device", "Build ID", Some(b("Build ID")));

    if let Some(o) = first(&cim, "SELECT * FROM Win32_BIOS") {
        let v = o.get("SMBIOSBIOSVersion").as_str().unwrap_or_default().trim().to_string();
        let date = parse_wmi_date(o.get("ReleaseDate").as_str().as_deref());
        add("Firmware", "BIOS", Some(if date.is_empty() { v } else { format!("{v}  ({date})") }));
        add("Firmware", "BIOS vendor", o.get("Manufacturer").as_str());
    }

    if let Some(o) = first(&cim, "SELECT * FROM Win32_Processor") {
        add("Hardware", "Processor", Some(clean(o.get("Name").as_str())));
        let cores = match (o.get("NumberOfCores").as_i64(), o.get("NumberOfLogicalProcessors").as_i64()) {
            (Some(c), Some(t)) => format!("{c} cores / {t} threads"),
            _ => String::new(),
        };
        add("Hardware", "Cores", Some(cores));
    }

    let mut gpus: Vec<String> = Vec::new();
    for o in all(&cim, "SELECT * FROM Win32_VideoController") {
        let n = clean(o.get("Name").as_str());
        if !n.is_empty() && !gpus.contains(&n) {
            gpus.push(n);
        }
    }
    add("Hardware", "Graphics", Some(gpus.join(", ")));

    let mut bytes = 0f64;
    let mut speeds = Vec::new();
    for o in all(&cim, "SELECT * FROM Win32_PhysicalMemory") {
        if let Some(c) = o.get("Capacity").as_f64() {
            bytes += c;
        }
        if let Some(s) = o.get("Speed").as_i64() {
            speeds.push(format!("{s} MT/s"));
        }
    }
    if bytes > 0.0 {
        let gb = trim_num(bytes / 1073741824.0, 1);
        let extra = speeds.first().map(|s| format!("  ({s})")).unwrap_or_default();
        add("Hardware", "Memory", Some(format!("{gb} GB{extra}")));
    }

    for o in all(&cim, "SELECT * FROM Win32_DiskDrive") {
        let size = o.get("Size").as_f64().unwrap_or(0.0) / 1e9;
        add("Hardware", "Storage", Some(format!("{}  {:.0} GB", clean(o.get("Model").as_str()), size)));
    }

    if let Some(o) = first(&cim, "SELECT * FROM Win32_OperatingSystem") {
        add(
            "Software",
            "Windows",
            Some(format!("{}  ({})", clean(o.get("Caption").as_str()), o.get("Version").as_str().unwrap_or_default())),
        );
    }

    add("Battery", "Model", bat.name.clone());
    add("Battery", "Serial number", bat.serial.clone());
    l
}

pub fn trim_num(v: f64, decimals: usize) -> String {
    let s = format!("{v:.decimals$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

fn clean(s: Option<String>) -> String {
    let s = s.unwrap_or_default().replace("(R)", "").replace("(TM)", "");
    s.replace("  ", " ").trim().to_string()
}

fn parse_wmi_date(s: Option<&str>) -> String {
    let Some(s) = s else { return String::new() };
    if s.len() < 8 || !s.is_char_boundary(8) {
        return String::new();
    }
    let d = &s[..8];
    let (Ok(y), Ok(m), Ok(day)) = (d[0..4].parse::<u32>(), d[4..6].parse::<usize>(), d[6..8].parse::<u32>()) else {
        return String::new();
    };
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    if !(1..=12).contains(&m) || day == 0 || day > 31 {
        return String::new();
    }
    format!("{day} {} {y}", MONTHS[m - 1])
}

fn format_uuid(u: &str) -> String {
    let u = u.trim();
    if u.len() == 32 && u.is_ascii() {
        format!("{}-{}-{}-{}-{}", &u[..8], &u[8..12], &u[12..16], &u[16..20], &u[20..])
    } else {
        u.to_string()
    }
}
