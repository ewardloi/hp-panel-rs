
use std::thread::sleep;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use windows::Win32::System::Wmi::{WBEM_E_INVALID_METHOD_PARAMETERS, WBEM_E_INVALID_PARAMETER};

use crate::power;
use crate::wmi::{hresult_of, Obj, Var, Wmi};

const SCOPE: &str = r"root\wmi";
const SIGN: [u8; 4] = [0x53, 0x45, 0x43, 0x55];

pub const CMD_READ: u32 = 1;
pub const CMD_WRITE: u32 = 2;
pub const TYPE_FEATURES: u32 = 13;
pub const TYPE_THERMAL_MODE: u32 = 76;

pub struct BiosResult {
    pub return_code: u32,
    pub data: Vec<u8>,
}

pub fn exec(command: u32, command_type: u32, input: &[u8], return_size: usize) -> Result<BiosResult> {
    let method = match return_size {
        0 => "hpqBIOSInt0",
        4 => "hpqBIOSInt4",
        128 => "hpqBIOSInt128",
        1024 => "hpqBIOSInt1024",
        4096 => "hpqBIOSInt4096",
        _ => bail!("return size must be one of 0, 4, 128, 1024, 4096"),
    };
    if input.len() > 128 {
        bail!("input data longer than 128 bytes is not supported");
    }

    let lengths: [usize; 2] = if input.is_empty() { [128, 0] } else { [input.len(), 128] };
    let mut errors = Vec::new();
    let wmi = Wmi::connect(SCOPE)?;
    for len in lengths {
        match invoke(&wmi, method, command, command_type, input, len) {
            Ok(r) => return Ok(r),
            Err(e) => {
                let hr = hresult_of(&e);
                if hr == Some(WBEM_E_INVALID_PARAMETER.0) || hr == Some(WBEM_E_INVALID_METHOD_PARAMETERS.0) {
                    errors.push(format!("hpqBData length {len}: {e} (0x{:08X})", hr.unwrap_or(0) as u32));
                    continue;
                }
                return Err(e);
            }
        }
    }
    Err(anyhow!("{method} rejected every argument shape: {}", errors.join("; ")))
}

fn invoke(wmi: &Wmi, method: &str, command: u32, command_type: u32, input: &[u8], array_len: usize) -> Result<BiosResult> {
    let instances = wmi
        .instances("hpqBIntM")
        .map_err(|e| anyhow!("hpqBIntM not found (root\\wmi). Not an HP machine, or not running as administrator. ({e})"))?;
    let Some(inst) = instances.into_iter().next() else {
        bail!("hpqBIntM not found (root\\wmi). Not an HP machine, or not running as administrator.");
    };
    let path = inst
        .get("__RELPATH")
        .as_str()
        .ok_or_else(|| anyhow!("hpqBIntM instance has no path"))?;

    let params = wmi.method_params("hpqBIntM", method)?;
    let data_in = wmi.spawn("hpqBDataIn")?;

    let mut buf = vec![0u8; array_len];
    let n = input.len().min(array_len);
    buf[..n].copy_from_slice(&input[..n]);

    data_in.put("Sign", &Var::bytes(&SIGN)?)?;
    data_in.put("Command", &Var::i32(command as i32))?;
    data_in.put("CommandType", &Var::i32(command_type as i32))?;
    data_in.put("Size", &Var::i32(input.len() as i32))?;
    data_in.put("hpqBData", &Var::bytes(&buf)?)?;
    params.put("InData", &Var::object(&data_in.0)?)?;

    let out = wmi.exec(&path, method, &params)?;
    let out_data = match out.get("OutData") {
        crate::wmi::Val::Obj(o) => o,
        _ => bail!("{method} returned no OutData"),
    };
    Ok(read_out(&out_data))
}

fn read_out(o: &Obj) -> BiosResult {
    let rc = o.get("rwReturnCode").as_i64().unwrap_or(0) as u32;
    let data = o.get("Data").as_bytes();
    BiosResult { return_code: rc, data }
}


const MODE_BITS: [(u32, i32); 7] = [(1, 5), (2, 1), (4, 2), (5, 3), (7, 6), (6, 4), (3, 0)];

pub fn supported_modes() -> Result<Vec<i32>> {
    let r = exec(CMD_READ, TYPE_FEATURES, &[], 128)?;
    if r.return_code != 0 || r.data.len() < 7 {
        return Ok(vec![]);
    }
    let b = r.data[6];
    let mut modes = Vec::new();
    if b & 1 != 0 {
        for (bit, mode) in MODE_BITS {
            if b & (1u8 << bit) != 0 {
                modes.push(mode);
            }
        }
    }
    modes.sort();
    Ok(modes)
}

pub fn current_mode() -> Result<Option<i32>> {
    let r = exec(CMD_READ, TYPE_THERMAL_MODE, &[], 4)?;
    if r.return_code != 0 || r.data.is_empty() {
        return Ok(None);
    }
    Ok(Some(r.data[0] as i32))
}

pub fn set_mode(mode: i32, sync_windows: bool) -> Result<()> {
    let supported = supported_modes()?;
    if supported.is_empty() {
        bail!("Thermal control is not supported on this system.");
    }
    if !supported.contains(&mode) {
        let list: Vec<String> = supported.iter().map(|m| m.to_string()).collect();
        bail!("Mode {mode} is not supported (available: {}).", list.join(", "));
    }

    let previous = current_mode().ok().flatten();
    let failure = match try_write(mode, sync_windows) {
        Ok(None) => return Ok(()),
        Ok(Some(f)) => f,
        Err(e) => e.to_string(),
    };
    let restored = rollback(previous, sync_windows);
    bail!("Could not apply the mode: {failure}. {restored}")
}

fn try_write(mode: i32, sync_windows: bool) -> Result<Option<String>> {
    let w = exec(CMD_WRITE, TYPE_THERMAL_MODE, &[mode as u8, 0, 0, 0], 0)?;
    if w.return_code != 0 {
        return Ok(Some(format!("the BIOS returned code {}", w.return_code)));
    }
    if sync_windows {
        power::set(power::for_bios_mode(mode));
    }
    let now = wait_for_mode(mode);
    if now == Some(mode) {
        return Ok(None);
    }
    Ok(Some(format!(
        "the BIOS still reports {}",
        now.map(|m| m.to_string()).unwrap_or_else(|| "no mode".into())
    )))
}

fn wait_for_mode(mode: i32) -> Option<i32> {
    let mut now = None;
    for _ in 0..6 {
        now = current_mode().ok().flatten();
        if now == Some(mode) {
            return now;
        }
        sleep(Duration::from_millis(250));
    }
    now
}

fn rollback(previous: Option<i32>, sync_windows: bool) -> String {
    let Some(prev) = previous else {
        return "The previous mode is unknown, so nothing was restored.".into();
    };
    let r = (|| -> Result<String> {
        let mut now = current_mode()?;
        if now != Some(prev) {
            let w = exec(CMD_WRITE, TYPE_THERMAL_MODE, &[prev as u8, 0, 0, 0], 0)?;
            if w.return_code != 0 {
                return Ok(format!("Restoring the previous mode failed (BIOS code {}).", w.return_code));
            }
            now = wait_for_mode(prev);
        }
        if sync_windows {
            power::set(power::for_bios_mode(prev));
        }
        Ok(if now == Some(prev) {
            "The previous mode was restored.".into()
        } else {
            "Restoring the previous mode could not be confirmed.".into()
        })
    })();
    r.unwrap_or_else(|e| format!("Restoring the previous mode failed: {e}"))
}
