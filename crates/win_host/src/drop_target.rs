use crate::HostResult;
use std::{
    cell::Cell,
    panic::{catch_unwind, AssertUnwindSafe},
    path::PathBuf,
};
use windows::{
    core::{implement, Ref},
    Win32::{
        Foundation::{HWND, POINTL},
        System::{
            Com::{IDataObject, FORMATETC},
            Ole::*,
            SystemServices::MODIFIERKEYS_FLAGS,
        },
        UI::Shell::{DragQueryFileW, HDROP},
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropOperation {
    Link,
    Copy,
    Move,
}
#[derive(Debug, Clone)]
pub struct FileDrop {
    pub paths: Vec<PathBuf>,
    pub screen_x: i32,
    pub screen_y: i32,
    pub operation: DropOperation,
}

fn format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP.0,
        dwAspect: 1,
        lindex: -1,
        tymed: 1,
        ..Default::default()
    }
}
fn selected_effect(keys: u32, offered: DROPEFFECT, reference_only: bool) -> DROPEFFECT {
    let desired = if reference_only || keys & 0x20 != 0 || keys & 0x0c == 0x0c {
        DROPEFFECT_LINK
    } else if keys & 0x04 != 0 {
        DROPEFFECT_MOVE
    } else {
        DROPEFFECT_COPY
    };
    if offered.0 & desired.0 != 0 {
        desired
    } else {
        DROPEFFECT_NONE
    }
}

#[implement(IDropTarget)]
struct FileDropTarget {
    reference_only: bool,
    supported: Cell<bool>,
    callback: Box<dyn Fn(FileDrop) -> bool>,
}
impl IDropTarget_Impl for FileDropTarget_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        _point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let supported = data
            .as_ref()
            .is_some_and(|data| unsafe { data.QueryGetData(&format()).is_ok() });
        self.supported.set(supported);
        if !effect.is_null() {
            unsafe {
                *effect = if supported {
                    selected_effect(keys.0, *effect, self.reference_only)
                } else {
                    DROPEFFECT_NONE
                };
            }
        }
        Ok(())
    }
    fn DragOver(
        &self,
        keys: MODIFIERKEYS_FLAGS,
        _point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        if !effect.is_null() {
            unsafe {
                *effect = if self.supported.get() {
                    selected_effect(keys.0, *effect, self.reference_only)
                } else {
                    DROPEFFECT_NONE
                };
            }
        }
        Ok(())
    }
    fn DragLeave(&self) -> windows::core::Result<()> {
        self.supported.set(false);
        Ok(())
    }
    fn Drop(
        &self,
        data: Ref<IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        if effect.is_null() {
            return Ok(());
        }
        let desired = unsafe { selected_effect(keys.0, *effect, self.reference_only) };
        unsafe {
            *effect = DROPEFFECT_NONE;
        }
        self.supported.set(false);
        if desired == DROPEFFECT_NONE {
            return Ok(());
        }
        let Some(data) = data.as_ref() else {
            return Ok(());
        };
        let mut medium = unsafe { data.GetData(&format()) }?;
        let paths = unsafe {
            let drop = HDROP(medium.u.hGlobal.0);
            let count = DragQueryFileW(drop, u32::MAX, None);
            let mut paths = Vec::with_capacity(count as usize);
            for index in 0..count {
                let length = DragQueryFileW(drop, index, None);
                let mut name = vec![0u16; length as usize + 1];
                DragQueryFileW(drop, index, Some(&mut name));
                name.truncate(length as usize);
                use std::os::windows::ffi::OsStringExt;
                paths.push(PathBuf::from(std::ffi::OsString::from_wide(&name)));
            }
            ReleaseStgMedium(&mut medium);
            paths
        };
        let operation = if desired == DROPEFFECT_LINK {
            DropOperation::Link
        } else if desired == DROPEFFECT_MOVE {
            DropOperation::Move
        } else {
            DropOperation::Copy
        };
        if !paths.is_empty()
            && catch_unwind(AssertUnwindSafe(|| {
                (self.callback)(FileDrop {
                    paths,
                    screen_x: point.x,
                    screen_y: point.y,
                    operation,
                })
            }))
            .unwrap_or(false)
        {
            unsafe {
                *effect = desired;
            }
        }
        Ok(())
    }
}

/// Keep this registration alive for the HWND lifetime. Callback returns true
/// only after accepting the drop. In particular, complete MOVE operations before
/// returning true so the source never treats queued/failed work as a success.
pub struct FileDropRegistration {
    window: HWND,
    _target: IDropTarget,
}
pub fn register_file_drop(
    window: HWND,
    reference_only: bool,
    callback: impl Fn(FileDrop) -> bool + 'static,
) -> HostResult<FileDropRegistration> {
    let target: IDropTarget = FileDropTarget {
        reference_only,
        supported: Cell::new(false),
        callback: Box::new(callback),
    }
    .into();
    unsafe { RegisterDragDrop(window, &target) }.map_err(|e| e.to_string())?;
    Ok(FileDropRegistration {
        window,
        _target: target,
    })
}
impl std::ops::Drop for FileDropRegistration {
    fn drop(&mut self) {
        unsafe {
            let _ = RevokeDragDrop(self.window);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn virtual_groups_never_request_move_and_respect_the_source() {
        let offered = DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK;
        assert_eq!(selected_effect(0x04, offered, true), DROPEFFECT_LINK);
        assert_eq!(
            selected_effect(0, DROPEFFECT_COPY | DROPEFFECT_MOVE, true),
            DROPEFFECT_NONE
        );
        assert_eq!(selected_effect(0, offered, false), DROPEFFECT_COPY);
        assert_eq!(selected_effect(0x04, offered, false), DROPEFFECT_MOVE);
        assert_eq!(selected_effect(0x08, offered, false), DROPEFFECT_COPY);
    }
}
