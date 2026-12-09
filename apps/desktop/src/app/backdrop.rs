use super::*;
use deskweave_render::video::{
    ProxyProfile, VideoFrame, VideoPlayer, VideoPlayerStats, build_low_power_proxy,
};
use std::{
    collections::VecDeque,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::Duration,
};

#[cfg(embedded_ffmpeg)]
pub(super) fn embedded_ffmpeg_pack() -> Option<&'static [u8]> {
    Some(include_bytes!(env!("DESKWEAVE_EMBEDDED_FFMPEG")))
}
#[cfg(not(embedded_ffmpeg))]
pub(super) fn embedded_ffmpeg_pack() -> Option<&'static [u8]> {
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum VideoTaskKind {
    Preset,
    Import,
    Runtime,
}

pub(super) struct VideoTask {
    pub(super) kind: VideoTaskKind,
    pub(super) preset_id: Option<String>,
    pub(super) title: String,
    pub(super) done: u64,
    pub(super) total: Option<u64>,
    pub(super) cancel: Arc<AtomicBool>,
    pub(super) request: u64,
    wallpaper_request: u64,
    playback_generation: u64,
}

impl VideoTask {
    fn cancelled(&self, wallpaper_request: u64) -> bool {
        self.cancel.load(Ordering::Relaxed) || self.wallpaper_request != wallpaper_request
    }
}

pub(super) enum VideoTaskOutput {
    Selected {
        path: PathBuf,
        preset_id: Option<String>,
        name: String,
    },
    Runtime(PathBuf),
}

#[derive(Default)]
pub(super) struct VideoState {
    pub(super) player: Option<VideoPlayer>,
    pub(super) task: Option<VideoTask>,
    pub(super) cache: VideoCacheSummary,
    pub(super) cached_ids: HashSet<String>,
    pub(super) local_cache: Vec<(PathBuf, String)>,
    pub(super) runtime_available: bool,
    pub(super) locked: bool,
    pub(super) occluded: bool,
    pub(super) session_registered: bool,
    runtime: Option<PathBuf>,
    path: Option<PathBuf>,
    proxy_cancel: Option<Arc<AtomicBool>>,
    proxy_build: Option<Arc<AtomicU8>>,
    active_playback_path: Option<PathBuf>,
    diagnostics: VideoDiagnostics,
    legacy_cleanup: Option<LegacyVideoCleanup>,
    target: Option<(u32, u32)>,
    pub(super) first_frame: bool,
    pending_start: Option<(u64, PathBuf)>,
    generation: u64,
    task_request: u64,
    name: String,
    status: String,
    pub(super) backdrop_dirty: bool,
    live_backdrop_active: bool,
    live_backdrop_updates: u64,
    live_backdrop_logged: bool,
    thumbnail_epoch: u64,
    thumbnail_hwnd: usize,
    thumbnail_loading: HashSet<String>,
    thumbnail_uploaded: HashSet<String>,
    thumbnail_prefetched: HashSet<String>,
    pub(super) thumbnail_failed: HashSet<String>,
    pub(super) thumbnail_error_logged: bool,
}

fn post_video_work(sender: &mpsc::Sender<WorkResult>, hwnd: usize, result: WorkResult) {
    if sender.send(result).is_ok() {
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WORK, WPARAM(0), LPARAM(0));
        }
    }
}

fn video_progress(
    sender: mpsc::Sender<WorkResult>,
    hwnd: usize,
    request: u64,
) -> impl FnMut(u64, Option<u64>) {
    let mut last = Instant::now()
        .checked_sub(Duration::from_secs(1))
        .unwrap_or_else(Instant::now);
    move |done, total| {
        if last.elapsed() >= Duration::from_millis(100) || total == Some(done) {
            last = Instant::now();
            post_video_work(
                &sender,
                hwnd,
                WorkResult::VideoProgress(request, done, total),
            );
        }
    }
}

fn video_effective_paused(manual: bool, locked: bool, auto: bool, occluded: bool) -> bool {
    manual || locked || (auto && occluded)
}

fn video_target_size(physical: (u32, u32), quality: VideoQualityMode) -> (u32, u32) {
    let max_edge = match quality {
        VideoQualityMode::EcoQuality | VideoQualityMode::Balanced => 1920,
        VideoQualityMode::EcoSmooth => 1280,
        VideoQualityMode::High => return physical,
    };
    if physical.0.max(physical.1) <= max_edge {
        return physical;
    }
    let factor = max_edge as f64 / physical.0.max(physical.1) as f64;
    let even = |edge: u32| ((edge as f64 * factor).round() as u32 / 2 * 2).max(2);
    (even(physical.0), even(physical.1))
}

fn video_proxy_profile(quality: VideoQualityMode) -> Option<ProxyProfile> {
    match quality {
        VideoQualityMode::EcoQuality => Some(ProxyProfile::ECO_QUALITY),
        VideoQualityMode::EcoSmooth => Some(ProxyProfile::ECO_SMOOTH),
        VideoQualityMode::Balanced | VideoQualityMode::High => None,
    }
}

const VIDEO_DIAGNOSTIC_WARMUP: Duration = Duration::from_secs(5);
const VIDEO_DIAGNOSTIC_PERIOD: Duration = Duration::from_secs(30);
const VIDEO_DIAGNOSTIC_WARNING_PERIOD: Duration = Duration::from_secs(10);
const PROXY_BUILD_RUNNING: u8 = 1;
const PROXY_BUILD_READY: u8 = 2;
const PROXY_BUILD_UNNEEDED: u8 = 3;
const PROXY_BUILD_FAILED: u8 = 4;
const PROXY_BUILD_CANCELLED: u8 = 5;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct VideoUiCounts {
    uploads: u64,
    submissions: u64,
    upload_coalesced: u64,
    texture_busy: u64,
}

impl VideoUiCounts {
    fn since(self, before: Self) -> Self {
        Self {
            uploads: self.uploads.saturating_sub(before.uploads),
            submissions: self.submissions.saturating_sub(before.submissions),
            upload_coalesced: self
                .upload_coalesced
                .saturating_sub(before.upload_coalesced),
            texture_busy: self.texture_busy.saturating_sub(before.texture_busy),
        }
    }
}

fn video_effective_target(configured: u32, stream_fps_milli: u32) -> f64 {
    if stream_fps_milli == 0 {
        configured as f64
    } else {
        (configured as f64).min(stream_fps_milli as f64 / 1000.0)
    }
}

#[derive(Clone, Copy)]
struct VideoDiagnosticWindow {
    started: Instant,
    counts: VideoUiCounts,
    stats: VideoPlayerStats,
    last_submission: Instant,
    max_gap: Duration,
}

impl VideoDiagnosticWindow {
    fn new(now: Instant, counts: VideoUiCounts, stats: VideoPlayerStats) -> Self {
        Self {
            started: now,
            counts,
            stats,
            last_submission: now,
            max_gap: Duration::ZERO,
        }
    }

    fn submitted(&mut self, now: Instant) {
        self.max_gap = self
            .max_gap
            .max(now.saturating_duration_since(self.last_submission));
        self.last_submission = now;
    }

    fn report(
        self,
        now: Instant,
        counts: VideoUiCounts,
        stats: VideoPlayerStats,
    ) -> VideoDiagnosticReport {
        VideoDiagnosticReport {
            started: self.started,
            elapsed: now.saturating_duration_since(self.started),
            counts: counts.since(self.counts),
            stats: VideoPlayerStats {
                decoded_frames: stats
                    .decoded_frames
                    .saturating_sub(self.stats.decoded_frames),
                published_frames: stats
                    .published_frames
                    .saturating_sub(self.stats.published_frames),
                busy_drops: stats.busy_drops.saturating_sub(self.stats.busy_drops),
                mailbox_replaced_frames: stats
                    .mailbox_replaced_frames
                    .saturating_sub(self.stats.mailbox_replaced_frames),
                ..stats
            },
            // Include leading/trailing silence, so a total stall still has a useful gap.
            max_gap: self
                .max_gap
                .max(now.saturating_duration_since(self.last_submission)),
        }
    }
}

struct VideoDiagnosticReport {
    started: Instant,
    elapsed: Duration,
    counts: VideoUiCounts,
    stats: VideoPlayerStats,
    max_gap: Duration,
}

impl VideoDiagnosticReport {
    fn rate(&self, count: u64) -> f64 {
        count as f64 / self.elapsed.as_secs_f64().max(f64::EPSILON)
    }

    fn low(&self, configured: u32) -> bool {
        let target = video_effective_target(configured, self.stats.stream_fps_milli);
        target > 0.0 && self.rate(self.counts.submissions) < target * 0.85
    }

    fn average_gap(&self) -> Option<Duration> {
        (self.counts.submissions > 0).then(|| self.elapsed.div_f64(self.counts.submissions as f64))
    }
}

#[derive(Default)]
struct VideoDiagnosticsDue {
    summary: Option<VideoDiagnosticReport>,
    warning: Option<VideoDiagnosticReport>,
    summary_is_warning: bool,
}

/// Two fixed-size windows, with no frame history or per-frame formatting/IO.
/// A submission is a *new* uploaded frame followed by successful BG Present+Commit;
/// foreground paints and repeated paints of an unchanged video frame never count.
#[derive(Default)]
struct VideoDiagnostics {
    counts: VideoUiCounts,
    pending_frame: bool,
    summary: Option<VideoDiagnosticWindow>,
    warning: Option<VideoDiagnosticWindow>,
    has_summary: bool,
    last_warning: Option<Instant>,
}

impl VideoDiagnostics {
    fn reset(&mut self, now: Instant, active: bool, stats: VideoPlayerStats) {
        *self = Self::default();
        if active {
            let window = VideoDiagnosticWindow::new(now, self.counts, stats);
            self.summary = Some(window);
            self.warning = Some(window);
        }
    }

