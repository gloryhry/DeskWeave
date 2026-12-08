//! Read-only desktop inspection. This example never calls DesktopHost::discover,
//! sends 0x052c, changes HWND relationships, toggles icons, or starts DeskWeave.
//!
//! cargo run -p deskweave-win-host --example host_check -- --snapshot before.json
//! cargo run -p deskweave-win-host --example host_check -- --compare before.json
//! cargo run -p deskweave-win-host --example host_check -- --expect-hidden true
//! Optional --recovery-file PATH reports marker metadata for an isolated profile.

#![cfg(windows)]

use deskweave_win_host::{desktop_icons_hidden, primary_monitor, OleApartment};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    fs,
    io::Write,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};
use windows::Win32::Foundation::{HWND, RECT};

#[link(name = "user32")]
unsafe extern "system" {
    fn EnumWindows(
        callback: unsafe extern "system" fn(HWND, isize) -> i32,
        parameter: isize,
    ) -> i32;
    fn EnumChildWindows(
        parent: HWND,
        callback: unsafe extern "system" fn(HWND, isize) -> i32,
        parameter: isize,
    ) -> i32;
    fn GetClassNameW(window: HWND, class: *mut u16, count: i32) -> i32;
    fn GetParent(window: HWND) -> HWND;
    fn IsWindowVisible(window: HWND) -> i32;
    fn GetWindowRect(window: HWND, rect: *mut RECT) -> i32;
    fn GetWindowThreadProcessId(window: HWND, process: *mut u32) -> u32;
    fn GetWindowLongPtrW(window: HWND, index: i32) -> isize;
    fn GetDpiForWindow(window: HWND) -> u32;
    fn SetProcessDpiAwarenessContext(context: isize) -> i32;
}

#[derive(Debug, Serialize, Deserialize)]
struct WindowInfo {
    handle: String,
    parent: String,
    class: String,
    visible: bool,
    process_id: u32,
    is_child: bool,
    no_activate: bool,
    dpi: u32,
    rect: [i32; 4],
}

#[derive(Debug, Serialize, Deserialize)]
struct Snapshot {
    format_version: u32,
    captured_unix_ms: u128,
    icons_hidden: bool,
    monitor_rect: [i32; 4],
    work_rect: [i32; 4],
    system_dpi: u32,
    windows: Vec<WindowInfo>,
    recovery_marker: Option<serde_json::Value>,
}

#[derive(Default)]
struct Options {
    json: bool,
    snapshot: Option<PathBuf>,
    compare: Option<PathBuf>,
    recovery_file: Option<PathBuf>,
    expected_hidden: Option<bool>,
}

fn parse_options(arguments: impl IntoIterator<Item = OsString>) -> Result<Options, String> {
    let mut arguments = arguments.into_iter();
    let mut options = Options::default();
    while let Some(argument) = arguments.next() {
        match argument.to_str() {
            Some("--json") => options.json = true,
            Some("--snapshot" | "--compare" | "--recovery-file" | "--expect-hidden") => {
                let value = arguments
                    .next()
                    .ok_or_else(|| format!("{} requires a value", argument.to_string_lossy()))?;
                match argument.to_str() {
                    Some("--snapshot") => options.snapshot = Some(value.into()),
                    Some("--compare") => options.compare = Some(value.into()),
                    Some("--recovery-file") => options.recovery_file = Some(value.into()),
                    _ => {
                        options.expected_hidden = Some(match value.to_str() {
                            Some("true") => true,
                            Some("false") => false,
                            _ => return Err("--expect-hidden must be true or false".into()),
                        });
                    }
                }
            }
            _ => return Err(format!("Unknown option: {}", argument.to_string_lossy())),
        }
    }
    if options.snapshot.is_some() && options.compare.is_some() {
        return Err("Use --snapshot or --compare separately to protect the baseline".into());
    }
    Ok(options)
}

fn window_class(window: HWND) -> String {
    let mut name = [0u16; 256];
    let count = unsafe { GetClassNameW(window, name.as_mut_ptr(), name.len() as i32) };
    String::from_utf16_lossy(&name[..count.max(0) as usize])
}

fn interesting(class: &str) -> bool {
    matches!(
        class,
        "Progman" | "WorkerW" | "SHELLDLL_DefView" | "SysListView32"
    ) || class.starts_with("DeskWeave")
        || class.starts_with("bizhi")
}

fn read_window(window: HWND, class: String) -> WindowInfo {
    unsafe {
        let mut rect = RECT::default();
        GetWindowRect(window, &mut rect);
        let mut process_id = 0;
        GetWindowThreadProcessId(window, &mut process_id);
        WindowInfo {
            handle: format!("0x{:x}", window.0 as usize),
            parent: format!("0x{:x}", GetParent(window).0 as usize),
            class,
            visible: IsWindowVisible(window) != 0,
            process_id,
            is_child: GetWindowLongPtrW(window, -16) & 0x40000000 != 0,
            no_activate: GetWindowLongPtrW(window, -20) & 0x08000000 != 0,
            dpi: GetDpiForWindow(window),
            rect: [rect.left, rect.top, rect.right, rect.bottom],
        }
    }
}

