use std::{cell::RefCell, collections::HashMap, path::PathBuf};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::Com::*,
        UI::{
            Controls::{Dialogs::*, *},
            Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent},
            Shell::{Common::COMDLG_FILTERSPEC, *},
            WindowsAndMessaging::*,
        },
    },
    core::*,
};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
pub fn app_icon() -> HICON {
    unsafe {
        let module = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).ok();
        // MAKEINTRESOURCEW(1): Win32 treats this value as a resource ID, never a pointer to dereference.
        LoadIconW(
            module.map(Into::into),
            PCWSTR(std::ptr::without_provenance(1)),
        )
        .or_else(|_| LoadIconW(None, IDI_APPLICATION))
        .unwrap_or_default()
    }
}
pub fn error_box(s: &str) {
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(s),
            w!("DeskWeave"),
            MB_OK | MB_ICONERROR,
        );
    }
}
pub fn text(hwnd: HWND) -> String {
    unsafe {
        let mut b = vec![0u16; GetWindowTextLengthW(hwnd) as usize + 1];
        let n = GetWindowTextW(hwnd, &mut b);
        String::from_utf16_lossy(&b[..n as usize])
    }
}
pub fn set_text(hwnd: HWND, s: &str) {
    unsafe {
        let _ = SetWindowTextW(hwnd, &HSTRING::from(s));
    }
}
pub fn client(hwnd: HWND) -> RECT {
    unsafe {
        let mut r = RECT::default();
        let _ = GetClientRect(hwnd, &mut r);
        r
    }
}
pub fn xy(l: LPARAM) -> (f32, f32) {
    (
        (l.0 as u16 as i16) as f32,
        ((l.0 >> 16) as u16 as i16) as f32,
    )
}

struct CachedUiFont {
    handle: HFONT,
    owned: bool,
}

impl Drop for CachedUiFont {
    fn drop(&mut self) {
        if self.owned {
            unsafe {
                let _ = DeleteObject(self.handle.into());
            }
        }
    }
}

thread_local! {
    // HWND controls borrow their font, so retain it until the UI thread exits,
    // after application shutdown has destroyed the windows that use it.
    static UI_FONTS: RefCell<HashMap<i32, CachedUiFont>> = RefCell::new(HashMap::new());
}

/// Returns a shared 14-DIP Microsoft YaHei UI font. `dpi` is the DPI scale
/// factor (1.0 at 96 DPI), matching the native control coordinate convention.
/// The caller must not delete this borrowed handle.
pub fn ui_font(dpi: f32) -> HFONT {
    ui_font_sized(dpi, 14.0)
}

/// Return a cached UI font at the requested DIP size. The handle is borrowed.
pub fn ui_font_sized(dpi: f32, size_dip: f32) -> HFONT {
    let scale = if dpi.is_finite() && dpi > 0.0 {
        dpi
    } else {
        1.0
    };
    let size_dip = if size_dip.is_finite() && size_dip > 0.0 {
        size_dip
    } else {
        14.0
    };
    let pixel_height = (size_dip * scale).round().clamp(1.0, 4096.0) as i32;
    UI_FONTS.with(|fonts| {
        fonts
            .borrow_mut()
            .entry(pixel_height)
            .or_insert_with(|| {
                let mut description = LOGFONTW {
                    lfHeight: -pixel_height,
                    lfWeight: FW_NORMAL.0 as i32,
                    lfCharSet: DEFAULT_CHARSET,
                    lfQuality: CLEARTYPE_QUALITY,
                    ..LOGFONTW::default()
                };
                for (destination, code_unit) in description
                    .lfFaceName
                    .iter_mut()
                    .zip("Microsoft YaHei UI".encode_utf16())
                {
                    *destination = code_unit;
                }
                let handle = unsafe { CreateFontIndirectW(&description) };
                if handle.is_invalid() {
                    CachedUiFont {
                        handle: HFONT(unsafe { GetStockObject(DEFAULT_GUI_FONT) }.0),
                        owned: false,
                    }
                } else {
                    CachedUiFont {
                        handle,
                        owned: true,
                    }
                }
            })
            .handle
    })
}