    fn set_active(&mut self, now: Instant, active: bool, stats: VideoPlayerStats) {
        if self.summary.is_some() != active {
            // Both pause edges discard the window, pending marker, and warning throttle.
            self.reset(now, active, stats);
        }
    }

    fn uploaded(&mut self) {
        if self.summary.is_some() {
            self.counts.uploads = self.counts.uploads.saturating_add(1);
            if self.pending_frame {
                self.counts.upload_coalesced = self.counts.upload_coalesced.saturating_add(1);
            }
        }
        // Also retain the marker while paused for safe first-frame cache retirement.
        self.pending_frame = true;
    }

    fn texture_busy(&mut self) {
        if self.summary.is_some() {
            self.counts.texture_busy = self.counts.texture_busy.saturating_add(1);
        }
    }

    fn background_submitted(&mut self, now: Instant) -> bool {
        if !std::mem::take(&mut self.pending_frame) {
            return false;
        }
        if let Some(window) = &mut self.summary {
            self.counts.submissions = self.counts.submissions.saturating_add(1);
            window.submitted(now);
            if let Some(window) = &mut self.warning {
                window.submitted(now);
            }
        }
        true
    }

    fn poll(
        &mut self,
        now: Instant,
        stats: VideoPlayerStats,
        configured: u32,
    ) -> VideoDiagnosticsDue {
        let mut due = VideoDiagnosticsDue::default();
        let Some(summary) = self.summary else {
            return due;
        };
        let period = if self.has_summary {
            VIDEO_DIAGNOSTIC_PERIOD
        } else {
            VIDEO_DIAGNOSTIC_WARMUP
        };
        if now.saturating_duration_since(summary.started) >= period {
            due.summary = Some(summary.report(now, self.counts, stats));
            self.summary = Some(VideoDiagnosticWindow::new(now, self.counts, stats));
            self.has_summary = true;
        }
        if let Some(warning) = self.warning
            && now.saturating_duration_since(warning.started) >= VIDEO_DIAGNOSTIC_WARMUP
        {
            self.warning = Some(VideoDiagnosticWindow::new(now, self.counts, stats));
            let report = warning.report(now, self.counts, stats);
            if report.low(configured)
                && self.last_warning.is_none_or(|last| {
                    now.saturating_duration_since(last) >= VIDEO_DIAGNOSTIC_WARNING_PERIOD
                })
            {
                self.last_warning = Some(now);
                if due
                    .summary
                    .as_ref()
                    .is_some_and(|summary| summary.started == report.started)
                {
                    due.summary_is_warning = true;
                } else {
                    due.warning = Some(report);
                }
            }
        }
        due
    }
}

struct LegacyVideoCleanup {
    paths: [Option<PathBuf>; 2],
    healthy: bool,
    retry_at: Option<Instant>,
}

impl LegacyVideoCleanup {
    fn for_v2_playback(
        paths: &AppPaths,
        source: &Path,
        quality: VideoQualityMode,
        playback: &Path,
    ) -> Option<Self> {
        let current = video_optimized_cache_path(paths, source, quality)?;
        if playback != current.as_path() || playback == source {
            return None;
        }
        let legacy = legacy_video_optimized_cache_path(paths, source, quality)?;
        let pending = legacy.with_extension("mp4.pending");
        // Never broaden this targeted retirement into a cache-directory sweep.
        if [&legacy, &pending]
            .into_iter()
            .any(|path| path.as_path() == source || path.as_path() == playback)
        {
            return None;
        }
        Some(Self {
            paths: [Some(legacy), Some(pending)],
            healthy: false,
            retry_at: None,
        })
    }
}

impl App {
    /// Keep system wallpaper under Explorer's ownership while sampling it for card material.
    pub(super) fn refresh_backdrop(&mut self) -> Result<()> {
        let path = match self.config.wallpaper.source {
            WallpaperSource::System => host::current_system_wallpaper(),
            WallpaperSource::Local => self.config.wallpaper.local_image.clone(),
            WallpaperSource::Bing => self
                .store
                .get_state("bing_current_path")?
                .map(PathBuf::from),
            WallpaperSource::Video => None,
        };
        if self.config.wallpaper.source != WallpaperSource::System && self.window(BG).is_none() {
            let mr = self.monitor.monitor_rect;
            let hwnd = self.new_pane(BG, "DeskWeave 壁纸", mr, false)?;
            if let Some(host) = &mut self.host {
                self.attachments.push(hr(host.attach_background(hwnd, mr))?);
            }
            unsafe {
                if self.preview {
                    SetWindowPos(
                        hwnd,
                        Some(HWND_BOTTOM),
                        mr.left,
                        mr.top,
                        mr.width(),
                        mr.height(),
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    )?;
                } else {
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
            }
        }
        if self.config.wallpaper.source == WallpaperSource::System && !self.preview {
            if let Some(hwnd) = self.window(BG) {
                if let Some(index) = self.pane_index(hwnd) {
                    self.panes.remove(index);
                }
                self.attachments.retain(|a| a.window != hwnd);
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
            self.wallpaper = None;
        }
        if self
            .video
            .task
            .as_ref()
            .is_some_and(|task| task.wallpaper_request != self.wallpaper_request)
        {
            self.cancel_video_task();
        }
        if self.config.wallpaper.source == WallpaperSource::Video {
            self.decode_again = false;
            self.refresh_video_backdrop()?;
            return Ok(());
        }
        if self.video.player.is_some() || self.video.pending_start.is_some() {
            self.stop_video_playback();
            self.cancel_video_task();
        }
        if self.decode_running {
            self.decode_again = true;
            self.wallpaper_generation = self.wallpaper_generation.wrapping_add(1);
            self.invalidate();
            return Ok(());
        }
        let Some(path) = path.filter(|p| p.is_file()) else {
            if self.config.wallpaper.source == WallpaperSource::System {
                self.preview_background = false;
                for canvas in self
                    .panes
                    .iter_mut()
                    .filter_map(|pane| pane.canvas.as_mut())
                {
                    canvas.clear_shared_backdrop();
                }
            } else {
                self.status = "尚未找到所选壁纸，保留当前画面；请选择图片或更新 Bing".into();
            }
            self.invalidate();
            return Ok(());
        };
        self.decode_wallpaper(path);
        Ok(())
    }

    pub(super) fn decode_wallpaper(&mut self, path: PathBuf) {
        if self.decode_running {
            self.decode_again = true;
            return;
        }
        self.decode_running = true;
        self.wallpaper_generation = self.wallpaper_generation.wrapping_add(1);
        let generation = self.wallpaper_generation;
        let source = self.config.wallpaper.source;
        let width = self.monitor.monitor_rect.width() as u32;
        let height = self.monitor.monitor_rect.height() as u32;
        let sender = self.sender.clone();
        let hwnd = self.controller.0 as usize;
        std::thread::spawn(move || {
            let result = prepare_background(&path, width, height);
            let _ = sender.send(match result {
                Ok(image) => WorkResult::Prepared(generation, source, path, image),
                Err(error) => WorkResult::DecodeFailed(
                    generation,
                    source,
                    format!("壁纸解码失败，保留当前画面：{error}"),
                ),
            });
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WORK, WPARAM(0), LPARAM(0));
            }
        });
    }

    pub(super) fn apply_wallpaper(&mut self, path: PathBuf) -> Result<()> {
        match self.config.wallpaper.source {
            WallpaperSource::Local => self.config.wallpaper.local_image = Some(path.clone()),
            WallpaperSource::Bing => self
                .store
                .set_state("bing_current_path", &path.to_string_lossy())?,
            WallpaperSource::System => {}
            WallpaperSource::Video => return self.select_video(path, None),
        }
        self.wallpaper = Some(path);
        self.config.save(&self.paths)?;
        self.refresh_backdrop()
    }

    pub(super) fn accept_prepared(
        &mut self,
        generation: u64,
        source: WallpaperSource,
        path: PathBuf,
        image: PreparedImage,
    ) -> Result<()> {
        self.decode_running = false;
        let upload_result = (|| -> Result<()> {
            if generation == self.wallpaper_generation && source == self.config.wallpaper.source {
                let monitor_dips = (
                    self.monitor.monitor_rect.width() as f32 / self.dpi,
                    self.monitor.monitor_rect.height() as f32 / self.dpi,
                );
                let mode = format!("{:?}", self.config.wallpaper.scale_mode).to_lowercase();
                // Upload the single low-resolution material texture shared by all panes first.
                if let Some(canvas) = self.panes.iter_mut().find_map(|pane| pane.canvas.as_mut()) {
                    canvas.set_shared_backdrop(
                        &image,
                        monitor_dips,
                        &mode,
                        self.config.wallpaper.dim,
                    )?;
                }
                if let Some(index) = self.window(BG).and_then(|hwnd| self.pane_index(hwnd))
                    && let Some(canvas) = self.panes[index].canvas.as_mut()
                {
                    canvas.set_prepared_background(image)?;
                    self.preview_background = true;
                }
                if source != WallpaperSource::System {
                    self.wallpaper = Some(path);
                }
            }
            Ok(())
        })();
        let deferred_result = if std::mem::take(&mut self.decode_again) {
            self.refresh_backdrop()
        } else {
            Ok(())
        };
        self.invalidate();
        upload_result.and(deferred_result)
    }

