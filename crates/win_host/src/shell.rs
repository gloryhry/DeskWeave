use crate::{wide, HostResult};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
};
use windows::{
    core::{Interface, PCSTR, PCWSTR, PWSTR},
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, SIZE, WPARAM},
        Graphics::Gdi::{CreateBitmap, DeleteObject, GetObjectW, BITMAP, HBITMAP},
        Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES,
        System::{
            Com::{CoCreateInstance, CoTaskMemFree, IServiceProvider, CLSCTX_LOCAL_SERVER},
            Variant::VARIANT,
        },
        UI::{
            Controls::{IImageList, ILD_NORMAL},
            Shell::*,
            WindowsAndMessaging::{
                CreateIconIndirect, DestroyIcon, HICON, ICONINFO, SW_SHOWNORMAL,
            },
        },
    },
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellItem {
    pub parsing_name: String,
    pub display_name: String,
    pub file_path: Option<PathBuf>,
}

pub(crate) fn desktop_folder_view() -> HostResult<IFolderView2> {
    unsafe {
        let shell: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)
            .map_err(|e| e.to_string())?;
        let location = VARIANT::from(CSIDL_DESKTOP as i32);
        let root = VARIANT::default();
        let mut hwnd = 0;
        let dispatch = shell
            .FindWindowSW(&location, &root, SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH)
            .map_err(|e| e.to_string())?;
        let provider: IServiceProvider = dispatch.cast().map_err(|e| e.to_string())?;
        let browser: IShellBrowser = provider
            .QueryService(&SID_STopLevelBrowser)
            .map_err(|e| e.to_string())?;
        browser
            .QueryActiveShellView()
            .and_then(|v| v.cast())
            .map_err(|e| e.to_string())
    }
}

struct Pidl(*mut Common::ITEMIDLIST);
impl Drop for Pidl {
    fn drop(&mut self) {
        unsafe {
            if !self.0.is_null() {
                CoTaskMemFree(Some(self.0.cast()));
            }
        }
    }
}
fn pwstr_owned(value: PWSTR) -> String {
    unsafe {
        let result = value.to_string().unwrap_or_default();
        CoTaskMemFree(Some(value.0.cast()));
        result
    }
}
unsafe fn item_from_pidl(pidl: *const Common::ITEMIDLIST) -> HostResult<ShellItem> {
    let item: IShellItem = unsafe { SHCreateItemFromIDList(pidl) }.map_err(|e| e.to_string())?;
    let parsing_name = pwstr_owned(
        unsafe { item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING) }.map_err(|e| e.to_string())?,
    );
    let display_name = pwstr_owned(
        unsafe { item.GetDisplayName(SIGDN_NORMALDISPLAY) }.map_err(|e| e.to_string())?,
    );
    let file_path = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }
        .ok()
        .map(pwstr_owned)
        .map(PathBuf::from);
    Ok(ShellItem {
        parsing_name,
        display_name,
        file_path,
    })
}
fn parse_pidl(name: &str) -> HostResult<Pidl> {
    unsafe {
        let name = wide(name);
        let mut pidl = std::ptr::null_mut();
        SHParseDisplayName(PCWSTR(name.as_ptr()), None, &mut pidl, 0, None)
            .map_err(|e| e.to_string())?;
        Ok(Pidl(pidl))
    }
}
pub fn shell_item_from_path(path: &Path) -> HostResult<ShellItem> {
    let pidl = parse_pidl(&path.to_string_lossy())?;
    unsafe { item_from_pidl(pidl.0) }
}
pub fn shell_item_from_parsing_name(name: &str) -> HostResult<ShellItem> {
    let pidl = parse_pidl(name)?;
    unsafe { item_from_pidl(pidl.0) }
}

