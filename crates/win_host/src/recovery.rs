use crate::{desktop_folder_view, last_error, wide, HostResult, OleApartment};
use serde::{Deserialize, Serialize};
use std::os::windows::process::CommandExt;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};
use windows::Win32::Foundation::{FILETIME, HANDLE};

const NO_ICONS: u32 = 0x1000;
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> HANDLE;
    fn GetProcessTimes(
        process: HANDLE,
        created: *mut FILETIME,
        exited: *mut FILETIME,
        kernel: *mut FILETIME,
        user: *mut FILETIME,
    ) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> HANDLE;
    fn CreateEventW(
        attributes: *const std::ffi::c_void,
        manual: i32,
        initial: i32,
        name: *const u16,
    ) -> HANDLE;
    fn OpenEventW(access: u32, inherit: i32, name: *const u16) -> HANDLE;
    fn SetEvent(event: HANDLE) -> i32;
    fn WaitForSingleObject(handle: HANDLE, timeout: u32) -> u32;
}
struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        unsafe {
            crate::system::CloseHandle(self.0);
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct RecoveryRecord {
    version: u32,
    process_id: u32,
    process_created: u64,
    original_no_icons: bool,
    transaction: String,
}

fn created_time(handle: HANDLE) -> HostResult<u64> {
    unsafe {
        let mut created = FILETIME::default();
        let mut exited = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        if GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) == 0 {
            return Err(last_error("GetProcessTimes"));
        }
        Ok(((created.dwHighDateTime as u64) << 32) | created.dwLowDateTime as u64)
    }
}
fn process_alive(record: &RecoveryRecord) -> HostResult<bool> {
    unsafe {
        let process = OpenProcess(0x100000 | 0x1000, 0, record.process_id);
        if process.is_invalid() {
            let error = std::io::Error::last_os_error();
            return if error.raw_os_error() == Some(87) {
                Ok(false)
            } else {
                Err(format!(
                    "无法确认恢复记录的进程是否仍在运行，保留其桌面状态: {error}"
                ))
            };
        }
        let handle = OwnedHandle(process);
        let same_process = created_time(handle.0)? == record.process_created;
        if !same_process {
            return Ok(false);
        }
        match WaitForSingleObject(handle.0, 0) {
            258 => Ok(true),
            0 => Ok(false),
            _ => Err(last_error("确认恢复事务进程状态")),
        }
    }
}
fn read_record(path: &Path) -> HostResult<RecoveryRecord> {
    let bytes = fs::read(path).map_err(|e| format!("读取桌面恢复记录: {e}"))?;
    let record: RecoveryRecord =
        serde_json::from_slice(&bytes).map_err(|e| format!("桌面恢复记录损坏: {e}"))?;
    if record.version != 1 {
        return Err("不支持该桌面恢复记录版本".into());
    }
    Ok(record)
}

pub fn desktop_icons_hidden() -> HostResult<bool> {
    unsafe {
        Ok(desktop_folder_view()?
            .GetCurrentFolderFlags()
            .map_err(|e| e.to_string())?
            & NO_ICONS
            != 0)
    }
}
fn set_icons_hidden(hidden: bool) -> HostResult<()> {
    unsafe {
        let view = desktop_folder_view()?;
        view.SetCurrentFolderFlags(NO_ICONS, if hidden { NO_ICONS } else { 0 })
            .map_err(|e| e.to_string())?;
        let actual = view.GetCurrentFolderFlags().map_err(|e| e.to_string())?;
        if (actual & NO_ICONS != 0) != hidden {
            return Err("Explorer 未应用桌面图标可见性设置".into());
        }
        Ok(())
    }
}

fn restore_record(path: &Path, force: bool, transaction: Option<&str>) -> HostResult<bool> {
    restore_record_using(path, force, transaction, set_icons_hidden)
}

fn restore_record_using(
    path: &Path,
    force: bool,
    transaction: Option<&str>,
    apply_flag: impl FnOnce(bool) -> HostResult<()>,
) -> HostResult<bool> {
    if !path.exists() {
        return Ok(false);
    }
    let record = read_record(path)?;
    if transaction.is_some_and(|id| id != record.transaction) {
        return Ok(false);
    }
    if !force && process_alive(&record)? {
        return Err("桌面仍由正在运行的 DeskWeave 进程管理，拒绝恢复其他活动会话".into());
    }
    apply_flag(record.original_no_icons)?;
    fs::remove_file(path).map_err(|e| format!("图标已恢复，但未能清除恢复记录: {e}"))?;
    Ok(true)
}

/// Call after the normal single-instance lock and OleApartment initialization.
/// An active session is never overwritten. A stale record must be restored first.
pub fn recover_pending_desktop(path: &Path) -> HostResult<bool> {
    restore_record(path, false, None)
}