    pub(super) fn start_thumbnails(&mut self) {
        if self.settings_ui.thumbnails_loading {
            return;
        }
        self.settings_ui.thumbnails_loading = true;
        let cached = self.bing.clone();
        let paths = self.paths.clone();
        let market = self.config.wallpaper.market.clone();
        let offline = self.offline || self.preview;
        let sender = self.sender.clone();
        let hwnd = self.controller.0 as usize;
        std::thread::spawn(move || {
            let mut history = cached;
            let api = SyncService::new().ok();
            if !offline
                && let Some(api) = &api
                && let Ok(latest) = api.refresh_bing_history(&paths, &market, false)
            {
                history = latest;
            }
            let mut thumbnails = Vec::new();
            for entry in history.iter().take(7) {
                let path = if offline {
                    Some(bing_thumbnail_cache_path(&paths, entry.date)).filter(|p| p.is_file())
                } else {
                    api.as_ref()
                        .and_then(|api| api.download_bing_thumbnail(&paths, entry).ok())
                };
                if let Some(path) = path
                    && let Ok(image) = prepare_background(&path, 400, 240)
                {
                    thumbnails.push((entry.date.to_string(), image));
                }
            }
            let _ = sender.send(WorkResult::Thumbnails(history, thumbnails));
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WORK, WPARAM(0), LPARAM(0));
            }
        });
    }

    pub(super) fn download_history(&mut self, image: BingImage) {
        self.stop_video_playback();
        self.cancel_video_task();
        self.wallpaper_generation = self.wallpaper_generation.wrapping_add(1);
        self.config.wallpaper.source = WallpaperSource::Bing;
        if let Err(error) = self.config.save(&self.paths) {
            self.fault(error);
            return;
        }
        self.status = format!("正在下载 {} 的壁纸…", image.date);
        let generation = self.wallpaper_request.wrapping_add(1);
        self.wallpaper_request = generation;
        let paths = self.paths.clone();
        let sender = self.sender.clone();
        let hwnd = self.controller.0 as usize;
        std::thread::spawn(move || {
            let result =
                (|| -> Result<PathBuf> { SyncService::new()?.download_bing(&paths, &image) })();
            let _ = sender.send(match result {
                Ok(path) => WorkResult::HistoryWallpaper(generation, image.date, path),
                Err(error) => WorkResult::Failed(format!("下载失败，保留当前壁纸：{error:#}")),
            });
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WORK, WPARAM(0), LPARAM(0));
            }
        });
    }
}

fn video_name_sidecar(path: &Path) -> PathBuf {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("video");
    path.with_extension(format!("{extension}.name"))
}

fn cached_local_video_name(path: &Path) -> String {
    std::fs::read_to_string(video_name_sidecar(path))
        .ok()
        .map(|name| name.trim().chars().take(256).collect::<String>())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| {
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        })
}

fn is_video_cache_file(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(is_supported_video_extension)
}

impl App {
    pub(super) fn video_name(&self) -> String {
        if !self.video.name.is_empty() {
            return self.video.name.clone();
        }
        if let Some(preset) = self
            .config
            .wallpaper
            .video_preset_id
            .as_deref()
            .and_then(find_video_preset)
        {
            return preset.display_name.clone();
        }
        self.config
            .wallpaper
            .video_path
            .as_ref()
            .map(|path| {
                self.video
                    .local_cache
                    .iter()
                    .find(|(cached, _)| cached == path)
                    .map(|(_, name)| name.clone())
                    .unwrap_or_else(|| {
                        path.file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned()
                    })
            })
            .unwrap_or_else(|| "尚未选择动态壁纸".into())
    }

    pub(super) fn video_status(&self) -> String {
        if !self.video.status.is_empty() {
            return self.video.status.clone();
        }
        let Some(player) = self.video.player.as_ref() else {
            return if self.video.runtime_available {
                "请选择预设或导入本地视频"
            } else {
                "需要安装视频解码组件"
            }
            .into();
        };
        let decoder = if player.is_hardware_decoded() {
            "GPU 硬件解码"
        } else {
            "CPU 兼容解码"
        };
        let state = if self.video.locked {
            "锁屏暂停"
        } else if self.config.wallpaper.video_paused {
            "已手动暂停"
        } else if self.config.wallpaper.video_auto_pause && self.video.occluded {
            "桌面被遮挡，自动暂停"
        } else {
            "循环播放中"
        };
        format!("{decoder} · {state}")
    }

    pub(super) fn invalidate_video_settings(&self) {
        if let Some(hwnd) = self.window(SETTINGS) {
            self.invalidate_hwnd(hwnd);
        }
    }

    pub(super) fn video_transferring(&self) -> bool {
        self.video.task.is_some()
    }

    pub(super) fn stop_video_playback(&mut self) {
        let was_live = self.video.live_backdrop_active;
        self.video.backdrop_dirty = false;
        self.video.live_backdrop_active = false;
        self.video.live_backdrop_updates = 0;
        self.video.live_backdrop_logged = false;
        for canvas in self
            .panes
            .iter_mut()
            .filter_map(|pane| pane.canvas.as_mut())
        {
            canvas.clear_live_video_backdrop();
        }
        if was_live {
            self.invalidate_frosted_panes();
        }
        if let Some(cancel) = self.video.proxy_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.video.active_playback_path = None;
        self.video.proxy_build = None;
        self.video.diagnostics = VideoDiagnostics::default();
        self.video.legacy_cleanup = None;
        self.video.generation = self.video.generation.wrapping_add(1);
        self.video.pending_start = None;
        self.video.path = None;
        self.video.target = None;
        self.video.first_frame = false;
        if let Some(mut player) = self.video.player.take() {
            player.stop();
        }
        if let Err(error) = self.sync_video_surface(false) {
            log(&self.paths, &format!("恢复壁纸分辨率失败：{error:#}"));
        }
        unsafe {
            let _ = KillTimer(Some(self.controller), VIDEO_OCCLUSION_TIMER);
            let _ = KillTimer(Some(self.controller), VIDEO_DIAGNOSTIC_TIMER);
        }
    }

    pub(super) fn select_video(&mut self, path: PathBuf, preset_id: Option<String>) -> Result<()> {
        anyhow::ensure!(path.is_file(), "所选视频不存在，请重新下载或导入");
        self.stop_video_playback();
        self.cancel_video_task();
        self.wallpaper_generation = self.wallpaper_generation.wrapping_add(1);
        self.wallpaper_request = self.wallpaper_request.wrapping_add(1);
        self.decode_again = false;
        self.config.wallpaper.source = WallpaperSource::Video;
        self.config.wallpaper.video_path = Some(path.clone());
        self.config.wallpaper.video_preset_id = preset_id.clone();
        self.video.name = preset_id
            .as_deref()
            .and_then(find_video_preset)
            .map(|preset| preset.display_name.clone())
            .or_else(|| {
                self.video
                    .local_cache
                    .iter()
                    .find(|(cached, _)| *cached == path)
                    .map(|(_, name)| name.clone())
            })
            .unwrap_or_else(|| cached_local_video_name(&path));
        self.video.status = "正在打开动态壁纸…".into();
        self.wallpaper = Some(path);
        self.config.save(&self.paths)?;
        self.refresh_video_cache();
        self.refresh_backdrop()?;
        self.invalidate_video_settings();
        Ok(())
    }

    fn video_max_fps(&self) -> u32 {
        match self.config.wallpaper.video_quality {
            VideoQualityMode::EcoQuality => 10,
            VideoQualityMode::EcoSmooth => 20,
            VideoQualityMode::Balanced => 30,
            VideoQualityMode::High => 60,
        }
    }

    fn sync_video_diagnostic_timer(&self) {
        unsafe {
            let _ = KillTimer(Some(self.controller), VIDEO_DIAGNOSTIC_TIMER);
            if self
                .video
                .player
                .as_ref()
                .is_some_and(|player| !player.is_paused())
            {
                SetTimer(Some(self.controller), VIDEO_DIAGNOSTIC_TIMER, 1_000, None);
            }
        }
    }

    fn reset_video_diagnostics(&mut self) {
        let (active, stats) = self
            .video
            .player
            .as_ref()
            .map_or((false, VideoPlayerStats::default()), |player| {
                (!player.is_paused(), player.stats())
            });
        self.video.diagnostics.reset(Instant::now(), active, stats);
        self.sync_video_diagnostic_timer();
    }

