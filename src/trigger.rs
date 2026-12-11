
pub const MOD_ALT: u32 = 1;
pub const MOD_CTRL: u32 = 2;
pub const MOD_SHIFT: u32 = 4;
pub const MOD_WIN: u32 = 8;

pub fn is_bios(spec: &str) -> bool {
    spec.len() >= 3 && spec[..3].eq_ignore_ascii_case("HP:")
}

pub fn format_bios(id: u32, data: u32) -> String {
    format!("HP:{id}:{data}")
}

pub fn parse_bios(spec: &str) -> Option<(u32, u32)> {
    if !is_bios(spec) {
        return None;
    }
    let p: Vec<&str> = spec.split(':').collect();
    if p.len() != 3 {
        return None;
    }
    Some((p[1].parse().ok()?, p[2].parse().ok()?))
}

pub fn format(mods: u32, vk: u32) -> String {
    let mut parts: Vec<String> = Vec::new();
    if mods & MOD_CTRL != 0 {
        parts.push("Ctrl".into());
    }
    if mods & MOD_ALT != 0 {
        parts.push("Alt".into());
    }
    if mods & MOD_SHIFT != 0 {
        parts.push("Shift".into());
    }
    if mods & MOD_WIN != 0 {
        parts.push("Win".into());
    }
    parts.push(if vk == 0 { "...".into() } else { key_name(vk) });
    parts.join("+")
}

pub fn key_name(vk: u32) -> String {
    if (0x30..=0x39).contains(&vk) || (0x41..=0x5A).contains(&vk) {
        return char::from_u32(vk).unwrap().to_string();
    }
    if (0x70..=0x87).contains(&vk) {
        return format!("F{}", vk - 0x6F);
    }
    if (0x60..=0x69).contains(&vk) {
        return format!("NumPad{}", vk - 0x60);
    }
    for (code, name) in NAMES {
        if *code == vk {
            return (*name).to_string();
        }
    }
    format!("0x{vk:02X}")
}

pub fn parse_keyboard(spec: &str) -> Option<(u32, u32)> {
    if spec.trim().is_empty() || is_bios(spec) {
        return None;
    }
    let parts: Vec<&str> = spec.split('+').map(|p| p.trim()).filter(|p| !p.is_empty()).collect();
    let (key, mods_part) = parts.split_last()?;
    let mut mods = 0;
    for m in mods_part {
        match m.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods |= MOD_CTRL,
            "alt" => mods |= MOD_ALT,
            "shift" => mods |= MOD_SHIFT,
            "win" | "windows" => mods |= MOD_WIN,
            _ => return None,
        }
    }
    let k = *key;
    let mut chars = k.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if c.is_ascii_alphanumeric() {
            return Some((mods, c.to_ascii_uppercase() as u32));
        }
    }
    if k.len() > 2 && k[..2].eq_ignore_ascii_case("0x") {
        if let Ok(raw) = u32::from_str_radix(&k[2..], 16) {
            if raw > 0 && raw <= 0xFF {
                return Some((mods, raw));
            }
        }
    }
    let lower = k.to_ascii_lowercase();
    if let Some(n) = lower.strip_prefix('f').and_then(|x| x.parse::<u32>().ok()) {
        if (1..=24).contains(&n) {
            return Some((mods, 0x6F + n));
        }
    }
    if let Some(n) = lower.strip_prefix("numpad").and_then(|x| x.parse::<u32>().ok()) {
        if n <= 9 {
            return Some((mods, 0x60 + n));
        }
    }
    if let Some(n) = lower.strip_prefix('d').and_then(|x| x.parse::<u32>().ok()) {
        if n <= 9 && lower.len() == 2 {
            return Some((mods, 0x30 + n));
        }
    }
    for (code, name) in NAMES.iter().chain(ALIASES.iter()) {
        if name.eq_ignore_ascii_case(k) {
            return Some((mods, *code));
        }
    }
    None
}