pub struct DesktopTakeover {
    recovery_path: PathBuf,
    transaction: String,
    restored: bool,
    guard: Child,
}
impl DesktopTakeover {
    pub(crate) fn start(path: &Path) -> HostResult<Self> {
        let path = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map_err(|e| e.to_string())?
                .join(path)
        };
        recover_pending_desktop(&path)?;
        let original_no_icons = desktop_icons_hidden()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let transaction = format!(
            "{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let record = RecoveryRecord {
            version: 1,
            process_id: std::process::id(),
            process_created: created_time(unsafe { GetCurrentProcess() })?,
            original_no_icons,
            transaction: transaction.clone(),
        };
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|e| format!("创建桌面恢复记录: {e}"))?;
        let written = (|| -> HostResult<()> {
            file.write_all(&serde_json::to_vec_pretty(&record).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            file.sync_all().map_err(|e| e.to_string())
        })();
        drop(file);
        if let Err(error) = written {
            // No icon flag has been changed yet, so a partial preparation
            // record must not prevent the next launch from trying again.
            let _ = fs::remove_file(&path);
            return Err(error);
        }
        let guard = match start_guard(&path, &record) {
            Ok(guard) => guard,
            Err(error) => {
                let _ = fs::remove_file(&path);
                return Err(error);
            }
        };
        let mut session = Self {
            recovery_path: path,
            transaction,
            restored: false,
            guard,
        };
        if let Err(error) = set_icons_hidden(true) {
            let _ = session.restore();
            return Err(error);
        }
        Ok(session)
    }
    pub fn restore(&mut self) -> HostResult<()> {
        if !self.restored {
            restore_record(&self.recovery_path, true, Some(&self.transaction))?;
            self.restored = true;
            // The durable record has been cleared: this guard no longer owns
            // any restoration work and can be stopped without touching Shell.
            if self.guard.try_wait().ok().flatten().is_none() && self.guard.kill().is_ok() {
                let _ = self.guard.wait();
            }
        }
        Ok(())
    }
    pub fn recovery_path(&self) -> &Path {
        &self.recovery_path
    }
    /// Whether this lease has already returned native icons to their initial
    /// state. A restored lease cannot be resumed; start a fresh transaction.
    pub fn is_active(&self) -> bool {
        !self.restored
    }
    pub(crate) fn reapply(&mut self) -> HostResult<()> {
        if self.restored {
            return Err("桌面接管已结束，不能复用已经恢复的事务".into());
        }
        if self.guard.try_wait().map_err(|e| e.to_string())?.is_some() {
            return Err("桌面恢复守护进程已退出，拒绝继续隐藏原生图标".into());
        }
        let record = read_record(&self.recovery_path)?;
        if record.transaction != self.transaction
            || record.process_id != std::process::id()
            || record.process_created != created_time(unsafe { GetCurrentProcess() })?
        {
            return Err("桌面恢复事务已更换，拒绝覆盖其他会话状态".into());
        }
        set_icons_hidden(true)
    }
}
impl Drop for DesktopTakeover {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

fn start_guard(path: &Path, record: &RecoveryRecord) -> HostResult<Child> {
    let name = format!("Local\\DeskWeave-guard-ready-{}", record.transaction);
    let event_name = wide(&name);
    let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, event_name.as_ptr()) };
    if event.is_invalid() {
        return Err(last_error("CreateEventW"));
    }
    let event = OwnedHandle(event);
    let mut guard = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
        .arg("--guard")
        .arg("--parent-pid")
        .arg(record.process_id.to_string())
        .arg("--parent-created")
        .arg(record.process_created.to_string())
        .arg("--guard-ready")
        .arg(&name)
        .arg("--recovery-file")
        .arg(path)
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("启动桌面恢复守护失败，未隐藏原图标: {e}"))?;
    if unsafe { WaitForSingleObject(event.0, 5000) } != 0 {
        // The flag has not been changed yet; terminate a child that failed its
        // readiness handshake rather than leaving a useless hidden waiter.
        let _ = guard.kill();
        let _ = guard.wait();
        return Err("恢复守护未在 5 秒内就绪，未隐藏原图标".into());
    }
    if guard.try_wait().map_err(|e| e.to_string())?.is_some() {
        return Err("恢复守护握手后意外退出，未隐藏原图标".into());
    }
    Ok(guard)
}

fn arg_value(arguments: &[std::ffi::OsString], key: &str) -> Option<std::ffi::OsString> {
    arguments
        .windows(2)
        .find(|p| p[0] == key)
        .map(|p| p[1].clone())
}
fn default_recovery_path() -> HostResult<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|root| root.join("DeskWeave").join("desktop-recovery.json"))
        .ok_or_else(|| "找不到 LOCALAPPDATA，无法确定桌面恢复记录目录".into())
}

/// Run before creating the regular UI / acquiring the normal instance mutex.
/// Returns Some(exit_code) only for the internal guard or recovery command.
pub fn handle_maintenance_args() -> Option<i32> {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let guard = arguments.iter().any(|a| a == "--guard");
    let restore = arguments.iter().any(|a| a == "--restore-desktop");
    if !guard && !restore {
        return None;
    }
    let path = match arg_value(&arguments, "--recovery-file").map(PathBuf::from) {
        Some(path) => path,
        None => match default_recovery_path() {
            Ok(path) if restore && !path.exists() => {
                let legacy = std::env::var_os("LOCALAPPDATA").map(|root| {
                    PathBuf::from(root)
                        .join("bizhi")
                        .join("desktop-recovery.json")
                });
                legacy.filter(|old| old.exists()).unwrap_or(path)
            }
            Ok(path) => path,
            Err(_) => return Some(1),
        },
    };
    let result = if guard {
        run_guard(&arguments, &path)
    } else {
        OleApartment::initialize()
            .and_then(|_apartment| restore_record(&path, false, None).map(|_| ()))
    };
    Some(if result.is_ok() { 0 } else { 1 })
}