    fn video_proxy_build_status(&self) -> &'static str {
        if video_proxy_profile(self.config.wallpaper.video_quality).is_none() {
            return "不适用";
        }
        match self
            .video
            .proxy_build
            .as_ref()
            .map(|state| state.load(Ordering::Relaxed))
        {
            Some(PROXY_BUILD_RUNNING) => "生成中",
            Some(PROXY_BUILD_READY) => "已完成",
            Some(PROXY_BUILD_UNNEEDED) => "无需生成",
            Some(PROXY_BUILD_FAILED) => "生成失败",
            Some(PROXY_BUILD_CANCELLED) => "已取消",
            _ if self.video.active_playback_path != self.video.path => "已有v2缓存",
            _ => "未启动",
        }
    }

    fn log_video_diagnostic(&self, report: &VideoDiagnosticReport, warning: bool) {
        let configured = self.video_max_fps();
        let stream = if report.stats.stream_fps_milli == 0 {
            "未知".to_owned()
        } else {
            format!("{:.3}fps", report.stats.stream_fps_milli as f64 / 1000.0)
        };
        let average = report.average_gap().map_or_else(
            || "无提交".to_owned(),
            |gap| format!("{:.1}ms", gap.as_secs_f64() * 1000.0),
        );
        let decoder = if self
            .video
            .player
            .as_ref()
            .is_some_and(VideoPlayer::is_hardware_decoded)
        {
            "D3D11VA"
        } else {
            "CPU"
        };
        let playback = if self.video.active_playback_path == self.video.path {
            "原片"
        } else {
            "节能缓存"
        };
        let level = if warning {
            "低提交率警告"
        } else {
            "统计"
        };
        let (width, height) = self.video.target.unwrap_or_default();
        log(
            &self.paths,
            &format!(
                "动态壁纸诊断[{level}]：模式={:?} 配置目标={configured}Hz 流={stream} 有效目标={:.3}Hz 提交={:.2}Hz 解码={:.2}Hz 发布={:.2}Hz 接收上传={:.2}Hz 窗口={:.1}s 提交数={} 上传数={} 提交间隔均值={average} 最大={:.1}ms 解码忙丢帧={} 邮箱替换={} 上传合并={} 纹理忙={} 解码器={decoder} 播放={playback} 目标画幅={width}x{height} 节能缓存生成={} 时间滤镜={} 滤镜回退={} （提交仅指新视频帧的BG Present+Commit成功，非显示扫描帧率）",
                self.config.wallpaper.video_quality,
                video_effective_target(configured, report.stats.stream_fps_milli),
                report.rate(report.counts.submissions),
                report.rate(report.stats.decoded_frames),
                report.rate(report.stats.published_frames),
                report.rate(report.counts.uploads),
                report.elapsed.as_secs_f64(),
                report.counts.submissions,
                report.counts.uploads,
                report.max_gap.as_secs_f64() * 1000.0,
                report.stats.busy_drops,
                report.stats.mailbox_replaced_frames,
                report.counts.upload_coalesced,
                report.counts.texture_busy,
                self.video_proxy_build_status(),
                report.stats.temporal_filter_active,
                report.stats.temporal_filter_fell_back,
            ),
        );
    }

    /// WM_TIMER kills controller timers before dispatch, so always re-arm here.
    /// This timer performs no invalidation, rendering, or UI status updates.
    pub(super) fn video_diagnostics_tick(&mut self) {
        let now = Instant::now();
        let Some(player) = self.video.player.as_ref() else {
            self.video.diagnostics = VideoDiagnostics::default();
            return;
        };
        let active = !player.is_paused();
        let stats = player.stats();
        self.video.diagnostics.set_active(now, active, stats);
        if active {
            let configured = self.video_max_fps();
            let due = self.video.diagnostics.poll(now, stats, configured);
            if let Some(report) = due.summary {
                self.log_video_diagnostic(&report, due.summary_is_warning);
            }
            if let Some(report) = due.warning {
                self.log_video_diagnostic(&report, true);
            }
            self.try_retire_legacy_video_cache(now);
        }
        self.sync_video_diagnostic_timer();
    }

    /// Only call after a successful BG draw and Canvas::end (Present+Commit).
    pub(super) fn video_background_submitted(&mut self) {
        if !self.video.diagnostics.pending_frame {
            return;
        }
        let now = Instant::now();
        if self.video.diagnostics.background_submitted(now) {
            if let Some(cleanup) = &mut self.video.legacy_cleanup {
                cleanup.healthy = true;
            }
            self.try_retire_legacy_video_cache(now);
        }
    }

    fn try_retire_legacy_video_cache(&mut self, now: Instant) {
        let Some(mut cleanup) = self.video.legacy_cleanup.take() else {
            return;
        };
        if !cleanup.healthy || cleanup.retry_at.is_some_and(|retry| now < retry) {
            self.video.legacy_cleanup = Some(cleanup);
            return;
        }
        let mut removed = 0;
        let mut failure = None;
        for candidate in &mut cleanup.paths {
            let Some(path) = candidate.as_ref() else {
                continue;
            };
            match std::fs::remove_file(path) {
                Ok(()) => {
                    removed += 1;
                    *candidate = None;
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => *candidate = None,
                Err(error) => failure = Some(format!("{}：{error}", path.display())),
            }
        }
        if removed > 0 {
            log(
                &self.paths,
                &format!(
                    "v2动态壁纸帧已成功提交，已清理{removed}个对应v1缓存/临时文件（原片保留）"
                ),
            );
            self.refresh_video_cache();
        }
        if let Some(error) = failure {
            // Retry/log at most once every 30s, never once per video frame.
            cleanup.retry_at = Some(now + VIDEO_DIAGNOSTIC_PERIOD);
            log(
                &self.paths,
                &format!("旧版动态壁纸缓存清理暂缓（30秒后重试）：{error}"),
            );
            self.video.legacy_cleanup = Some(cleanup);
        }
    }

    fn video_target(&self) -> Option<(u32, u32)> {
        self.window(BG).map(|hwnd| {
            let rect = client(hwnd);
            video_target_size(
                (rect.right.max(1) as u32, rect.bottom.max(1) as u32),
                self.config.wallpaper.video_quality,
            )
        })
    }

    fn sync_video_surface(&mut self, video_active: bool) -> Result<()> {
        let Some(index) = self.window(BG).and_then(|hwnd| self.pane_index(hwnd)) else {
            return Ok(());
        };
        let rect = client(self.panes[index].hwnd);
        let physical = (rect.right.max(1) as u32, rect.bottom.max(1) as u32);
        let target = if video_active {
            video_target_size(physical, self.config.wallpaper.video_quality)
        } else {
            physical
        };
        if let Some(canvas) = self.panes[index].canvas.as_mut() {
            canvas.resize(target.0, target.1)?;
            canvas.set_present_scale(
                target.0 as f32 / physical.0 as f32,
                target.1 as f32 / physical.1 as f32,
            )?;
        }
        Ok(())
    }

    pub(super) fn refresh_video_backdrop(&mut self) -> Result<()> {
        let Some(path) = self
            .config
            .wallpaper
            .video_path
            .clone()
            .filter(|path| path.is_file())
        else {
            self.video.status = "尚未找到动态视频，保留当前画面；请下载预设或导入本地视频".into();
            self.invalidate_video_settings();
            return Ok(());
        };
        let Some(target) = self.video_target() else {
            return Ok(());
        };
        if self.video.player.is_some()
            && self.video.path.as_ref() == Some(&path)
            && self.video.target == Some(target)
        {
            if self.video.first_frame {
                self.video.backdrop_dirty = true;
                self.invalidate_frosted_panes();
            }
            self.refresh_video_pause();
            if let Some(hwnd) = self.window(BG) {
                self.invalidate_hwnd(hwnd);
            }
            return Ok(());
        }
        if self.video.player.is_some()
            || self
                .video
                .pending_start
                .as_ref()
                .is_some_and(|(_, pending)| *pending != path)
        {
            self.stop_video_playback();
        }
        self.wallpaper_generation = self.wallpaper_generation.wrapping_add(1);
        self.decode_again = false;
        let generation = self.video.generation;
        self.video.pending_start = Some((generation, path.clone()));
        self.wallpaper = Some(path.clone());
        if self.video.name.is_empty() {
            self.video.name = self
                .config
                .wallpaper
                .video_preset_id
                .as_deref()
                .and_then(find_video_preset)
                .map(|preset| preset.display_name.clone())
                .unwrap_or_else(|| cached_local_video_name(&path));
        }
        if let Some(runtime) = self
            .video
            .runtime
            .clone()
            .filter(|runtime| has_required_ffmpeg_dlls(runtime))
            .or_else(|| find_existing_ffmpeg_runtime(&self.paths))
        {
            self.video.runtime_available = true;
            self.video.runtime = Some(runtime.clone());
            return self.start_video_player(runtime, path, generation);
        }
        if self.video.task.is_some() {
            return Ok(());
        }
        if embedded_ffmpeg_pack().is_none() {
            self.video.runtime_available = false;
            self.video.status = "缺少解码组件，请点击“下载解码组件”；当前画面保持不变".into();
            self.invalidate_video_settings();
            return Ok(());
        }
        let (request, cancel) =
            self.begin_video_task(VideoTaskKind::Runtime, None, "正在准备内置解码组件…".into())?;
        let paths = self.paths.clone();
        let sender = self.sender.clone();
        let hwnd = self.controller.0 as usize;
        std::thread::spawn(move || {
            let result = (|| -> Result<VideoTaskOutput> {
                anyhow::ensure!(!cancel.load(Ordering::Relaxed), "已取消");
                let runtime = resolve_ffmpeg_runtime(&paths, embedded_ffmpeg_pack())?
                    .context("未找到视频解码组件")?;
                Ok(VideoTaskOutput::Runtime(runtime))
            })()
            .map_err(|error| format!("{error:#}"));
            post_video_work(
                &sender,
                hwnd,
                WorkResult::VideoTaskFinished(request, result),
            );
        });
        Ok(())
    }

    fn start_video_player(
        &mut self,
        runtime: PathBuf,
        path: PathBuf,
        generation: u64,
    ) -> Result<()> {
        if self.config.wallpaper.source != WallpaperSource::Video
            || generation != self.video.generation
            || self.config.wallpaper.video_path.as_ref() != Some(&path)
        {
            return Ok(());
        }
        self.sync_video_surface(true)?;
        let Some(target) = self.video_target() else {
            return Ok(());
        };
        let Some(index) = self.window(BG).and_then(|hwnd| self.pane_index(hwnd)) else {
            return Ok(());
        };
        let Some(canvas) = self.panes[index].canvas.as_ref() else {
            return Ok(());
        };
        let adapter = canvas.d3d_adapter_luid()?;
        let profile = video_proxy_profile(self.config.wallpaper.video_quality);
        let optimized =
            video_optimized_cache_path(&self.paths, &path, self.config.wallpaper.video_quality);
        let cached = optimized.as_ref().is_some_and(|proxy| {
            std::fs::metadata(proxy).is_ok_and(|meta| meta.is_file() && meta.len() > 0)
        });
        let playback_path = if cached {
            optimized.clone().expect("cached proxy exists")
        } else {
            path.clone()
        };
        self.video.occluded = self.config.wallpaper.video_auto_pause
            && !self.preview
            && host::is_primary_desktop_occluded(self.monitor.work_rect);
        let paused = video_effective_paused(
            self.config.wallpaper.video_paused,
            self.video.locked,
            self.config.wallpaper.video_auto_pause,
            self.video.occluded,
        );
        let hwnd = self.controller.0 as usize;
        match VideoPlayer::start(
            runtime.clone(),
            playback_path.clone(),
            cached.then(|| path.clone()),
            adapter,
            target,
            self.video_max_fps(),
            paused,
            move || unsafe {
                let _ = PostMessageW(
                    Some(HWND(hwnd as *mut _)),
                    VIDEO_FRAME,
                    WPARAM(generation as usize),
                    LPARAM(0),
                );
            },
        ) {
            Ok(player) => {
                self.video.player = Some(player);
                self.video.pending_start = None;
                self.video.path = Some(path.clone());
                self.video.legacy_cleanup = LegacyVideoCleanup::for_v2_playback(
                    &self.paths,
                    &path,
                    self.config.wallpaper.video_quality,
                    &playback_path,
                );
                self.video.active_playback_path = Some(playback_path);
                self.video.proxy_build = None;
                self.video.target = Some(target);
                self.video.first_frame = false;
                self.video.backdrop_dirty = false;
                self.video.live_backdrop_updates = 0;
                self.video.live_backdrop_logged = false;
                self.video.status = "正在解码首帧…".into();
                if !cached && let (Some(profile), Some(optimized)) = (profile, optimized) {
                    let cancel = Arc::new(AtomicBool::new(false));
                    self.video.proxy_cancel = Some(cancel.clone());
                    let build_state = Arc::new(AtomicU8::new(PROXY_BUILD_RUNNING));
                    self.video.proxy_build = Some(build_state.clone());
                    let sender = self.sender.clone();
                    let paths = self.paths.clone();
                    std::thread::spawn(move || {
                        match build_low_power_proxy(
                            &runtime, &path, &optimized, adapter, profile, &cancel,
                        ) {
                            Ok(true) if !cancel.load(Ordering::Relaxed) => {
                                build_state.store(PROXY_BUILD_READY, Ordering::Relaxed);
                                post_video_work(
                                    &sender,
                                    hwnd,
                                    WorkResult::VideoProxyReady {
                                        generation,
                                        source: path,
                                        proxy: optimized,
                                    },
                                );
                            }
                            Err(error) => {
                                build_state.store(PROXY_BUILD_FAILED, Ordering::Relaxed);
                                log(&paths, &format!("节能视频缓存生成失败：{error}"));
                            }
                            _ => build_state.store(
                                if cancel.load(Ordering::Relaxed) {
                                    PROXY_BUILD_CANCELLED
                                } else {
                                    PROXY_BUILD_UNNEEDED
                                },
                                Ordering::Relaxed,
                            ),
                        }
                    });
                }
                self.reset_video_diagnostics();
                self.refresh_video_pause();
            }
            Err(error) => {
                self.video.pending_start = None;
                self.video.status = format!("视频启动失败，保留当前画面：{error}");
                log(&self.paths, &self.video.status);
            }
        }
        self.invalidate_video_settings();
        Ok(())
    }

    pub(super) fn accept_video_proxy(
        &mut self,
        generation: u64,
        source: PathBuf,
        proxy: PathBuf,
    ) -> Result<()> {
        if generation != self.video.generation
            || self.config.wallpaper.source != WallpaperSource::Video
            || video_proxy_profile(self.config.wallpaper.video_quality).is_none()
            || video_optimized_cache_path(&self.paths, &source, self.config.wallpaper.video_quality)
                .as_ref()
                != Some(&proxy)
            || self.config.wallpaper.video_path.as_ref() != Some(&source)
            || self.video.path.as_ref() != Some(&source)
            || self.video.player.is_none()
            || self.video.active_playback_path.as_ref() == Some(&proxy)
            || !proxy.is_file()
        {
            return Ok(());
        }
        let Some(runtime) = self.video.runtime.clone() else {
            return Ok(());
        };
        let Some(target) = self.video_target() else {
            return Ok(());
        };
        let Some(index) = self.window(BG).and_then(|hwnd| self.pane_index(hwnd)) else {
            return Ok(());
        };
        let Some(canvas) = self.panes[index].canvas.as_ref() else {
            return Ok(());
        };
        let adapter = canvas.d3d_adapter_luid()?;
        let paused = self
            .video
            .player
            .as_ref()
            .is_some_and(VideoPlayer::is_paused);
        let hwnd = self.controller.0 as usize;
        let player = VideoPlayer::start(
            runtime,
            proxy.clone(),
            Some(source.clone()),
            adapter,
            target,
            self.video_max_fps(),
            paused,
            move || unsafe {
                let _ = PostMessageW(
                    Some(HWND(hwnd as *mut _)),
                    VIDEO_FRAME,
                    WPARAM(generation as usize),
                    LPARAM(0),
                );
            },
        )?;
        // Keep the presented frame alive until the replacement produces its first frame.
        if let Some(mut previous) = self.video.player.replace(player) {
            previous.stop();
        }
        self.video.legacy_cleanup = LegacyVideoCleanup::for_v2_playback(
            &self.paths,
            &source,
            self.config.wallpaper.video_quality,
            &proxy,
        );
        self.video.active_playback_path = Some(proxy);
        self.video.proxy_cancel = None;
        self.reset_video_diagnostics();
        self.refresh_video_cache();
        self.video.live_backdrop_logged = false;
        self.video.live_backdrop_updates = 0;
        log(&self.paths, "已切换低功耗动态壁纸缓存");
        self.invalidate_video_settings();
        Ok(())
    }

    pub(super) fn video_background_resized(&mut self) -> Result<()> {
        if self.config.wallpaper.source == WallpaperSource::Video && self.video.player.is_some() {
            self.sync_video_surface(true)?;
        }
        if self.config.wallpaper.source == WallpaperSource::Video
            && self.video.player.is_some()
            && self.video.target != self.video_target()
        {
            self.stop_video_playback();
            self.refresh_video_backdrop()?;
        }
        Ok(())
    }

    fn invalidate_frosted_panes(&self) {
        for pane in &self.panes {
            if (pane.kind == CAL
                || pane.kind == COUNTDOWN
                || pane.kind == MEMO
                || pane.kind >= PART)
                && !(pane.kind == COUNTDOWN && self.year_view)
                && unsafe { IsWindowVisible(pane.hwnd).as_bool() }
            {
                self.invalidate_hwnd(pane.hwnd);
            }
        }
    }

    pub(super) fn sync_live_video_backdrop_on_bg(&mut self, canvas: &mut Canvas) -> Result<()> {
        self.video.backdrop_dirty = false;
        if self.config.panel_opacity >= 0.99 {
            if self.video.live_backdrop_active {
                canvas.clear_live_video_backdrop();
                self.video.live_backdrop_active = false;
                self.invalidate_frosted_panes();
            }
            return Ok(());
        }
        let monitor_dips = (
            self.monitor.monitor_rect.width() as f32 / self.dpi,
            self.monitor.monitor_rect.height() as f32 / self.dpi,
        );
        let mode = format!("{:?}", self.config.wallpaper.scale_mode).to_lowercase();
        let rebind =
            canvas.sync_live_video_backdrop(monitor_dips, &mode, self.config.wallpaper.dim)?;
        self.video.live_backdrop_active = true;
        self.video.live_backdrop_updates = self.video.live_backdrop_updates.saturating_add(1);
        if self.preview && !self.video.live_backdrop_logged && self.video.live_backdrop_updates >= 5
        {
            self.video.live_backdrop_logged = true;
            log(&self.paths, "实时磨砂底图同步已就绪（连续帧）");
        }
        if rebind {
            self.invalidate_frosted_panes();
        }
        Ok(())
    }

    pub(super) fn receive_video_frame(&mut self, generation: u64) -> Result<()> {
        if generation != self.video.generation
            || self.config.wallpaper.source != WallpaperSource::Video
        {
            return Ok(());
        }
        let Some(player) = self.video.player.as_ref() else {
            return Ok(());
        };
        let frame = player.try_take_frame();
        let error = player.last_error();
        if let Some(frame) = frame {
            let Some(index) = self.window(BG).and_then(|hwnd| self.pane_index(hwnd)) else {
                return Ok(());
            };
            let Some(canvas) = self.panes[index].canvas.as_mut() else {
                return Ok(());
            };
            let upload = match frame {
                VideoFrame::SharedTexture(frame) => canvas.update_video_frame_shared_owned(frame),
                VideoFrame::CpuBgra(frame) => canvas
                    .update_video_frame_cpu(&frame.pixels, frame.size, frame.original)
                    .map(|()| true),
            };
            if matches!(upload, Ok(false)) {
                self.video.diagnostics.texture_busy();
                return Ok(());
            }
            if let Err(error) = upload {
                if error.code().0 == 0x887A000Au32 as i32 {
                    self.video.diagnostics.texture_busy();
                    return Ok(());
                }
                self.video.status = format!("视频画面更新失败，保留当前画面：{error}");
                log(&self.paths, &self.video.status);
                self.stop_video_playback();
                self.invalidate_video_settings();
                return Ok(());
            }
            self.video.diagnostics.uploaded();
            let first = !self.video.first_frame;
            self.video.first_frame = true;
            self.preview_background = true;
            self.video.backdrop_dirty = true;
            self.invalidate_hwnd(self.panes[index].hwnd);
            if first {
                self.video.status.clear();
                let mode = if self
                    .video
                    .player
                    .as_ref()
                    .is_some_and(VideoPlayer::is_hardware_decoded)
                {
                    "D3D11VA"
                } else {
                    "CPU"
                };
                log(
                    &self.paths,
                    &format!("动态壁纸首帧已接收上传：{mode} · {}", self.video_name()),
                );
                self.invalidate_video_settings();
            }
        }
        if let Some(error) = error {
            self.video.status = format!("视频播放失败，保留最后画面：{error}");
            log(&self.paths, &self.video.status);
            self.stop_video_playback();
            self.invalidate_video_settings();
        }
        Ok(())
    }

    pub(super) fn refresh_video_pause(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.controller), VIDEO_OCCLUSION_TIMER);
        }
        let Some(player) = self.video.player.as_ref() else {
            self.video.diagnostics = VideoDiagnostics::default();
            self.sync_video_diagnostic_timer();
            return;
        };
        let before = (self.video.occluded, player.is_paused());
        self.video.occluded = self.config.wallpaper.video_auto_pause
            && !self.preview
            && host::is_primary_desktop_occluded(self.monitor.work_rect);
        let paused = video_effective_paused(
            self.config.wallpaper.video_paused,
            self.video.locked,
            self.config.wallpaper.video_auto_pause,
            self.video.occluded,
        );
        if player.is_paused() != paused {
            player.set_paused(paused);
        }
        let stats = player.stats();
        let diagnostic_transition = self.video.diagnostics.summary.is_some() == paused;
        self.video
            .diagnostics
            .set_active(Instant::now(), !paused, stats);
        if diagnostic_transition {
            self.sync_video_diagnostic_timer();
        }
        if self.config.wallpaper.video_auto_pause
            && !self.config.wallpaper.video_paused
            && !self.video.locked
        {
            unsafe {
                SetTimer(Some(self.controller), VIDEO_OCCLUSION_TIMER, 500, None);
            }
        }
        if before != (self.video.occluded, paused) {
            self.invalidate_video_settings();
        }
    }

    pub(super) fn toggle_video_paused(&mut self) -> Result<()> {
        if self.config.wallpaper.source != WallpaperSource::Video {
            return Ok(());
        }
        self.config.wallpaper.video_paused = !self.config.wallpaper.video_paused;
        self.config.save(&self.paths)?;
        self.refresh_video_pause();
        self.invalidate_video_settings();
        Ok(())
    }

    fn begin_video_task(
        &mut self,
        kind: VideoTaskKind,
        preset_id: Option<String>,
        title: String,
    ) -> Result<(u64, Arc<AtomicBool>)> {
        anyhow::ensure!(
            self.video.task.is_none(),
            "另一个视频任务尚未结束，请先等待或取消"
        );
        self.video.task_request = self.video.task_request.wrapping_add(1);
        let request = self.video.task_request;
        let cancel = Arc::new(AtomicBool::new(false));
        self.video.task = Some(VideoTask {
            kind,
            preset_id,
            title,
            done: 0,
            total: None,
            cancel: cancel.clone(),
            request,
            wallpaper_request: self.wallpaper_request,
            playback_generation: self.video.generation,
        });
        self.invalidate_video_settings();
        Ok((request, cancel))
    }

    pub(super) fn start_preset_video(&mut self, id: &str) -> Result<()> {
        let preset = find_video_preset(id).context("找不到所选动态预设")?.clone();
        let cached = video_preset_cache_path(&self.paths, &preset);
        if cached.is_file() {
            return self.select_video(cached, Some(preset.id.clone()));
        }
        anyhow::ensure!(!self.offline, "离线模式下不能下载视频");
        let (request, cancel) = self.begin_video_task(
            VideoTaskKind::Preset,
            Some(preset.id.clone()),
            format!("正在下载 {}…", preset.display_name),
        )?;
        let paths = self.paths.clone();
        let sender = self.sender.clone();
        let hwnd = self.controller.0 as usize;
        std::thread::spawn(move || {
            let result = SyncService::download_video_preset(
                &paths,
                &preset,
                &cancel,
                video_progress(sender.clone(), hwnd, request),
            )
            .map(|path| VideoTaskOutput::Selected {
                path,
                preset_id: Some(preset.id),
                name: preset.display_name,
            })
            .map_err(|error| format!("{error:#}"));
            post_video_work(
                &sender,
                hwnd,
                WorkResult::VideoTaskFinished(request, result),
            );
        });
        Ok(())
    }

    pub(super) fn start_local_video(&mut self, source: PathBuf) -> Result<()> {
        let name = source
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let (request, cancel) =
            self.begin_video_task(VideoTaskKind::Import, None, format!("正在导入 {name}…"))?;
        let paths = self.paths.clone();
        let sender = self.sender.clone();
        let hwnd = self.controller.0 as usize;
        std::thread::spawn(move || {
            let result = (|| -> Result<VideoTaskOutput> {
                let path = SyncService::import_local_video(
                    &paths,
                    &source,
                    &cancel,
                    video_progress(sender.clone(), hwnd, request),
                )?;
                std::fs::write(video_name_sidecar(&path), name.as_bytes())
                    .context("保存本地视频名称失败")?;
                Ok(VideoTaskOutput::Selected {
                    path,
                    preset_id: None,
                    name,
                })
            })()
            .map_err(|error| format!("{error:#}"));
            post_video_work(
                &sender,
                hwnd,
                WorkResult::VideoTaskFinished(request, result),
            );
        });
        Ok(())
    }

    pub(super) fn start_ffmpeg_download(&mut self) -> Result<()> {
        anyhow::ensure!(!self.offline, "离线模式下不能下载解码组件");
        let (request, cancel) =
            self.begin_video_task(VideoTaskKind::Runtime, None, "正在下载视频解码组件…".into())?;
        let paths = self.paths.clone();
        let sender = self.sender.clone();
        let hwnd = self.controller.0 as usize;
        std::thread::spawn(move || {
            let result = download_ffmpeg_runtime(
                &paths,
                &cancel,
                video_progress(sender.clone(), hwnd, request),
            )
            .map(VideoTaskOutput::Runtime)
            .map_err(|error| format!("{error:#}"));
            post_video_work(
                &sender,
                hwnd,
                WorkResult::VideoTaskFinished(request, result),
            );
        });
        Ok(())
    }

    pub(super) fn cancel_video_task(&mut self) {
        if let Some(task) = self.video.task.as_mut() {
            task.cancel.store(true, Ordering::Relaxed);
            task.title = "正在取消，请稍候…".into();
            // Keep the task slot occupied until the worker acknowledges completion.
            // Runtime unpack/download use fixed pending paths and must never overlap.
            self.invalidate_video_settings();
        }
    }

    pub(super) fn accept_video_task(
        &mut self,
        request: u64,
        result: std::result::Result<VideoTaskOutput, String>,
    ) -> Result<()> {
        if !self
            .video
            .task
            .as_ref()
            .is_some_and(|task| task.request == request)
        {
            return Ok(());
        }
        let task = self.video.task.take().expect("matched task");
        let cancelled = task.cancelled(self.wallpaper_request);
        match result {
            Ok(VideoTaskOutput::Runtime(runtime)) => {
                self.video.runtime = Some(runtime);
                self.video.runtime_available = true;
                if !cancelled {
                    self.video.status.clear();
                }
            }
            Ok(VideoTaskOutput::Selected {
                path,
                preset_id,
                name,
            }) if !cancelled => {
                self.select_video(path, preset_id)?;
                self.video.name = name;
            }
            Ok(_) => {}
            Err(error) if !cancelled => {
                if task.kind == VideoTaskKind::Runtime {
                    self.video.runtime_available =
                        find_existing_ffmpeg_runtime(&self.paths).is_some();
                }
                self.video.status = format!("视频任务失败，保留当前画面：{error}");
                self.status = self.video.status.clone();
                log(&self.paths, &self.video.status);
            }
            Err(_) => {}
        }
        self.refresh_video_cache();
        if cancelled
            && task.kind == VideoTaskKind::Runtime
            && task.playback_generation == self.video.generation
        {
            self.video.pending_start = None;
            self.video.status = "已取消视频任务，保留当前画面".into();
        }
        // Restart only the generation/path still requested after asynchronous runtime work.
        if let Some((generation, path)) = self.video.pending_start.clone()
            && generation == self.video.generation
            && self.config.wallpaper.source == WallpaperSource::Video
            && self.config.wallpaper.video_path.as_ref() == Some(&path)
            && (!cancelled || task.playback_generation != generation)
        {
            if let Some(runtime) = self.video.runtime.clone() {
                self.start_video_player(runtime, path, generation)?;
            } else if task.kind != VideoTaskKind::Runtime {
                self.refresh_video_backdrop()?;
            }
        }
        self.invalidate_video_settings();
        Ok(())
    }

    pub(super) fn refresh_video_cache(&mut self) {
        let active = (self.config.wallpaper.source == WallpaperSource::Video)
            .then_some(self.config.wallpaper.video_path.as_deref())
            .flatten();
        self.video.cache = SyncService::video_cache_summary(
            &self.paths,
            active,
            self.config.wallpaper.video_quality,
        );
        self.video.cached_ids = video_catalog()
            .iter()
            .filter(|preset| video_preset_cache_path(&self.paths, preset).is_file())
            .map(|preset| preset.id.clone())
            .collect();
        self.video.local_cache = std::fs::read_dir(self.paths.video_local_dir())
            .ok()
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| is_video_cache_file(path) && path.is_file())
            .map(|path| {
                let name = cached_local_video_name(&path);
                (path, name)
            })
            .collect();
        self.video
            .local_cache
            .sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
    }

    pub(super) fn clear_unused_videos(&mut self) -> Result<()> {
        anyhow::ensure!(
            !self.video_transferring(),
            "视频任务进行中，暂时不能清理缓存"
        );
        let active = (self.config.wallpaper.source == WallpaperSource::Video)
            .then_some(self.config.wallpaper.video_path.as_deref())
            .flatten();
        let (count, _) = SyncService::prune_unused_videos(
            &self.paths,
            active,
            self.config.wallpaper.video_quality,
        )?;
        for (path, _) in &self.video.local_cache {
            if !path.is_file() {
                let _ = std::fs::remove_file(video_name_sidecar(path));
            }
        }
        self.refresh_video_cache();
        self.status = format!("已清理 {count} 个未使用视频缓存");
        self.invalidate_video_settings();
        Ok(())
    }

    pub(super) fn delete_video_cache(&mut self, id: &str) -> Result<()> {
        anyhow::ensure!(
            !self.video_transferring(),
            "视频任务进行中，暂时不能删除缓存"
        );
        let preset = find_video_preset(id).context("找不到所选动态预设")?;
        let target = video_preset_cache_path(&self.paths, preset);
        let active = (self.config.wallpaper.source == WallpaperSource::Video)
            .then_some(self.config.wallpaper.video_path.as_deref())
            .flatten();
        SyncService::delete_cached_video(
            &self.paths,
            &target,
            active,
            self.config.wallpaper.video_quality,
        )?;
        self.refresh_video_cache();
        self.invalidate_video_settings();
        Ok(())
    }

    pub(super) fn delete_local_video_cache(&mut self, target: &Path) -> Result<()> {
        anyhow::ensure!(
            !self.video_transferring(),
            "视频任务进行中，暂时不能删除缓存"
        );
        anyhow::ensure!(
            self.video
                .local_cache
                .iter()
                .any(|(path, _)| path == target),
            "找不到所选本地视频缓存"
        );
        let active = (self.config.wallpaper.source == WallpaperSource::Video)
            .then_some(self.config.wallpaper.video_path.as_deref())
            .flatten();
        SyncService::delete_cached_video(
            &self.paths,
            target,
            active,
            self.config.wallpaper.video_quality,
        )?;
        let _ = std::fs::remove_file(video_name_sidecar(target));
        self.refresh_video_cache();
        self.invalidate_video_settings();
        Ok(())
    }

    pub(super) fn video_thumbnail_missing(&mut self, id: &str) {
        self.video.thumbnail_uploaded.remove(id);
    }

    pub(super) fn reset_video_thumbnails(&mut self) {
        self.video.thumbnail_epoch = self.video.thumbnail_epoch.wrapping_add(1);
        self.video.thumbnail_hwnd = 0;
        self.video.thumbnail_uploaded.clear();
        self.video.thumbnail_failed.clear();
        self.video.thumbnail_error_logged = false;
        // In-flight IDs stay reserved across Canvas/tab resets, keeping total work <= 12.
    }

    pub(super) fn queue_video_thumbnails(
        &mut self,
        visible_ids: Vec<String>,
        prefetch_ids: Vec<String>,
    ) {
        let Some(hwnd) = self.window(SETTINGS) else {
            return;
        };
        if self.video.thumbnail_hwnd != hwnd.0 as usize {
            self.video.thumbnail_hwnd = hwnd.0 as usize;
            self.video.thumbnail_uploaded.clear();
        }
        let offline = self.offline || self.preview;
        let slots = 12usize.saturating_sub(self.video.thumbnail_loading.len());
        let mut requested = VecDeque::new();
        for id in visible_ids {
            if requested.len() >= slots {
                break;
            }
            if find_video_preset(&id).is_none()
                || self.video.thumbnail_uploaded.contains(&id)
                || self.video.thumbnail_failed.contains(&id)
                || self.video.thumbnail_loading.contains(&id)
            {
                continue;
            }
            self.video.thumbnail_loading.insert(id.clone());
            requested.push_back((id, true));
        }
        // Cache the rest of the gallery gradually, without uploading offscreen images
        // to the GPU or starting any video downloads. Active MOV transfers take priority.
        if !offline && !self.video_transferring() {
            let mut prefetched = 0;
            for id in prefetch_ids {
                if requested.len() >= slots || prefetched >= 4 {
                    break;
                }
                let Some(preset) = find_video_preset(&id) else {
                    continue;
                };
                if self.video.thumbnail_uploaded.contains(&id)
                    || self.video.thumbnail_prefetched.contains(&id)
                    || self.video.thumbnail_failed.contains(&id)
                    || self.video.thumbnail_loading.contains(&id)
                    || video_thumbnail_cache_path(&self.paths, preset).is_file()
                {
                    continue;
                }
                self.video.thumbnail_loading.insert(id.clone());
                requested.push_back((id, false));
                prefetched += 1;
            }
        }
        if requested.is_empty() {
            return;
        }
        let workers = requested.len().min(4);
        let queue = Arc::new(Mutex::new(requested));
        let controller = self.controller.0 as usize;
        let epoch = self.video.thumbnail_epoch;
        for _ in 0..workers {
            let queue = queue.clone();
            let paths = self.paths.clone();
            let sender = self.sender.clone();
            std::thread::spawn(move || {
                let api = SyncService::new();
                loop {
                    let next = queue.lock().expect("thumbnail queue poisoned").pop_front();
                    let Some((id, upload)) = next else {
                        break;
                    };
                    let result = (|| -> Result<Option<PreparedImage>> {
                        let preset = find_video_preset(&id).context("找不到动态预设")?;
                        let cached = video_thumbnail_cache_path(&paths, preset);
                        let path = if cached.is_file() {
                            cached
                        } else {
                            anyhow::ensure!(!offline, "离线模式下预览图尚未缓存");
                            api.as_ref()
                                .map_err(|error| anyhow!("{error:#}"))?
                                .download_video_thumbnail(&paths, preset)?
                        };
                        Ok(upload
                            .then(|| prepare_background(&path, 400, 240))
                            .transpose()?)
                    })();
                    let (image, prefetched, error) = match result {
                        Ok(image) => (image, true, None),
                        Err(error) => (None, false, Some(format!("{error:#}"))),
                    };
                    post_video_work(
                        &sender,
                        controller,
                        WorkResult::VideoThumbnail {
                            epoch,
                            id,
                            image,
                            prefetched,
                            error,
                        },
                    );
                }
            });
        }
    }

    pub(super) fn accept_video_thumbnail(
        &mut self,
        epoch: u64,
        id: String,
        image: Option<PreparedImage>,
        prefetched: bool,
        error: Option<String>,
    ) -> Result<()> {
        self.video.thumbnail_loading.remove(&id);
        if let Some(error) = error
            && !self.video.thumbnail_error_logged
        {
            log(
                &self.paths,
                &format!("动态视频缩略图下载失败（{id}）：{error}"),
            );
            self.video.thumbnail_error_logged = true;
        }
        if epoch != self.video.thumbnail_epoch {
            self.invalidate_video_settings();
            return Ok(());
        }
        if let Some(image) = image {
            if let Some(index) = self.window(SETTINGS).and_then(|hwnd| self.pane_index(hwnd))
                && let Some(canvas) = self.panes[index].canvas.as_mut()
            {
                canvas.register_thumbnail(&format!("video:{id}"), image)?;
                self.video.thumbnail_uploaded.insert(id.clone());
                self.video.thumbnail_prefetched.insert(id);
            }
        } else if prefetched {
            self.video.thumbnail_prefetched.insert(id);
        } else {
            self.video.thumbnail_failed.insert(id);
        }
        self.invalidate_video_settings();
        Ok(())
    }
}

