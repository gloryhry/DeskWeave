use crate::{wide, HostResult};
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{HWND, LPARAM, POINT, WPARAM},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
};

pub struct TrayIcon {
    data: NOTIFYICONDATAW,
}
impl TrayIcon {
    pub fn new(
        owner: HWND,
        id: u32,
        callback_message: u32,
        icon: HICON,
        tooltip: &str,
    ) -> HostResult<Self> {
        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: owner,
            uID: id,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: callback_message,
            hIcon: icon,
            ..Default::default()
        };
        let text = wide(tooltip);
        let count = (text.len().saturating_sub(1)).min(data.szTip.len() - 1);
        data.szTip[..count].copy_from_slice(&text[..count]);
        let mut result = Self { data };
        result.readd()?;
        Ok(result)
    }
    /// Explorer destroys tray registrations on restart; call after TaskbarCreated.
    pub fn readd(&mut self) -> HostResult<()> {
        unsafe {
            for attempt in 0..3 {
                if Shell_NotifyIconW(NIM_ADD, &self.data).as_bool() {
                    break;
                }
                if attempt == 2 {
                    return Err(crate::last_error("无法注册 Windows 托盘图标"));
                }
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
            self.data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            if !Shell_NotifyIconW(NIM_SETVERSION, &self.data).as_bool() {
                return Err(crate::last_error("无法设置 Windows 托盘事件版本"));
            }
        }
        Ok(())
    }
}
impl Drop for TrayIcon {
    fn drop(&mut self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data);
        }
    }
}

pub fn cursor_position() -> HostResult<(i32, i32)> {
    unsafe {
        let mut point = POINT::default();
        GetCursorPos(&mut point).map_err(|e| e.to_string())?;
        Ok((point.x, point.y))
    }
}

pub fn show_menu(owner: HWND, x: i32, y: i32, items: &[(u32, &str)]) -> HostResult<Option<u32>> {
    unsafe {
        let menu = CreatePopupMenu().map_err(|e| e.to_string())?;
        for &(id, label) in items {
            let name = wide(label);
            let added = if id == 0 {
                AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null())
            } else {
                AppendMenuW(menu, MF_STRING, id as usize, PCWSTR(name.as_ptr()))
            };
            if let Err(error) = added {
                let _ = DestroyMenu(menu);
                return Err(error.to_string());
            }
        }
        let _ = SetForegroundWindow(owner);
        let selected = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            x,
            y,
            Some(0),
            owner,
            None,
        )
        .0 as u32;
        let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        Ok(if selected == 0 { None } else { Some(selected) })
    }
}