/// Enumerates the Shell desktop namespace, including virtual objects such as
/// Recycle Bin and This PC. The original files and their positions are untouched.
pub fn enumerate_desktop_items() -> HostResult<Vec<ShellItem>> {
    unsafe {
        let desktop = SHGetDesktopFolder().map_err(|e| e.to_string())?;
        let mut enumerator = None;
        desktop
            .EnumObjects(
                HWND::default(),
                (SHCONTF_FOLDERS.0 | SHCONTF_NONFOLDERS.0) as u32,
                &mut enumerator,
            )
            .ok()
            .map_err(|e| e.to_string())?;
        let Some(enumerator) = enumerator else {
            return Ok(Vec::new());
        };
        let mut result = Vec::new();
        loop {
            let mut ids = [std::ptr::null_mut()];
            let mut fetched = 0;
            let status = enumerator.Next(&mut ids, Some(&mut fetched));
            if status.is_err() {
                return Err(status.to_string());
            }
            if fetched == 0 {
                break;
            }
            let id = Pidl(ids[0]);
            if let Ok(item) = item_from_pidl(id.0) {
                result.push(item);
            }
        }
        result.sort_by(|a, b| {
            a.display_name
                .to_lowercase()
                .cmp(&b.display_name.to_lowercase())
        });
        result.dedup_by(|a, b| a.parsing_name == b.parsing_name);
        Ok(result)
    }
}

pub fn shell_open(item: &ShellItem) -> HostResult<()> {
    unsafe {
        let pidl = parse_pidl(&item.parsing_name)?;
        let info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_IDLIST,
            lpIDList: pidl.0.cast(),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        let mut info = info;
        ShellExecuteExW(&mut info).map_err(|e| e.to_string())
    }
}

pub struct OwnedIcon(pub HICON);
impl OwnedIcon {
    pub fn handle(&self) -> HICON {
        self.0
    }
}
impl Drop for OwnedIcon {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyIcon(self.0);
        }
    }
}
struct OwnedBitmap(HBITMAP);
impl Drop for OwnedBitmap {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteObject(self.0.into());
            }
        }
    }
}

/// Consumes the Shell bitmap; CreateIconIndirect copies its color and mask data.
fn hbitmap_to_icon(bitmap: HBITMAP) -> Option<OwnedIcon> {
    let bitmap = OwnedBitmap(bitmap);
    if bitmap.0.is_invalid() {
        return None;
    }
    unsafe {
        let mut dimensions = BITMAP::default();
        if GetObjectW(
            bitmap.0.into(),
            std::mem::size_of::<BITMAP>() as i32,
            Some((&mut dimensions as *mut BITMAP).cast()),
        ) == 0
            || dimensions.bmWidth <= 0
            || dimensions.bmHeight <= 0
        {
            return None;
        }
        let mask = OwnedBitmap(CreateBitmap(
            dimensions.bmWidth,
            dimensions.bmHeight,
            1,
            1,
            None,
        ));
        if mask.0.is_invalid() {
            return None;
        }
        let info = ICONINFO {
            fIcon: true.into(),
            hbmMask: mask.0,
            hbmColor: bitmap.0,
            ..Default::default()
        };
        CreateIconIndirect(&info).ok().map(OwnedIcon)
    }
}

fn shell_item_icon(pidl: *const Common::ITEMIDLIST, size: u32) -> Option<OwnedIcon> {
    unsafe {
        let factory: IShellItemImageFactory = SHCreateItemFromIDList(pidl).ok()?;
        let side = size.clamp(16, 256) as i32;
        let bitmap = factory
            .GetImage(
                SIZE { cx: side, cy: side },
                SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
            )
            .ok()?;
        hbitmap_to_icon(bitmap)
    }
}