#[cfg(test)]
mod video_tests {
    use super::*;

    fn diagnostic_stats(stream_fps_milli: u32, frames: u64) -> VideoPlayerStats {
        VideoPlayerStats {
            stream_fps_milli,
            decoded_frames: frames,
            published_frames: frames,
            ..VideoPlayerStats::default()
        }
    }

    #[test]
    fn diagnostics_count_new_bg_submissions_not_uploads_or_repaints() {
        let start = Instant::now();
        let mut diagnostics = VideoDiagnostics::default();
        let mut stats = diagnostic_stats(30_000, 100);
        diagnostics.reset(start, true, stats);
        assert!(!diagnostics.background_submitted(start));
        diagnostics.uploaded();
        diagnostics.uploaded();
        diagnostics.texture_busy();
        // An unsuccessful Canvas::end does not call background_submitted.
        assert!(diagnostics.pending_frame);
        assert_eq!(diagnostics.counts.submissions, 0);
        diagnostics.uploaded();
        assert!(diagnostics.background_submitted(start + Duration::from_millis(200)));
        assert!(!diagnostics.background_submitted(start + Duration::from_millis(210)));
        stats.decoded_frames += 9;
        stats.published_frames += 6;
        stats.busy_drops = 3;
        stats.mailbox_replaced_frames = 2;
        let due = diagnostics.poll(start + Duration::from_secs(5), stats, 10);
        let report = due.summary.expect("first completed diagnostic window");
        assert_eq!(
            report.counts,
            VideoUiCounts {
                uploads: 3,
                submissions: 1,
                upload_coalesced: 2,
                texture_busy: 1,
            }
        );
        assert_eq!(report.stats.decoded_frames, 9);
        assert_eq!(report.stats.published_frames, 6);
        assert_eq!(report.stats.busy_drops, 3);
        assert_eq!(report.stats.mailbox_replaced_frames, 2);
        assert_eq!(report.rate(report.counts.submissions), 0.2);
        assert_eq!(report.max_gap, Duration::from_millis(4_800));
        assert!(due.summary_is_warning);
    }

