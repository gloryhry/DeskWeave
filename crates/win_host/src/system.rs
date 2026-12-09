use crate::{last_error, wide, HostResult};
use std::{
    ffi::OsString,
    marker::PhantomData,
    path::{Path, PathBuf},
    rc::Rc,
};
use windows::Win32::{
    Foundation::{HANDLE, HWND, POINT, RECT},
    Graphics::Gdi::{HMONITOR, MONITORINFO},
    System::Ole::{OleInitialize, OleUninitialize},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}
impl Rect {
    pub fn width(self) -> i32 {
        self.right - self.left
    }
    pub fn height(self) -> i32 {
        self.bottom - self.top
    }
}
impl From<RECT> for Rect {
    fn from(r: RECT) -> Self {
        Self {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        }
    }
}
impl From<Rect> for RECT {
    fn from(r: Rect) -> Self {
        Self {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        }
    }
}
#[derive(Debug, Clone, Copy)]
pub struct MonitorInfo {
    pub monitor_rect: Rect,
    pub work_rect: Rect,
    pub dpi: u32,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn MonitorFromPoint(point: POINT, flags: u32) -> HMONITOR;
    fn GetMonitorInfoW(monitor: HMONITOR, info: *mut MONITORINFO) -> i32;
    fn GetDpiForSystem() -> u32;
    fn EnumWindows(callback: unsafe extern "system" fn(HWND, isize) -> i32, param: isize) -> i32;
    fn IsWindowVisible(hwnd: HWND) -> i32;
    fn IsIconic(hwnd: HWND) -> i32;
    fn GetWindowRect(hwnd: HWND, rect: *mut RECT) -> i32;
    fn GetWindowLongPtrW(hwnd: HWND, index: i32) -> isize;
    fn GetWindowThreadProcessId(hwnd: HWND, pid: *mut u32) -> u32;
    fn GetClassNameW(hwnd: HWND, buffer: *mut u16, max_count: i32) -> i32;
}
#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmGetWindowAttribute(
        hwnd: HWND,
        attribute: u32,
        value: *mut std::ffi::c_void,
        size: u32,
    ) -> i32;
}
#[link(name = "wtsapi32")]
unsafe extern "system" {
    fn WTSRegisterSessionNotification(hwnd: HWND, flags: u32) -> i32;
    fn WTSUnRegisterSessionNotification(hwnd: HWND) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    pub(crate) fn CloseHandle(handle: HANDLE) -> i32;
    fn CreateMutexW(attributes: *const std::ffi::c_void, owner: i32, name: *const u16) -> HANDLE;
    fn GetLastError() -> u32;
}
#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegCreateKeyExW(
        key: isize,
        name: *const u16,
        reserved: u32,
        class: *const u16,
        options: u32,
        access: u32,
        security: *const std::ffi::c_void,
        result: *mut isize,
        disposition: *mut u32,
    ) -> u32;
    fn RegOpenKeyExW(
        key: isize,
        name: *const u16,
        options: u32,
        access: u32,
        result: *mut isize,
    ) -> u32;
    fn RegSetValueExW(
        key: isize,
        name: *const u16,
        reserved: u32,
        kind: u32,
        data: *const u8,
        len: u32,
    ) -> u32;
    fn RegQueryValueExW(
        key: isize,
        name: *const u16,
        reserved: *mut u32,
        kind: *mut u32,
        data: *mut u8,
        len: *mut u32,
    ) -> u32;
    fn RegDeleteValueW(key: isize, name: *const u16) -> u32;
    fn RegCloseKey(key: isize) -> u32;
}

pub fn primary_monitor() -> HostResult<MonitorInfo> {
    unsafe {
        let monitor = MonitorFromPoint(POINT { x: 0, y: 0 }, 1);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return Err(last_error("GetMonitorInfoW"));
        }
        Ok(MonitorInfo {
            monitor_rect: info.rcMonitor.into(),
            work_rect: info.rcWork.into(),
            dpi: GetDpiForSystem().max(96),
        })
    }
}

/// Read the Windows app theme without changing system preferences.
pub fn system_uses_dark_theme() -> bool {
    unsafe {
        let key_name = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
        let value_name = wide("AppsUseLightTheme");
        let mut key = 0isize;
        if RegOpenKeyExW(HKCU, key_name.as_ptr(), 0, 1, &mut key) != 0 {
            return false;
        }
        let mut value = 1u32;
        let mut size = std::mem::size_of_val(&value) as u32;
        let mut kind = 0;
        let status = RegQueryValueExW(
            key,
            value_name.as_ptr(),
            std::ptr::null_mut(),
            &mut kind,
            (&mut value as *mut u32).cast(),
            &mut size,
        );
        RegCloseKey(key);
        status == 0 && kind == 4 && size == 4 && value == 0
    }
}