pub fn describe(spec: &str) -> String {
    if spec.trim().is_empty() {
        return "not assigned".into();
    }
    if let Some((id, data)) = parse_bios(spec) {
        return format!("HP key (event {id}/{data})");
    }
    spec.to_string()
}

pub fn is_modifier(vk: u32) -> bool {
    matches!(vk, 0x10 | 0x11 | 0x12 | 0xA0..=0xA5 | 0x5B | 0x5C)
}

pub fn modifier_flag(vk: u32) -> u32 {
    match vk {
        0x11 | 0xA2 | 0xA3 => MOD_CTRL,
        0x12 | 0xA4 | 0xA5 => MOD_ALT,
        0x10 | 0xA0 | 0xA1 => MOD_SHIFT,
        0x5B | 0x5C => MOD_WIN,
        _ => 0,
    }
}

static NAMES: &[(u32, &str)] = &[
    (0x03, "Cancel"),
    (0x08, "Back"),
    (0x09, "Tab"),
    (0x0C, "Clear"),
    (0x0D, "Return"),
    (0x13, "Pause"),
    (0x14, "Capital"),
    (0x1B, "Escape"),
    (0x20, "Space"),
    (0x21, "PageUp"),
    (0x22, "Next"),
    (0x23, "End"),
    (0x24, "Home"),
    (0x25, "Left"),
    (0x26, "Up"),
    (0x27, "Right"),
    (0x28, "Down"),
    (0x29, "Select"),
    (0x2A, "Print"),
    (0x2B, "Execute"),
    (0x2C, "PrintScreen"),
    (0x2D, "Insert"),
    (0x2E, "Delete"),
    (0x2F, "Help"),
    (0x5D, "Apps"),
    (0x5F, "Sleep"),
    (0x6A, "Multiply"),
    (0x6B, "Add"),
    (0x6C, "Separator"),
    (0x6D, "Subtract"),
    (0x6E, "Decimal"),
    (0x6F, "Divide"),
    (0x90, "NumLock"),
    (0x91, "Scroll"),
    (0xA6, "BrowserBack"),
    (0xA7, "BrowserForward"),
    (0xA8, "BrowserRefresh"),
    (0xA9, "BrowserStop"),
    (0xAA, "BrowserSearch"),
    (0xAB, "BrowserFavorites"),
    (0xAC, "BrowserHome"),
    (0xAD, "VolumeMute"),
    (0xAE, "VolumeDown"),
    (0xAF, "VolumeUp"),
    (0xB0, "MediaNextTrack"),
    (0xB1, "MediaPreviousTrack"),
    (0xB2, "MediaStop"),
    (0xB3, "MediaPlayPause"),
    (0xB4, "LaunchMail"),
    (0xB5, "SelectMedia"),
    (0xB6, "LaunchApplication1"),
    (0xB7, "LaunchApplication2"),
    (0xBA, "OemSemicolon"),
    (0xBB, "Oemplus"),
    (0xBC, "Oemcomma"),
    (0xBD, "OemMinus"),
    (0xBE, "OemPeriod"),
    (0xBF, "OemQuestion"),
    (0xC0, "Oemtilde"),
    (0xDB, "OemOpenBrackets"),
    (0xDC, "OemPipe"),
    (0xDD, "OemCloseBrackets"),
    (0xDE, "OemQuotes"),
    (0xDF, "Oem8"),
    (0xE2, "OemBackslash"),
];

static ALIASES: &[(u32, &str)] = &[
    (0x0D, "Enter"),
    (0x14, "CapsLock"),
    (0x21, "Prior"),
    (0x22, "PageDown"),
    (0x2C, "Snapshot"),
    (0x1B, "Esc"),
    (0x2E, "Del"),
    (0x2D, "Ins"),
    (0x08, "Backspace"),
    (0xBA, "Oem1"),
    (0xBF, "Oem2"),
    (0xC0, "Oem3"),
    (0xDB, "Oem4"),
    (0xDC, "Oem5"),
    (0xDD, "Oem6"),
    (0xDE, "Oem7"),
    (0xE2, "Oem102"),
];