    #[test]
    fn diagnostics_report_exact_ten_hz_at_five_then_thirty_seconds() {
        let start = Instant::now();
        let mut diagnostics = VideoDiagnostics::default();
        diagnostics.reset(start, true, diagnostic_stats(29_970, 0));
        let mut summaries = 0;
        for frame in 1..=350u64 {
            let now = start + Duration::from_millis(frame * 100);
            diagnostics.uploaded();
            assert!(diagnostics.background_submitted(now));
            let due = diagnostics.poll(now, diagnostic_stats(29_970, frame), 10);
            assert!(due.warning.is_none());
            assert!(!due.summary_is_warning);
            if let Some(report) = due.summary {
                summaries += 1;
                let expected = if summaries == 1 { 50 } else { 300 };
                assert_eq!(report.counts.submissions, expected);
                assert_eq!(report.counts.uploads, expected);
                assert_eq!(report.stats.decoded_frames, expected);
                assert_eq!(report.stats.published_frames, expected);
                assert_eq!(report.rate(report.counts.submissions), 10.0);
                assert_eq!(report.max_gap, Duration::from_millis(100));
                assert_eq!(report.average_gap(), Some(Duration::from_millis(100)));
                assert!(!report.low(10));
                assert!(frame == 50 || frame == 350);
            }
        }
        assert_eq!(summaries, 2);
    }