/// The file is sampled only for faux-acrylic cards; Explorer still owns the system wallpaper.
pub fn current_system_wallpaper() -> Option<PathBuf> {
    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETDESKWALLPAPER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };
    let mut buffer = [0u16; 1024];
    unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buffer.len() as u32,
            Some(buffer.as_mut_ptr().cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .ok()?;
    }
    let length = buffer.iter().position(|v| *v == 0).unwrap_or(buffer.len());
    let path = PathBuf::from(String::from_utf16_lossy(&buffer[..length]));
    (!path.as_os_str().is_empty() && path.is_file()).then_some(path)
}

pub fn system_desktop_background_color() -> [f32; 4] {
    use windows::Win32::Graphics::Gdi::{GetSysColor, COLOR_DESKTOP};
    let rgb = unsafe { GetSysColor(COLOR_DESKTOP) };
    [
        (rgb & 255) as f32 / 255.,
        ((rgb >> 8) & 255) as f32 / 255.,
        ((rgb >> 16) & 255) as f32 / 255.,
        1.,
    ]
}

/// Must outlive all Shell COM objects on this thread. Deliberately !Send/!Sync.
pub struct OleApartment(PhantomData<Rc<()>>);
impl OleApartment {
    pub fn initialize() -> HostResult<Self> {
        unsafe {
            OleInitialize(None).map_err(|e| e.to_string())?;
        }
        Ok(Self(PhantomData))
    }
}
impl Drop for OleApartment {
    fn drop(&mut self) {
        unsafe { OleUninitialize() }
    }
}

pub struct SingleInstance {
    handle: HANDLE,
}
impl SingleInstance {
    /// Returns None when another process owns the same per-session name.
    pub fn acquire(name: &str) -> HostResult<Option<Self>> {
        let name = wide(
            if name.starts_with("Local\\") || name.starts_with("Global\\") {
                name.to_owned()
            } else {
                format!("Local\\{name}")
            },
        );
        unsafe {
            let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            if handle.is_invalid() {
                return Err(last_error("CreateMutexW"));
            }
            if GetLastError() == 183 {
                CloseHandle(handle);
                Ok(None)
            } else {
                Ok(Some(Self { handle }))
            }
        }
    }
}
impl Drop for SingleInstance {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.handle);
        }
    }
}

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const HKCU: isize = 0x80000001u32 as i32 as isize;
fn autostart_command(executable: &Path) -> OsString {
    let mut command = OsString::from("\"");
    command.push(executable.as_os_str());
    command.push("\" --autostart");
    command
}
pub fn set_autostart(enabled: bool) -> HostResult<()> {
    let key_name = wide(RUN_KEY);
    let name = wide("DeskWeave");
    let command = if enabled {
        Some(wide(autostart_command(
            &std::env::current_exe().map_err(|e| e.to_string())?,
        )))
    } else {
        None
    };
    let mut key = 0isize;
    unsafe {
        let status = RegCreateKeyExW(
            HKCU,
            key_name.as_ptr(),
            0,
            std::ptr::null(),
            0,
            0x0002,
            std::ptr::null(),
            &mut key,
            std::ptr::null_mut(),
        );
        if status != 0 {
            return Err(format!("打开开机启动项失败: {status}"));
        }
        let status = if let Some(command) = command {
            RegSetValueExW(
                key,
                name.as_ptr(),
                0,
                1,
                command.as_ptr().cast(),
                (command.len() * 2) as u32,
            )
        } else {
            RegDeleteValueW(key, name.as_ptr())
        };
        // Clean up the old value only after the new setting was applied.
        if status == 0 || (!enabled && status == 2) {
            let legacy_name = wide("bizhi");
            let _ = RegDeleteValueW(key, legacy_name.as_ptr());
        }
        RegCloseKey(key);
        if status == 0 || (!enabled && status == 2) {
            Ok(())
        } else {
            Err(format!("设置开机启动失败: {status}"))
        }
    }
}
pub fn autostart_enabled() -> bool {
    unsafe {
        let key_name = wide(RUN_KEY);
        let name = wide("DeskWeave");
        let mut key = 0isize;
        if RegOpenKeyExW(HKCU, key_name.as_ptr(), 0, 1, &mut key) != 0 {
            return false;
        }
        let mut bytes = 0;
        let mut kind = 0;
        let status = RegQueryValueExW(
            key,
            name.as_ptr(),
            std::ptr::null_mut(),
            &mut kind,
            std::ptr::null_mut(),
            &mut bytes,
        );
        RegCloseKey(key);
        status == 0 && kind == 1 && bytes > 2
    }
}

