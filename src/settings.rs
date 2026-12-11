
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

pub const ACTION_PANEL: &str = "panel";
pub const ACTION_CYCLE: &str = "cycle";
pub const ACTION_MODE_PREFIX: &str = "mode:";

pub static SAVING_DISABLED: AtomicBool = AtomicBool::new(false);

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "PascalCase", default)]
pub struct Settings {
    pub triggers: BTreeMap<String, String>,
    pub restore_last_mode_on_start: bool,
    pub last_mode: Option<String>,
    pub sync_windows_power_mode: bool,
    pub follow_windows_power_mode: bool,
    pub poll_interval_seconds: i32,
    pub poll_interval_on_battery_seconds: i32,
    pub device_name: Option<String>,
    pub mode_numbers: Option<BTreeMap<String, i32>>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            triggers: default_triggers(),
            restore_last_mode_on_start: true,
            last_mode: None,
            sync_windows_power_mode: true,
            follow_windows_power_mode: true,
            poll_interval_seconds: 5,
            poll_interval_on_battery_seconds: 1,
            device_name: None,
            mode_numbers: None,
        }
    }
}

pub fn default_triggers() -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    m.insert(ACTION_PANEL.to_string(), "Ctrl+Alt+P".to_string());
    m.insert(ACTION_CYCLE.to_string(), "Ctrl+Alt+M".to_string());
    m
}

pub fn dir_path() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("HpPanel")
}

pub fn temp_dir_path() -> PathBuf {
    std::env::temp_dir().join("HpPanel")
}

pub fn file_path() -> PathBuf {
    dir_path().join("settings.json")
}

pub fn clean_temp() {
    let Ok(rd) = std::fs::read_dir(temp_dir_path()) else { return };
    let now = SystemTime::now();
    for e in rd.flatten() {
        let p = e.path();
        if !p.is_file() {
            continue;
        }
        let is_log = p.file_name().map(|n| n.eq_ignore_ascii_case("crash.log")).unwrap_or(false);
        let max = Duration::from_secs(if is_log { 7 * 86400 } else { 86400 });
        if let Ok(modified) = e.metadata().and_then(|m| m.modified()) {
            if now.duration_since(modified).unwrap_or_default() > max {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
}

impl Settings {
    pub fn load() -> Settings {
        if let Ok(text) = std::fs::read_to_string(file_path()) {
            let text = text.trim_start_matches('\u{feff}');
            if let Ok(s) = serde_json::from_str::<Settings>(text) {
                return s;
            }
        }
        let d = Settings::default();
        d.save();
        d
    }

    pub fn save(&self) {
        if SAVING_DISABLED.load(Ordering::SeqCst) {
            return;
        }
        let _ = std::fs::create_dir_all(dir_path());
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(file_path(), json);
        }
    }

    pub fn trigger_for(&self, action: &str) -> String {
        self.triggers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(action))
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    }

    pub fn set_trigger(&mut self, action: &str, spec: &str) {
        let key = self
            .triggers
            .keys()
            .find(|k| k.eq_ignore_ascii_case(action))
            .cloned()
            .unwrap_or_else(|| action.to_string());
        self.triggers.insert(key, spec.to_string());
    }

    pub fn build_modes(&self) -> Vec<ModeDef> {
        let n = |name: &str, def: i32| {
            self.mode_numbers
                .as_ref()
                .and_then(|m| m.get(name).copied())
                .unwrap_or(def)
        };
        vec![
            ModeDef::new("Performance", n("Performance", 0), "Maximum performance", [255, 140, 66], &[]),
            ModeDef::new("Balanced", n("Balanced", 1), "Everyday default", [77, 163, 255], &[5]),
            ModeDef::new("Cool", n("Cool", 2), "Lower temperatures", [70, 209, 214], &[]),
            ModeDef::new("Quiet", n("Quiet", 3), "Minimum fan noise", [107, 203, 119], &[]),
            ModeDef::new("Power Saver", n("Power Saver", 4), "Longest battery life", [240, 200, 70], &[]),
        ]
    }
}

#[derive(Clone, Debug)]
pub struct ModeDef {
    pub name: String,
    pub number: i32,
    pub hint: String,
    pub accent: [u8; 3],
    pub also: Vec<i32>,
}

impl ModeDef {
    fn new(name: &str, number: i32, hint: &str, accent: [u8; 3], also: &[i32]) -> ModeDef {
        ModeDef { name: name.into(), number, hint: hint.into(), accent, also: also.to_vec() }
    }

    pub fn matches(&self, n: Option<i32>) -> bool {
        match n {
            Some(v) => v == self.number || self.also.contains(&v),
            None => false,
        }
    }
}