    #[test]
    fn diagnostics_detect_total_stall_and_throttle_warnings() {
        let start = Instant::now();
        let stats = diagnostic_stats(60_000, 0);
        let mut diagnostics = VideoDiagnostics::default();
        diagnostics.reset(start, true, stats);
        for second in 1..5 {
            let due = diagnostics.poll(start + Duration::from_secs(second), stats, 60);
            assert!(due.summary.is_none());
            assert!(due.warning.is_none());
        }
        let first = diagnostics.poll(start + Duration::from_secs(5), stats, 60);
        assert!(first.summary_is_warning);
        assert!(
            first.warning.is_none(),
            "do not duplicate first warning/summary"
        );
        let report = first.summary.expect("stalled player must still report");
        assert_eq!(report.rate(report.counts.submissions), 0.0);
        assert_eq!(report.max_gap, Duration::from_secs(5));
        assert_eq!(report.average_gap(), None);
        for second in 6..=35 {
            let due = diagnostics.poll(start + Duration::from_secs(second), stats, 60);
            assert_eq!(due.warning.is_some(), matches!(second, 15 | 25 | 35));
            assert_eq!(due.summary.is_some(), second == 35);
            if let Some(report) = due.summary {
                assert_eq!(report.elapsed, Duration::from_secs(30));
                assert_eq!(report.rate(report.counts.submissions), 0.0);
                assert_eq!(report.max_gap, Duration::from_secs(30));
            }
        }
    }