pub fn control(
    parent: HWND,
    class: PCWSTR,
    label: &str,
    style: WINDOW_STYLE,
    id: u32,
    r: (i32, i32, i32, i32),
    dpi: f32,
) -> HWND {
    unsafe {
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            &HSTRING::from(label),
            WS_CHILD | WS_VISIBLE | style,
            (r.0 as f32 * dpi) as i32,
            (r.1 as f32 * dpi) as i32,
            (r.2 as f32 * dpi) as i32,
            (r.3 as f32 * dpi) as i32,
            Some(parent),
            Some(HMENU(id as usize as *mut _)),
            None,
            None,
        )
        .unwrap_or_default();
        SendMessageW(
            hwnd,
            WM_SETFONT,
            Some(WPARAM(ui_font(dpi).0 as usize)),
            Some(LPARAM(1)),
        );
        hwnd
    }
}
pub fn pick_file(owner: HWND, folder: bool) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        if folder {
            dialog
                .SetOptions(dialog.GetOptions().ok()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)
                .ok()?;
        } else {
            dialog
                .SetOptions(dialog.GetOptions().ok()? | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST)
                .ok()?;
        }
        dialog.Show(Some(owner)).ok()?;
        let item = dialog.GetResult().ok()?;
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let value = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as _));
        value.map(PathBuf::from)
    }
}

/// Select a local video with the Windows file dialog. The caller imports a copy.
pub fn pick_video_file(owner: HWND) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        dialog
            .SetOptions(dialog.GetOptions().ok()? | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST)
            .ok()?;
        dialog.SetTitle(w!("选择动态壁纸视频")).ok()?;
        dialog
            .SetFileTypes(&[
                COMDLG_FILTERSPEC {
                    pszName: w!("视频文件"),
                    pszSpec: w!("*.mp4;*.mov;*.mkv;*.webm;*.m4v;*.avi"),
                },
                COMDLG_FILTERSPEC {
                    pszName: w!("所有文件"),
                    pszSpec: w!("*.*"),
                },
            ])
            .ok()?;
        dialog.Show(Some(owner)).ok()?;
        let item = dialog.GetResult().ok()?;
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let value = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as _));
        value.map(PathBuf::from)
    }
}

/// A native edit surface that fits inside the custom-drawn input border.
pub fn borderless_edit(
    parent: HWND,
    text: &str,
    id: u32,
    r: (i32, i32, i32, i32),
    multiline: bool,
    dpi: f32,
    size_dip: f32,
) -> HWND {
    if multiline {
        return borderless_multiline_edit(parent, text, id, r, true, dpi, size_dip);
    }
    borderless_edit_impl(parent, text, id, r, false, false, dpi, size_dip)
}

/// A wrapping native edit with optional vertical scrolling chrome. Short,
/// autosizing inputs use `vscroll = false` instead of a permanent scrollbar.
pub fn borderless_multiline_edit(
    parent: HWND,
    text: &str,
    id: u32,
    r: (i32, i32, i32, i32),
    vscroll: bool,
    dpi: f32,
    size_dip: f32,
) -> HWND {
    borderless_edit_impl(parent, text, id, r, true, vscroll, dpi, size_dip)
}

#[allow(clippy::too_many_arguments)]
fn borderless_edit_impl(
    parent: HWND,
    text: &str,
    id: u32,
    r: (i32, i32, i32, i32),
    multiline: bool,
    vscroll: bool,
    dpi: f32,
    size_dip: f32,
) -> HWND {
    let edit_style = if multiline {
        ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN
    } else {
        ES_AUTOHSCROLL
    };
    let hwnd = control(
        parent,
        w!("EDIT"),
        text,
        WS_TABSTOP
            | WINDOW_STYLE(edit_style as u32)
            | if vscroll { WS_VSCROLL } else { WINDOW_STYLE(0) },
        id,
        r,
        dpi,
    );
    if hwnd.is_invalid() {
        return hwnd;
    }
    unsafe {
        SendMessageW(
            hwnd,
            WM_SETFONT,
            Some(WPARAM(ui_font_sized(dpi, size_dip).0 as usize)),
            Some(LPARAM(1)),
        );
        // EC_LEFTMARGIN | EC_RIGHTMARGIN. The parent paints input padding.
        SendMessageW(hwnd, EM_SETMARGINS, Some(WPARAM(3)), Some(LPARAM(0)));
    }
    hwnd
}

/// Measure the native EDIT's wrapped lines with its actual GDI font metrics.
pub fn measure_edit_content_height(hwnd: HWND, dpi: f32) -> f32 {
    if hwnd.is_invalid() {
        return 0.0;
    }
    let scale = if dpi.is_finite() && dpi > 0.0 {
        dpi
    } else {
        1.0
    };
    unsafe {
        let lines = (SendMessageW(hwnd, EM_GETLINECOUNT, None, None).0 as i32).max(1);
        let mut line_height = 18.0;
        let dc = GetDC(Some(hwnd));
        if !dc.is_invalid() {
            let font = HFONT(SendMessageW(hwnd, WM_GETFONT, None, None).0 as *mut _);
            let previous = if font.is_invalid() {
                HGDIOBJ::default()
            } else {
                SelectObject(dc, font.into())
            };
            let mut metrics = TEXTMETRICW::default();
            if GetTextMetricsW(dc, &mut metrics).as_bool() {
                line_height = ((metrics.tmHeight + metrics.tmExternalLeading).max(1) as f32
                    / scale)
                    .max(14.0);
            }
            if !previous.is_invalid() {
                SelectObject(dc, previous);
            }
            ReleaseDC(Some(hwnd), dc);
        }
        (lines as f32 * line_height).ceil() + 2.0
    }
}

