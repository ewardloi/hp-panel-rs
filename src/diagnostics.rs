
use std::fmt::Write as _;
use std::path::PathBuf;

use anyhow::Result;

use crate::settings::temp_dir_path;
use crate::wmi::Wmi;
use crate::{hpbios, power};

fn section(sb: &mut String, title: &str, body: impl FnOnce() -> Result<String>) {
    let _ = writeln!(sb, "=== {title} ===");
    match body() {
        Ok(s) => {
            let _ = writeln!(sb, "{s}");
        }
        Err(e) => {
            let _ = writeln!(sb, "ERROR: {e:#}");
        }
    }
    sb.push('\n');
}

pub fn save(last_error: &str) -> Result<PathBuf> {
    let mut sb = String::new();
    let _ = writeln!(sb, "HP Panel (Rust) diagnostics  {}", crate::log::timestamp());
    let _ = writeln!(sb, "Last error: {}", if last_error.is_empty() { "(none)" } else { last_error });
    sb.push('\n');

    section(&mut sb, "Support query (type 13, 128 bytes)", || {
        let r = hpbios::exec(hpbios::CMD_READ, hpbios::TYPE_FEATURES, &[], 128)?;
        let hex: Vec<String> = r.data.iter().map(|b| format!("{b:02X}")).collect();
        Ok(format!("returnCode={}\n{}", r.return_code, hex.join("-")))
    });
    section(&mut sb, "Supported modes", || {
        Ok(hpbios::supported_modes()?.iter().map(|m| m.to_string()).collect::<Vec<_>>().join(", "))
    });
    section(&mut sb, "Current mode (type 76)", || {
        Ok(hpbios::current_mode()?.map(|m| m.to_string()).unwrap_or_else(|| "n/a".into()))
    });
    section(&mut sb, "Windows power mode", || {
        Ok(format!(
            "configured={}, effective={}, onBattery={}",
            power::name(power::configured()),
            power::name(power::effective()),
            power::on_battery()
        ))
    });
    for name in ["hpqBIntM", "hpqBDataIn", "hpqBDataOut0", "hpqBDataOut4", "hpqBDataOut128", "hpqBEvnt"] {
        section(&mut sb, &format!("WMI definition: {name}"), || {
            let w = Wmi::connect(r"root\wmi")?;
            Ok(w.class(name)?.text())
        });
    }

    let dir = temp_dir_path();
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("diagnostics.txt");
    std::fs::write(&path, sb)?;
    Ok(path)
}