pub fn shell_icon(item: &ShellItem, size: u32) -> HostResult<OwnedIcon> {
    unsafe {
        let pidl = parse_pidl(&item.parsing_name)?;
        // Ask the Shell for the requested size instead of scaling a jumbo canvas
        // that may contain a tiny legacy icon and a distant shortcut overlay.
        if let Some(icon) = shell_item_icon(pidl.0.cast(), size) {
            return Ok(icon);
        }
        let mut info = SHFILEINFOW::default();
        let result = SHGetFileInfoW(
            PCWSTR(pidl.0.cast()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut info),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_PIDL | SHGFI_SYSICONINDEX,
        );
        if result != 0 {
            let list: windows::core::Result<IImageList> = SHGetImageList(if size > 48 {
                4
            } else if size > 32 {
                2
            } else if size <= 16 {
                1
            } else {
                0
            });
            if let Ok(icon) = list.and_then(|list| list.GetIcon(info.iIcon, ILD_NORMAL.0)) {
                return Ok(OwnedIcon(icon));
            }
        }
        let mut info = SHFILEINFOW::default();
        let flags = SHGFI_PIDL
            | SHGFI_ICON
            | if size <= 16 {
                SHGFI_SMALLICON
            } else {
                SHGFI_LARGEICON
            };
        if SHGetFileInfoW(
            PCWSTR(pidl.0.cast()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut info),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            flags,
        ) == 0
        {
            return Err("Shell 无法提取该对象的图标".into());
        }
        Ok(OwnedIcon(info.hIcon))
    }
}

thread_local! {static ACTIVE_MENU:RefCell<Option<IContextMenu3>>=const{RefCell::new(None)};}
/// Forward WM_INITMENUPOPUP/WM_DRAWITEM/WM_MEASUREITEM/WM_MENUCHAR from the
/// owner wndproc so third-party Shell extension submenus and owner-draw work.
pub fn forward_shell_menu_message(message: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    if ![0x117, 0x2b, 0x2c, 0x120].contains(&message) {
        return None;
    }
    ACTIVE_MENU.with(|slot| {
        slot.borrow().as_ref().and_then(|menu| {
            let mut result = LRESULT(0);
            unsafe { menu.HandleMenuMsg2(message, wp, lp, Some(&mut result)) }
                .ok()
                .map(|_| result)
        })
    })
}

