# HP Panel (Rust)

Rust port of [ewardloi/hp-panel](https://github.com/ewardloi/hp-panel), originally written with C#/WinForms.
The application lives in the tray and controls HP performance modes through the BIOS (WMI `hpqBIntM`).
It also displays battery and device information and allows changing supported BIOS settings.

## Build

Requirements:
- Rust (stable MSVC toolchain): https://rustup.rs
- Visual Studio Build Tools with the "Desktop development with C++" workload, providing
  the linker and `rc.exe` used to embed the icon and manifest.

```
cargo build --release
```

The output file is `target\release\HpPanel.exe`. It is a single executable and does not require .NET.
The manifest requires administrator privileges, otherwise BIOS WMI access is unavailable.

## Running

| Command | Purpose |
|---|---|
| `HpPanel.exe` | Start with the panel open |
| `HpPanel.exe --tray` | Start in the tray only (used by autostart; restores the last mode) |
| `HpPanel.exe --autostart on` / `off` | Enable or disable autostart through Task Scheduler |

Left-click the tray icon to open the panel and right-click for the menu.
Default hotkeys: `Ctrl+Alt+P` opens the panel and `Ctrl+Alt+M` switches to the next mode.
They can be reassigned, including to special HP keys, from the tray menu: "Hotkeys and buttons".

Settings are stored in `%APPDATA%\HpPanel\settings.json` using the original application's format.
Error logs are written to `%TEMP%\HpPanel\crash.log`.

## Project

| File | Purpose |
|---|---|
| `src/wmi.rs` | COM-based WMI client (`IWbemServices`) for queries, nested-object method calls and events |
| `src/hpbios.rs` | `hpqBIntM` calls and thermal-mode reads and updates with rollback |
| `src/bios_settings.rs` | `root\HP\InstrumentedBIOS` |
| `src/power.rs` | Windows power modes (powrprof, loaded dynamically) |
| `src/sysinfo.rs` | Battery and device information |
| `src/app.rs` | State, background workers and application logic (equivalent to `TrayApp.cs`) |
| `src/shell.rs` | Win32 thread for the tray, menu, notifications, hotkeys, hooks and key capture |
| `src/ui.rs` | egui panel |
| `src/trigger.rs` | Hotkey format (key names are compatible with .NET `Keys`) |