/// Broadcast ID generated by Explorer after rebuilding the taskbar.
pub fn taskbar_created_message() -> u32 {
    use windows::{core::w, Win32::UI::WindowsAndMessaging::RegisterWindowMessageW};
    unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }
}

pub(crate) fn hwnd_valid(hwnd: HWND) -> bool {
    unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(hwnd)).as_bool() }
}

pub const WM_WTSSESSION_CHANGE_MSG: u32 = 0x02B1;
pub const WTS_SESSION_LOCK_EVENT: usize = 7;
pub const WTS_SESSION_UNLOCK_EVENT: usize = 8;

pub fn register_session_notification(hwnd: HWND) -> bool {
    // NOTIFY_FOR_THIS_SESSION = 0.
    unsafe { WTSRegisterSessionNotification(hwnd, 0) != 0 }
}

pub fn unregister_session_notification(hwnd: HWND) {
    unsafe {
        let _ = WTSUnRegisterSessionNotification(hwnd);
    }
}

fn covers_desktop(target: Rect, window: RECT) -> bool {
    let area = i64::from(target.width().max(0)) * i64::from(target.height().max(0));
    let width = (window.right.min(target.right) - window.left.max(target.left)).max(0);
    let height = (window.bottom.min(target.bottom) - window.top.max(target.top)).max(0);
    area > 0 && i64::from(width) * i64::from(height) * 100 >= area * 95
}

/// Inspect visible windows without changing focus, Z-order or Shell state.
/// `target` should be the main monitor's work area so maximized apps count.
pub fn is_primary_desktop_occluded(target: Rect) -> bool {
    struct Probe {
        target: Rect,
        own_pid: u32,
        occluded: bool,
    }
    unsafe extern "system" fn inspect(hwnd: HWND, param: isize) -> i32 {
        unsafe {
            let probe = &mut *(param as *mut Probe);
            if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
                return 1;
            }
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == probe.own_pid || GetWindowLongPtrW(hwnd, -20) & 0x80 != 0 {
                return 1;
            }
            let mut cloaked = 0u32;
            if DwmGetWindowAttribute(hwnd, 14, (&mut cloaked as *mut u32).cast(), 4) == 0
                && cloaked != 0
            {
                return 1;
            }
            let mut class = [0u16; 128];
            let len = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
            if len > 0
                && matches!(
                    String::from_utf16_lossy(&class[..len as usize]).as_str(),
                    "Progman"
                        | "WorkerW"
                        | "Shell_TrayWnd"
                        | "Shell_SecondaryTrayWnd"
                        | "Windows.UI.Core.CoreWindow"
                )
            {
                return 1;
            }
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect) != 0 && covers_desktop(probe.target, rect) {
                probe.occluded = true;
                return 0;
            }
            1
        }
    }
    let mut probe = Probe {
        target,
        own_pid: std::process::id(),
        occluded: false,
    };
    unsafe {
        EnumWindows(inspect, (&mut probe as *mut Probe) as isize);
    }
    probe.occluded
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn occlusion_requires_coverage_of_the_target_monitor() {
        let target = Rect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        assert!(covers_desktop(
            target,
            RECT {
                left: -8,
                top: -8,
                right: 1928,
                bottom: 1048
            }
        ));
        assert!(!covers_desktop(
            target,
            RECT {
                left: 1920,
                top: 0,
                right: 3840,
                bottom: 1080
            }
        ));
        assert!(!covers_desktop(
            target,
            RECT {
                left: 0,
                top: 0,
                right: 960,
                bottom: 1040
            }
        ));
        assert!(!covers_desktop(Rect::default(), RECT::default()));
    }
    #[test]
    fn login_command_quotes_space_and_chinese_paths_and_starts_silently() {
        for executable in [
            r"C:\Program Files\DeskWeave\DeskWeave.exe",
            r"C:\软件\日历 壁纸\DeskWeave.exe",
            r"C:\DeskWeave.exe",
        ] {
            assert_eq!(
                autostart_command(Path::new(executable)),
                OsString::from(format!("\"{executable}\" --autostart"))
            );
        }
    }
}