pub fn shell_context_menu(owner: HWND, items: &[ShellItem], x: i32, y: i32) -> HostResult<()> {
    use windows::Win32::UI::WindowsAndMessaging::{
        CreatePopupMenu, DestroyMenu, TrackPopupMenu, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    };
    if items.is_empty() {
        return Ok(());
    }
    unsafe {
        let pidls = items
            .iter()
            .map(|item| parse_pidl(&item.parsing_name))
            .collect::<HostResult<Vec<_>>>()?;
        let ptrs = pidls.iter().map(|p| p.0 as *const _).collect::<Vec<_>>();
        let array = SHCreateShellItemArrayFromIDLists(&ptrs).map_err(|e| e.to_string())?;
        let menu: IContextMenu = array
            .BindToHandler(None, &BHID_SFUIObject)
            .map_err(|e| e.to_string())?;
        let popup = CreatePopupMenu().map_err(|e| e.to_string())?;
        let populated = menu.QueryContextMenu(popup, 0, 1, 0x7fff, CMF_NORMAL);
        if let Err(error) = populated.ok() {
            let _ = DestroyMenu(popup);
            return Err(error.to_string());
        }
        ACTIVE_MENU.with(|slot| *slot.borrow_mut() = menu.cast().ok());
        let selected = TrackPopupMenu(
            popup,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            x,
            y,
            Some(0),
            owner,
            None,
        )
        .0 as u32;
        ACTIVE_MENU.with(|slot| *slot.borrow_mut() = None);
        let _ = DestroyMenu(popup);
        if selected > 0 {
            let invoke = CMINVOKECOMMANDINFO {
                cbSize: std::mem::size_of::<CMINVOKECOMMANDINFO>() as u32,
                hwnd: owner,
                lpVerb: PCSTR((selected - 1) as usize as *const u8),
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            menu.InvokeCommand(&invoke).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

/// Explorer's file operation UI handles conflict choices and undo. No custom
/// recursive copy/move/delete implementation is used.
pub fn shell_transfer_files(
    owner: HWND,
    sources: &[PathBuf],
    destination: &Path,
    move_files: bool,
) -> HostResult<()> {
    use windows::Win32::System::Com::CLSCTX_INPROC_SERVER;
    unsafe {
        let operation: IFileOperation =
            CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| e.to_string())?;
        operation.SetOwnerWindow(owner).map_err(|e| e.to_string())?;
        operation
            .SetOperationFlags(FILEOPERATION_FLAGS(0x40 | 0x00080000))
            .map_err(|e| e.to_string())?;
        let destination_name = wide(destination.as_os_str());
        let target: IShellItem =
            SHCreateItemFromParsingName(PCWSTR(destination_name.as_ptr()), None)
                .map_err(|e| e.to_string())?;
        for source in sources {
            let name = wide(source.as_os_str());
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None)
                .map_err(|e| e.to_string())?;
            if move_files {
                operation
                    .MoveItem(&item, &target, PCWSTR::null(), None)
                    .map_err(|e| e.to_string())?;
            } else {
                operation
                    .CopyItem(&item, &target, PCWSTR::null(), None)
                    .map_err(|e| e.to_string())?;
            }
        }
        operation.PerformOperations().map_err(|e| e.to_string())?;
        if operation
            .GetAnyOperationsAborted()
            .map_err(|e| e.to_string())?
            .as_bool()
        {
            return Err("文件操作已取消".into());
        }
        Ok(())
    }
}

/// Starts a native Shell drag loop. Files are only moved/copied if the actual
/// destination accepts the operation; references and virtual Shell items work.
pub fn shell_drag_items(owner: HWND, items: &[ShellItem]) -> HostResult<()> {
    use windows::Win32::System::{
        Com::IDataObject,
        Ole::{DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE},
    };
    if items.is_empty() {
        return Ok(());
    }
    unsafe {
        let pidls = items
            .iter()
            .map(|item| parse_pidl(&item.parsing_name))
            .collect::<HostResult<Vec<_>>>()?;
        let ptrs = pidls.iter().map(|p| p.0 as *const _).collect::<Vec<_>>();
        let array = SHCreateShellItemArrayFromIDLists(&ptrs).map_err(|e| e.to_string())?;
        let data: IDataObject = array
            .BindToHandler(None, &BHID_DataObject)
            .map_err(|e| e.to_string())?;
        SHDoDragDrop(
            Some(owner),
            &data,
            None,
            DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK,
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::{
        Graphics::Gdi::{CreateDIBSection, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS},
        UI::WindowsAndMessaging::GetIconInfo,
    };

    #[test]
    fn shell_bitmap_conversion_preserves_icon_dimensions() -> windows::core::Result<()> {
        unsafe {
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: 64,
                    biHeight: -64,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            assert!(!bits.is_null());
            for pixel in std::slice::from_raw_parts_mut(bits.cast::<u8>(), 64 * 64 * 4)
                .as_chunks_mut::<4>()
                .0
            {
                pixel.copy_from_slice(&[32, 96, 192, 255]);
            }
            let icon = hbitmap_to_icon(bitmap).expect("convert Shell color bitmap into icon");
            assert!(!icon.handle().is_invalid());
            let mut icon_info = ICONINFO::default();
            GetIconInfo(icon.handle(), &mut icon_info)?;
            let color = OwnedBitmap(icon_info.hbmColor);
            let _mask = OwnedBitmap(icon_info.hbmMask);
            let mut dimensions = BITMAP::default();
            assert_ne!(
                GetObjectW(
                    color.0.into(),
                    std::mem::size_of::<BITMAP>() as i32,
                    Some((&mut dimensions as *mut BITMAP).cast()),
                ),
                0
            );
            assert_eq!((dimensions.bmWidth, dimensions.bmHeight), (64, 64));
        }
        Ok(())
    }
}
