use crate::{last_error, recovery::DesktopTakeover, system::hwnd_valid, wide, HostResult, Rect};
use std::path::Path;
use windows::Win32::{
    Foundation::{HWND, POINT},
    UI::WindowsAndMessaging::HWND_BOTTOM,
};

#[link(name = "user32")]
unsafe extern "system" {
    fn FindWindowW(class: *const u16, title: *const u16) -> HWND;
    fn FindWindowExW(parent: HWND, after: HWND, class: *const u16, title: *const u16) -> HWND;
    fn EnumWindows(callback: unsafe extern "system" fn(HWND, isize) -> i32, param: isize) -> i32;
    fn GetParent(hwnd: HWND) -> HWND;
    fn GetWindowLongPtrW(hwnd: HWND, index: i32) -> isize;
    fn SetWindowLongPtrW(hwnd: HWND, index: i32, value: isize) -> isize;
    fn SetParent(hwnd: HWND, parent: HWND) -> HWND;
    fn SetWindowPos(
        hwnd: HWND,
        after: HWND,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        flags: u32,
    ) -> i32;
    fn IsWindowVisible(hwnd: HWND) -> i32;
    fn RedrawWindow(
        hwnd: HWND,
        rect: *const std::ffi::c_void,
        region: *const std::ffi::c_void,
        flags: u32,
    ) -> i32;
    fn MapWindowPoints(from: HWND, to: HWND, points: *mut POINT, count: u32) -> i32;
    fn SendMessageTimeoutW(
        hwnd: HWND,
        msg: u32,
        wp: usize,
        lp: isize,
        flags: u32,
        timeout: u32,
        result: *mut usize,
    ) -> isize;
    fn GetWindowDpiAwarenessContext(hwnd: HWND) -> isize;
    fn SetThreadDpiAwarenessContext(context: isize) -> isize;
    fn AreDpiAwarenessContextsEqual(a: isize, b: isize) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetLastError(error: u32);
    fn GetLastError() -> u32;
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmFlush() -> i32;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentKind {
    Wallpaper,
    DefViewChild,
    DesktopSibling,
}
#[derive(Debug, Clone, Copy)]
pub struct Attachment {
    pub window: HWND,
    pub parent: HWND,
    pub screen_rect: Rect,
    pub kind: AttachmentKind,
}

#[derive(Debug)]
pub struct DesktopHost {
    pub progman: HWND,
    pub def_view: HWND,
    pub wallpaper_host: HWND,
    background_is_progman: bool,
    interactive: Vec<Attachment>,
}

fn null_hwnd() -> HWND {
    HWND::default()
}
unsafe fn child(parent: HWND, class: &str) -> HWND {
    let class = wide(class);
    unsafe { FindWindowExW(parent, null_hwnd(), class.as_ptr(), std::ptr::null()) }
}
unsafe extern "system" fn find_defview(window: HWND, param: isize) -> i32 {
    let found = unsafe { child(window, "SHELLDLL_DefView") };
    if found.0.is_null() {
        1
    } else {
        unsafe {
            *(param as *mut HWND) = found;
        }
        0
    }
}

impl DesktopHost {
    /// The only undocumented operation is confined here and is timeout bounded.
    pub fn discover() -> HostResult<Self> {
        unsafe {
            let class = wide("Progman");
            let progman = FindWindowW(class.as_ptr(), std::ptr::null());
            if !hwnd_valid(progman) {
                return Err("未发现 Explorer 桌面 Progman，请检查资源管理器是否正在运行".into());
            }
            let _ = SendMessageTimeoutW(progman, 0x052c, 0, 0, 2, 500, std::ptr::null_mut());
            let mut def_view = child(progman, "SHELLDLL_DefView");
            if def_view.0.is_null() {
                EnumWindows(find_defview, &mut def_view as *mut HWND as isize);
            }
            if !hwnd_valid(def_view) {
                return Err("未发现可用的 SHELLDLL_DefView；保留原生桌面图标".into());
            }
            let def_parent = GetParent(def_view);
            let worker_name = wide("WorkerW");
            let traditional = FindWindowExW(
                null_hwnd(),
                def_parent,
                worker_name.as_ptr(),
                std::ptr::null(),
            );
            let (wallpaper_host, background_is_progman) =
                if hwnd_valid(traditional) && def_parent != progman {
                    (traditional, false)
                } else {
                    let raised = child(progman, "WorkerW");
                    if hwnd_valid(raised) {
                        (progman, true)
                    } else if hwnd_valid(traditional) {
                        (traditional, false)
                    } else {
                        (progman, true)
                    }
                };
            Ok(Self {
                progman,
                def_view,
                wallpaper_host,
                background_is_progman,
                interactive: Vec::new(),
            })
        }
    }

    /// Create desktop child HWNDs inside this closure, before SetParent. Normal
    /// settings/memo top-level windows should retain their own PerMonitorV2 DPI.
    pub fn with_dpi_context<T>(&self, callback: impl FnOnce() -> T) -> T {
        struct Reset(isize);
        impl Drop for Reset {
            fn drop(&mut self) {
                unsafe {
                    if self.0 != 0 {
                        SetThreadDpiAwarenessContext(self.0);
                    }
                }
            }
        }
        let previous =
            unsafe { SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(self.def_view)) };
        let _reset = Reset(previous);
        callback()
    }

    fn attach(
        window: HWND,
        parent: HWND,
        rect: Rect,
        kind: AttachmentKind,
        bottom: bool,
    ) -> HostResult<Attachment> {
        if !hwnd_valid(window) || !hwnd_valid(parent) {
            return Err("桌面宿主或应用窗口已失效".into());
        }
        if rect.width() <= 0 || rect.height() <= 0 {
            return Err("桌面窗口尺寸必须为正数".into());
        }
        unsafe {
            if AreDpiAwarenessContextsEqual(
                GetWindowDpiAwarenessContext(window),
                GetWindowDpiAwarenessContext(parent),
            ) == 0
            {
                return Err("桌面窗口与 Explorer DPI 上下文不同；请在 DesktopHost::with_dpi_context 内重新创建该窗口".into());
            }
            let previous_style = GetWindowLongPtrW(window, -16);
            SetWindowLongPtrW(
                window,
                -16,
                (previous_style & !(0x80000000u32 as isize)) | 0x40000000,
            );
            SetLastError(0);
            let previous_parent = SetParent(window, parent);
            if previous_parent.0.is_null() && GetLastError() != 0 {
                SetWindowLongPtrW(window, -16, previous_style);
                return Err(last_error("SetParent"));
            }
            let mut origin = POINT {
                x: rect.left,
                y: rect.top,
            };
            MapWindowPoints(null_hwnd(), parent, &mut origin, 1);
            let after = if bottom { HWND_BOTTOM } else { null_hwnd() };
            if SetWindowPos(
                window,
                after,
                origin.x,
                origin.y,
                rect.width(),
                rect.height(),
                0x0010 | 0x0020 | 0x0040,
            ) == 0
            {
                SetParent(window, previous_parent);
                SetWindowLongPtrW(window, -16, previous_style);
                return Err(last_error("SetWindowPos"));
            }
            if IsWindowVisible(window) == 0 {
                return Err("桌面宿主挂载后窗口不可见".into());
            }
            Ok(Attachment {
                window,
                parent,
                screen_rect: rect,
                kind,
            })
        }
    }

    pub fn attach_background(&mut self, window: HWND, rect: Rect) -> HostResult<Attachment> {
        let attachment = Self::attach(
            window,
            self.wallpaper_host,
            rect,
            AttachmentKind::Wallpaper,
            self.background_is_progman,
        )?;
        if self.background_is_progman {
            unsafe {
                if GetParent(self.def_view) != self.wallpaper_host {
                    return Err("未验证的新式壁纸宿主层级，拒绝覆盖原生桌面".into());
                }
                // Raised Desktop puts the system wallpaper WorkerW under
                // Progman too. HWND_BOTTOM would put our image *under* that
                // opaque wallpaper; insert immediately behind DefView instead.
                if SetWindowPos(window, self.def_view, 0, 0, 0, 0, 0x0001 | 0x0002 | 0x0010) == 0 {
                    return Err(last_error("SetWindowPos wallpaper behind DefView"));
                }
            }
        }
        Ok(attachment)
    }
    pub fn attach_interactive(&mut self, window: HWND, rect: Rect) -> HostResult<Attachment> {
        let (parent, kind) = unsafe {
            if IsWindowVisible(self.def_view) != 0 {
                (self.def_view, AttachmentKind::DefViewChild)
            } else {
                (GetParent(self.def_view), AttachmentKind::DesktopSibling)
            }
        };
        let attachment = Self::attach(window, parent, rect, kind, false)?;
        self.interactive
            .retain(|a| a.window != window && hwnd_valid(a.window));
        self.interactive.push(attachment);
        Ok(attachment)
    }
    /// Resize or move a live desktop pane without detaching it or disturbing its siblings.
    pub fn reposition_interactive(&mut self, window: HWND, screen_rect: Rect) -> HostResult<()> {
        let attachment = self
            .interactive
            .iter_mut()
            .find(|a| a.window == window)
            .ok_or_else(|| "交互窗口未挂载到桌面".to_owned())?;
        if !hwnd_valid(window) || !hwnd_valid(attachment.parent) {
            return Err("桌面宿主或应用窗口已失效".into());
        }
        if screen_rect.width() <= 0 || screen_rect.height() <= 0 {
            return Err("桌面窗口尺寸必须为正数".into());
        }
        unsafe {
            let mut origin = POINT {
                x: screen_rect.left,
                y: screen_rect.top,
            };
            MapWindowPoints(null_hwnd(), attachment.parent, &mut origin, 1);
            if SetWindowPos(
                window,
                null_hwnd(),
                origin.x,
                origin.y,
                screen_rect.width(),
                screen_rect.height(),
                0x0004 | 0x0010,
            ) == 0
            {
                return Err(last_error("SetWindowPos incremental desktop layout"));
            }
        }
        attachment.screen_rect = screen_rect;
        Ok(())
    }

    /// Forget a pane immediately before the owning application destroys its HWND.
    pub fn detach_interactive(&mut self, window: HWND) {
        self.interactive.retain(|a| a.window != window);
    }

    /// After hiding icons, re-check the actual tree rather than assuming that
    /// FWF_NOICONS preserves DefView visibility on every Explorer build.
    fn validate_after_hide(&mut self) -> HostResult<()> {
        if self.interactive.is_empty() {
            return Err("未创建交互桌面窗口，拒绝隐藏原生图标".into());
        }
        for index in 0..self.interactive.len() {
            let attachment = self.interactive[index];
            if !hwnd_valid(attachment.window) {
                return Err("隐藏图标时 Explorer 重建了桌面；原图标已恢复，请重新挂载".into());
            }
            unsafe {
                if IsWindowVisible(attachment.window) == 0 {
                    let parent = GetParent(self.def_view);
                    if !hwnd_valid(parent) || IsWindowVisible(parent) == 0 {
                        return Err("隐藏图标后没有可见的桌面交互宿主".into());
                    }
                    self.interactive[index] = Self::attach(
                        attachment.window,
                        parent,
                        attachment.screen_rect,
                        AttachmentKind::DesktopSibling,
                        false,
                    )?;
                }
            }
        }
        Ok(())
    }
    /// Remove our own child-window occlusion while Explorer clears cached pixels.
    /// The native list view's style/visibility and icon recovery transaction stay intact.
    fn refresh_desktop_surface(&self) {
        unsafe {
            let visible: Vec<_> = self
                .interactive
                .iter()
                .map(|attachment| attachment.window)
                .filter(|&hwnd| hwnd_valid(hwnd) && IsWindowVisible(hwnd) != 0)
                .collect();
            for &hwnd in &visible {
                // NOSIZE | NOMOVE | NOZORDER | NOACTIVATE | HIDEWINDOW.
                SetWindowPos(
                    hwnd,
                    null_hwnd(),
                    0,
                    0,
                    0,
                    0,
                    0x0001 | 0x0002 | 0x0004 | 0x0010 | 0x0080,
                );
            }
            let listview = child(self.def_view, "SysListView32");
            let mut refreshed = Vec::new();
            for hwnd in [
                listview,
                self.def_view,
                GetParent(self.def_view),
                self.wallpaper_host,
            ] {
                if hwnd_valid(hwnd) && !refreshed.contains(&hwnd) {
                    // INVALIDATE | ERASE | ALLCHILDREN | UPDATENOW | ERASENOW.
                    RedrawWindow(
                        hwnd,
                        std::ptr::null(),
                        std::ptr::null(),
                        0x0001 | 0x0004 | 0x0080 | 0x0100 | 0x0200,
                    );
                    refreshed.push(hwnd);
                }
            }
            let _ = DwmFlush();
            for hwnd in visible {
                if hwnd_valid(hwnd) {
                    // NOSIZE | NOMOVE | NOZORDER | NOACTIVATE | SHOWWINDOW.
                    SetWindowPos(
                        hwnd,
                        null_hwnd(),
                        0,
                        0,
                        0,
                        0,
                        0x0001 | 0x0002 | 0x0004 | 0x0010 | 0x0040,
                    );
                }
            }
        }
    }

    /// A one-shot follow-up handles Explorer's asynchronously delayed icon repaint.
    pub fn flush_desktop_icons_surface(&self) {
        if crate::desktop_icons_hidden().unwrap_or(false) {
            self.refresh_desktop_surface();
        }
    }
    pub fn take_over_icons(&mut self, recovery_path: &Path) -> HostResult<DesktopTakeover> {
        self.validate_after_hide()?;
        let mut takeover = DesktopTakeover::start(recovery_path)?;
        if let Err(error) = self.validate_after_hide() {
            let _ = takeover.restore();
            return Err(error);
        }
        self.refresh_desktop_surface();
        Ok(takeover)
    }
    /// Reuse the original recovery transaction after an Explorer/monitor/layout
    /// rebuild. Never captures the currently-hidden state as a new baseline.
    /// New interactive HWNDs must already be successfully attached to this host.
    pub fn resume_takeover(&mut self, takeover: &mut DesktopTakeover) -> HostResult<()> {
        let result = (|| -> HostResult<()> {
            self.validate_after_hide()?;
            takeover.reapply()?;
            self.validate_after_hide()
        })();
        if let Err(error) = result {
            return match takeover.restore() {
                Ok(()) => Err(format!("桌面重建失败，已恢复原生图标：{error}")),
                Err(restore) => Err(format!("桌面重建失败：{error}；恢复仍待重试：{restore}")),
            };
        }
        self.refresh_desktop_surface();
        Ok(())
    }
    pub fn attachments(&self) -> &[Attachment] {
        &self.interactive
    }
    pub fn is_alive(&self) -> bool {
        hwnd_valid(self.def_view) && self.interactive.iter().all(|a| hwnd_valid(a.window))
    }
}