    #[test]
    fn diagnostics_pause_edges_reset_pending_frames_and_exclude_paused_time() {
        let start = Instant::now();
        let mut diagnostics = VideoDiagnostics::default();
        diagnostics.reset(start, true, diagnostic_stats(10_000, 0));
        diagnostics.uploaded();
        assert!(diagnostics.background_submitted(start + Duration::from_millis(100)));
        diagnostics.uploaded();
        diagnostics.set_active(
            start + Duration::from_secs(4),
            false,
            diagnostic_stats(10_000, 1),
        );
        assert!(!diagnostics.pending_frame);
        assert_eq!(diagnostics.counts, VideoUiCounts::default());
        let due = diagnostics.poll(
            start + Duration::from_secs(100),
            diagnostic_stats(10_000, 1),
            10,
        );
        assert!(due.summary.is_none());
        assert!(due.warning.is_none());
        // A paused initial frame can retire a healthy proxy, but cannot enter FPS counts.
        diagnostics.uploaded();
        assert!(diagnostics.background_submitted(start + Duration::from_secs(100)));
        assert_eq!(diagnostics.counts, VideoUiCounts::default());
        let resumed = start + Duration::from_secs(100);
        diagnostics.set_active(resumed, true, diagnostic_stats(10_000, 1));
        for frame in 1..=50u64 {
            let now = resumed + Duration::from_millis(frame * 100);
            diagnostics.uploaded();
            diagnostics.background_submitted(now);
            let due = diagnostics.poll(now, diagnostic_stats(10_000, frame + 1), 10);
            if frame < 50 {
                assert!(due.summary.is_none());
            } else {
                let report = due.summary.expect("fresh five-second window after resume");
                assert_eq!(report.elapsed, Duration::from_secs(5));
                assert_eq!(report.counts.submissions, 50);
                assert_eq!(report.stats.decoded_frames, 50);
                assert_eq!(report.rate(report.counts.submissions), 10.0);
                assert!(!due.summary_is_warning);
            }
        }
    }

    #[test]
    fn diagnostics_player_or_proxy_reset_discards_old_baselines_and_throttle() {
        let start = Instant::now();
        let mut diagnostics = VideoDiagnostics::default();
        diagnostics.reset(start, true, diagnostic_stats(60_000, 100));
        assert!(
            diagnostics
                .poll(
                    start + Duration::from_secs(5),
                    diagnostic_stats(60_000, 100),
                    60
                )
                .summary_is_warning
        );
        diagnostics.uploaded();
        let restarted = start + Duration::from_secs(6);
        diagnostics.reset(restarted, true, diagnostic_stats(10_000, 0));
        assert!(!diagnostics.pending_frame);
        assert!(diagnostics.last_warning.is_none());
        assert!(
            diagnostics
                .poll(
                    restarted + Duration::from_secs(4),
                    diagnostic_stats(10_000, 0),
                    10
                )
                .summary
                .is_none()
        );
        let due = diagnostics.poll(
            restarted + Duration::from_secs(5),
            diagnostic_stats(10_000, 0),
            10,
        );
        assert!(
            due.summary_is_warning,
            "new player starts a fresh warning throttle"
        );
        let report = due.summary.expect("new player first window");
        assert_eq!(report.elapsed, Duration::from_secs(5));
        assert_eq!(report.counts, VideoUiCounts::default());
        assert_eq!(report.stats.decoded_frames, 0);
    }

    #[test]
    fn diagnostics_effective_target_uses_known_stream_rate_and_strict_threshold() {
        assert_eq!(video_effective_target(10, 29_970), 10.0);
        assert_eq!(video_effective_target(60, 23_976), 23.976);
        assert_eq!(video_effective_target(30, 0), 30.0);
        let start = Instant::now();
        let window = VideoDiagnosticWindow::new(
            start,
            VideoUiCounts::default(),
            diagnostic_stats(10_000, 0),
        );
        let mut report = window.report(
            start + Duration::from_secs(10),
            VideoUiCounts {
                submissions: 85,
                ..VideoUiCounts::default()
            },
            diagnostic_stats(10_000, 100),
        );
        assert!(
            !report.low(60),
            "8.5Hz equals 85% of the 10fps stream, not the configured 60Hz"
        );
        report.counts.submissions = 84;
        assert!(report.low(60));
    }

    #[test]
    fn legacy_retirement_only_targets_matching_v1_proxy_and_pending_after_health() {
        let paths = AppPaths::at(Path::new("diagnostic-test-profile"));
        let source = Path::new("diagnostic-test-source.mp4");
        for quality in [VideoQualityMode::EcoQuality, VideoQualityMode::EcoSmooth] {
            let v2 = video_optimized_cache_path(&paths, source, quality).expect("v2 cache path");
            let v1 =
                legacy_video_optimized_cache_path(&paths, source, quality).expect("v1 cache path");
            let cleanup = LegacyVideoCleanup::for_v2_playback(&paths, source, quality, &v2)
                .expect("schedule matching legacy cache retirement");
            assert!(
                !cleanup.healthy,
                "starting the proxy is not proof of a healthy frame"
            );
            assert!(cleanup.retry_at.is_none());
            assert_eq!(
                cleanup.paths,
                [Some(v1.clone()), Some(v1.with_extension("mp4.pending"))]
            );
            assert!(LegacyVideoCleanup::for_v2_playback(&paths, source, quality, source).is_none());
            assert!(LegacyVideoCleanup::for_v2_playback(&paths, source, quality, &v1).is_none());
            assert!(
                cleanup
                    .paths
                    .iter()
                    .flatten()
                    .all(|candidate| candidate != source && candidate != &v2)
            );
        }
        assert!(
            LegacyVideoCleanup::for_v2_playback(&paths, source, VideoQualityMode::Balanced, source)
                .is_none()
        );
    }

    #[test]
    fn quality_targets_preserve_monitor_aspect_and_cap_work() {
        for (quality, target) in [
            (VideoQualityMode::EcoQuality, (1920, 1200)),
            (VideoQualityMode::EcoSmooth, (1280, 800)),
            (VideoQualityMode::Balanced, (1920, 1200)),
            (VideoQualityMode::High, (2560, 1600)),
        ] {
            assert_eq!(video_target_size((2560, 1600), quality), target);
            assert_eq!(
                video_target_size((1600, 2560), quality),
                (target.1, target.0)
            );
            assert_eq!(video_target_size((1280, 720), quality), (1280, 720));
        }
        assert_eq!(
            video_proxy_profile(VideoQualityMode::EcoQuality),
            Some(ProxyProfile::ECO_QUALITY)
        );
        assert_eq!(
            video_proxy_profile(VideoQualityMode::EcoSmooth),
            Some(ProxyProfile::ECO_SMOOTH)
        );
        assert_eq!(video_proxy_profile(VideoQualityMode::Balanced), None);
        assert_eq!(video_proxy_profile(VideoQualityMode::High), None);
    }

    #[test]
    fn lock_always_pauses_even_when_auto_pause_is_disabled() {
        for manual in [false, true] {
            for auto in [false, true] {
                for occluded in [false, true] {
                    assert!(video_effective_paused(manual, true, auto, occluded));
                }
            }
        }
    }

    #[test]
    fn occlusion_only_pauses_when_enabled() {
        assert!(!video_effective_paused(false, false, false, true));
        assert!(video_effective_paused(false, false, true, true));
        assert!(!video_effective_paused(false, false, true, false));
        assert!(video_effective_paused(true, false, false, false));
    }

    #[test]
    fn task_results_reject_cancelled_or_superseded_wallpaper_requests() {
        let task = VideoTask {
            kind: VideoTaskKind::Preset,
            preset_id: Some("test".into()),
            title: String::new(),
            done: 0,
            total: None,
            cancel: Arc::new(AtomicBool::new(false)),
            request: 4,
            wallpaper_request: 7,
            playback_generation: 3,
        };
        assert!(!task.cancelled(7));
        assert!(task.cancelled(8));
        task.cancel.store(true, Ordering::Relaxed);
        assert!(task.cancelled(7));
    }

    #[test]
    fn local_name_sidecars_cannot_be_mistaken_for_cached_video_files() {
        let video = Path::new("cache/local/abcdef.mp4");
        assert_eq!(
            video_name_sidecar(video),
            Path::new("cache/local/abcdef.mp4.name")
        );
        assert!(is_video_cache_file(video));
        assert!(!is_video_cache_file(&video_name_sidecar(video)));
    }
}