/// Restore the first line after an autosizing EDIT has enough room for its text.
pub fn sync_edit_scroll_top(hwnd: HWND) {
    unsafe {
        let first = SendMessageW(hwnd, EM_GETFIRSTVISIBLELINE, None, None).0;
        if first > 0 {
            SendMessageW(hwnd, EM_LINESCROLL, Some(WPARAM(0)), Some(LPARAM(-first)));
        }
    }
}

pub fn set_edit_vscroll(hwnd: HWND, visible: bool) {
    unsafe {
        let _ = ShowScrollBar(hwnd, SB_VERT, visible);
    }
}

pub fn set_edit_cue(hwnd: HWND, cue: &str) {
    let cue = wide(cue);
    unsafe {
        SendMessageW(
            hwnd,
            EM_SETCUEBANNER,
            Some(WPARAM(1)),
            Some(LPARAM(cue.as_ptr() as isize)),
        );
    }
}

thread_local! {
    static CUSTOM_COLORS: RefCell<[COLORREF; 16]> = const { RefCell::new([
        COLORREF(0x00464AFC), COLORREF(0x000E89FF), COLORREF(0x0020D6F4), COLORREF(0x0068BF4D),
        COLORREF(0x00A19D02), COLORREF(0x00DF7C0A), COLORREF(0x00C74FA7), COLORREF(0x00CDBFB9),
        COLORREF(0x00FFFFFF), COLORREF(0x00FFFFFF), COLORREF(0x00FFFFFF), COLORREF(0x00FFFFFF),
        COLORREF(0x00FFFFFF), COLORREF(0x00FFFFFF), COLORREF(0x00FFFFFF), COLORREF(0x00FFFFFF),
    ]) };
}

/// Show the standard system color chooser and return a normalized #RRGGBB.
pub fn pick_color(owner: HWND, initial_hex: &str) -> Option<String> {
    let initial = crate::theme::hex(initial_hex);
    let byte = |value: f32| (value * 255.0).round() as u32;
    let initial_rgb = byte(initial[0]) | (byte(initial[1]) << 8) | (byte(initial[2]) << 16);
    // Copy the palette so a modal message loop never holds a RefCell borrow.
    let mut custom = CUSTOM_COLORS.with(|colors| *colors.borrow());
    let mut dialog = CHOOSECOLORW {
        lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: owner,
        rgbResult: COLORREF(initial_rgb),
        lpCustColors: custom.as_mut_ptr(),
        Flags: CC_RGBINIT | CC_FULLOPEN,
        ..Default::default()
    };
    let selected = unsafe { ChooseColorW(&mut dialog) }.as_bool();
    CUSTOM_COLORS.with(|colors| *colors.borrow_mut() = custom);
    selected.then(|| {
        let rgb = dialog.rgbResult.0;
        format!(
            "#{:02X}{:02X}{:02X}",
            rgb & 255,
            (rgb >> 8) & 255,
            (rgb >> 16) & 255
        )
    })
}

pub fn set_window_dark_titlebar(hwnd: HWND, dark: bool) {
    let dark = BOOL::from(dark);
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark as *const BOOL).cast(),
            std::mem::size_of::<BOOL>() as u32,
        );
    }
}

pub fn set_window_rounded_corners(hwnd: HWND, rounded: bool) {
    let preference = if rounded {
        DWMWCP_ROUND
    } else {
        DWMWCP_DONOTROUND
    };
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&preference as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
            std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
    }
}

pub fn track_mouse_leave(hwnd: HWND) {
    let mut tracking = TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    unsafe {
        let _ = TrackMouseEvent(&mut tracking);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorKind {
    #[default]
    Arrow,
    Hand,
    SizeWE,
    SizeNS,
    SizeNWSE,
    SizeNESW,
    Move,
}

pub fn set_cursor_kind(kind: CursorKind) {
    let resource = match kind {
        CursorKind::Arrow => IDC_ARROW,
        CursorKind::Hand => IDC_HAND,
        CursorKind::SizeWE => IDC_SIZEWE,
        CursorKind::SizeNS => IDC_SIZENS,
        CursorKind::SizeNWSE => IDC_SIZENWSE,
        CursorKind::SizeNESW => IDC_SIZENESW,
        CursorKind::Move => IDC_SIZEALL,
    };
    unsafe {
        if let Ok(cursor) = LoadCursorW(None, resource) {
            SetCursor(Some(cursor));
        }
    }
}