unsafe extern "system" fn enumerate_child(window: HWND, parameter: isize) -> i32 {
    let class = window_class(window);
    if interesting(&class) {
        let windows = unsafe { &mut *(parameter as *mut Vec<WindowInfo>) };
        windows.push(read_window(window, class));
    }
    1
}

unsafe extern "system" fn enumerate_top(window: HWND, parameter: isize) -> i32 {
    let class = window_class(window);
    if interesting(&class) {
        let windows = unsafe { &mut *(parameter as *mut Vec<WindowInfo>) };
        windows.push(read_window(window, class));
        unsafe { EnumChildWindows(window, enumerate_child, parameter) };
    }
    1
}

fn capture(options: &Options) -> Result<Snapshot, String> {
    let _ole = OleApartment::initialize()?;
    let monitor = primary_monitor()?;
    let icons_hidden = desktop_icons_hidden()?;
    let mut windows = Vec::<WindowInfo>::new();
    if unsafe { EnumWindows(enumerate_top, &mut windows as *mut Vec<WindowInfo> as isize) } == 0 {
        return Err(format!(
            "EnumWindows failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    windows.sort_by(|a, b| a.handle.cmp(&b.handle));
    windows.dedup_by(|a, b| a.handle == b.handle);
    let recovery_marker = if let Some(path) = &options.recovery_file {
        match fs::read(path) {
            Ok(bytes) => Some(
                serde_json::from_slice(&bytes)
                    .map_err(|error| format!("Recovery marker is unreadable: {error}"))?,
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(format!("Reading recovery marker: {error}")),
        }
    } else {
        None
    };
    Ok(Snapshot {
        format_version: 1,
        captured_unix_ms: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
        icons_hidden,
        monitor_rect: [
            monitor.monitor_rect.left,
            monitor.monitor_rect.top,
            monitor.monitor_rect.right,
            monitor.monitor_rect.bottom,
        ],
        work_rect: [
            monitor.work_rect.left,
            monitor.work_rect.top,
            monitor.work_rect.right,
            monitor.work_rect.bottom,
        ],
        system_dpi: monitor.dpi,
        windows,
        recovery_marker,
    })
}

fn run() -> Result<i32, String> {
    // Match the application's PerMonitorV2 coordinate space; this only affects this inspector.
    unsafe {
        SetProcessDpiAwarenessContext(-4);
    }
    let options = parse_options(std::env::args_os().skip(1))?;
    let snapshot = capture(&options)?;
    let mut matched = true;
    if let Some(path) = &options.compare {
        let baseline: Snapshot =
            serde_json::from_slice(&fs::read(path).map_err(|error| error.to_string())?)
                .map_err(|error| format!("Invalid baseline: {error}"))?;
        if baseline.format_version != 1 {
            return Err("Unsupported baseline version".into());
        }
        matched = snapshot.icons_hidden == baseline.icons_hidden;
        eprintln!(
            "Restoration comparison: {} (before={}, now={})",
            if matched { "PASS" } else { "FAIL" },
            baseline.icons_hidden,
            snapshot.icons_hidden
        );
    }
    if let Some(expected) = options.expected_hidden {
        let expected_matched = snapshot.icons_hidden == expected;
        matched &= expected_matched;
        eprintln!(
            "Expected FWF_NOICONS={expected}: {}",
            if expected_matched { "PASS" } else { "FAIL" }
        );
    }
    if let Some(path) = &options.snapshot {
        let bytes = serde_json::to_vec_pretty(&snapshot).map_err(|error| error.to_string())?;
        // Refuse to overwrite a pre-run baseline accidentally.
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(path)
            .map_err(|error| {
                format!("Creating snapshot (existing files are protected): {error}")
            })?;
        file.write_all(&bytes).map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
    }
    if options.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&snapshot).map_err(|error| error.to_string())?
        );
    } else {
        println!(
            "FWF_NOICONS={} (read-only)\nprimary={:?}\nwork={:?}\nsystem_dpi={}",
            snapshot.icons_hidden, snapshot.monitor_rect, snapshot.work_rect, snapshot.system_dpi
        );
        for window in &snapshot.windows {
            println!(
                "{} {:<22} parent={} pid={} visible={} child={} noactivate={} dpi={} rect={:?}",
                window.handle,
                window.class,
                window.parent,
                window.process_id,
                window.visible,
                window.is_child,
                window.no_activate,
                window.dpi,
                window.rect
            );
        }
        if options.recovery_file.is_some() {
            println!(
                "recovery_marker={}",
                snapshot
                    .recovery_marker
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| "absent".into())
            );
        }
    }
    Ok(if matched { 0 } else { 2 })
}

fn main() {
    match run() {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            eprintln!("host_check: {error}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snapshot_cli_preserves_unicode_paths_and_rejects_baseline_overwrite_modes() {
        let options = parse_options(
            ["--snapshot", r"C:\测试 目录\before.json", "--json"].map(OsString::from),
        )
        .unwrap();
        assert!(options.json);
        assert_eq!(
            options.snapshot,
            Some(PathBuf::from(r"C:\测试 目录\before.json"))
        );
        assert!(
            parse_options(["--snapshot", "a.json", "--compare", "a.json"].map(OsString::from))
                .is_err()
        );
        assert!(parse_options(["--expect-hidden", "1"].map(OsString::from)).is_err());
    }
}