fn run_guard(arguments: &[std::ffi::OsString], path: &Path) -> HostResult<()> {
    let record = read_record(path)?;
    let pid = arg_value(arguments, "--parent-pid")
        .and_then(|x| x.to_str().and_then(|x| x.parse::<u32>().ok()))
        .ok_or("guard 缺少父进程 ID")?;
    let creation = arg_value(arguments, "--parent-created")
        .and_then(|x| x.to_str().and_then(|x| x.parse::<u64>().ok()))
        .ok_or("guard 缺少父进程时间")?;
    if pid != record.process_id || creation != record.process_created {
        return Err("guard 恢复事务与父进程不匹配".into());
    }
    let process = unsafe { OpenProcess(0x100000 | 0x1000, 0, pid) };
    if process.is_invalid() {
        return Err(last_error("guard OpenProcess"));
    }
    let process = OwnedHandle(process);
    if created_time(process.0)? != creation {
        return Err("guard 检测到进程 ID 被复用".into());
    }
    let name = arg_value(arguments, "--guard-ready").ok_or("guard 缺少就绪事件")?;
    let event = unsafe { OpenEventW(2, 0, wide(name).as_ptr()) };
    if event.is_invalid() {
        return Err(last_error("guard OpenEventW"));
    }
    let event = OwnedHandle(event);
    if unsafe { SetEvent(event.0) } == 0 {
        return Err(last_error("guard SetEvent"));
    }
    // Kernel wait has zero polling wakeups while the UI process is alive.
    if unsafe { WaitForSingleObject(process.0, u32::MAX) } != 0 {
        return Err(last_error("guard wait"));
    }
    let _apartment = OleApartment::initialize()?;
    let mut last_error = None;
    for _ in 0..15 {
        match restore_record(path, true, Some(&record.transaction)) {
            Ok(_) => return Ok(()),
            Err(error) => last_error = Some(error),
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    Err(last_error.unwrap_or_else(|| "桌面恢复失败，保留恢复记录以便下次启动重试".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    struct TestRecord(PathBuf);
    impl Drop for TestRecord {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    fn marker(original_no_icons: bool) -> TestRecord {
        let path = std::env::temp_dir().join(format!(
            "deskweave-recovery-test-{}-{}.json",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let record = RecoveryRecord {
            version: 1,
            process_id: std::process::id(),
            process_created: created_time(unsafe { GetCurrentProcess() }).unwrap(),
            original_no_icons,
            transaction: "test-transaction".into(),
        };
        fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
        TestRecord(path)
    }
    // All restoration tests inject a fake flag writer: these tests never call
    // Shell COM, hide icons, create desktop HWNDs, or change the real wallpaper.
    #[test]
    fn restores_the_original_hidden_state_and_clears_only_on_success() {
        for original in [false, true] {
            let marker = marker(original);
            let mut applied = None;
            assert_eq!(
                restore_record_using(&marker.0, true, Some("test-transaction"), |flag| {
                    applied = Some(flag);
                    Ok(())
                }),
                Ok(true)
            );
            assert_eq!(applied, Some(original));
            assert!(!marker.0.exists());
        }
    }
    #[test]
    fn unsuccessful_restoration_keeps_the_recovery_record() {
        let marker = marker(false);
        assert!(restore_record_using(
            &marker.0,
            true,
            None,
            |_| Err("Explorer unavailable".into())
        )
        .is_err());
        assert!(marker.0.exists());
    }
    #[test]
    fn does_not_restore_an_active_or_foreign_session() {
        let marker = marker(false);
        assert!(restore_record_using(&marker.0, false, None, |_| panic!(
            "active session must not be changed"
        ))
        .is_err());
        assert_eq!(
            restore_record_using(&marker.0, true, Some("other-transaction"), |_| panic!(
                "foreign transaction must not be changed"
            )),
            Ok(false)
        );
        assert!(marker.0.exists());
    }
    #[test]
    fn corrupt_or_unknown_records_never_change_icons() {
        let marker = marker(false);
        fs::write(&marker.0, b"invalid json").unwrap();
        assert!(restore_record_using(&marker.0, true, None, |_| panic!(
            "corrupt record must not change icons"
        ))
        .is_err());
        let record = RecoveryRecord {
            version: 99,
            process_id: 0,
            process_created: 0,
            original_no_icons: false,
            transaction: "future".into(),
        };
        fs::write(&marker.0, serde_json::to_vec(&record).unwrap()).unwrap();
        assert!(restore_record_using(&marker.0, true, None, |_| panic!(
            "unknown version must not change icons"
        ))
        .is_err());
    }
}
