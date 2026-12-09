use super::ffi::{self, Ffmpeg, Opaque, Rational};
use std::{
    collections::HashMap,
    ffi::CString,
    mem::ManuallyDrop,
    path::{Path, PathBuf},
    ptr,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{E_FAIL, HANDLE, HMODULE, LUID, RECT},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Direct3D11::*,
            Dxgi::{Common::*, *},
        },
    },
    core::{Error, Interface, Result},
};

fn try_acquire(mutex: &IDXGIKeyedMutex, key: u64) -> bool {
    // WAIT_TIMEOUT is nonnegative, but means no ownership was acquired.
    unsafe { (Interface::vtable(mutex).AcquireSync)(mutex.as_raw(), key, 0).0 == 0 }
}

struct SharedSlot {
    _texture: ID3D11Texture2D,
    mutex: IDXGIKeyedMutex,
    handle: usize,
    busy: AtomicBool,
    output: ID3D11VideoProcessorOutputView,
}
/// A frame owns its slot until dropped, even after Canvas releases its GPU lock.
/// This prevents a skipped mailbox frame from leaving a texture permanently busy.
pub struct SharedVideoFrame {
    slot: Arc<SharedSlot>,
    pub size: (u32, u32),
    pub original: (u32, u32),
}
impl SharedVideoFrame {
    pub fn handle(&self) -> HANDLE {
        HANDLE(self.slot.handle as *mut _)
    }
}
impl Drop for SharedVideoFrame {
    fn drop(&mut self) {
        unsafe {
            if try_acquire(&self.slot.mutex, 1) {
                let _ = self.slot.mutex.ReleaseSync(0);
            }
        }
        self.slot.busy.store(false, Ordering::Release);
    }
}
pub struct CpuVideoFrame {
    pub pixels: Vec<u8>,
    pub size: (u32, u32),
    pub original: (u32, u32),
    pool: Arc<Mutex<Vec<Vec<u8>>>>,
}
impl Drop for CpuVideoFrame {
    fn drop(&mut self) {
        let pixels = std::mem::take(&mut self.pixels);
        let mut pool = self.pool.lock().unwrap_or_else(|e| e.into_inner());
        if pool.len() < 2 {
            pool.push(pixels);
        }
    }
}
pub enum VideoFrame {
    SharedTexture(SharedVideoFrame),
    CpuBgra(CpuVideoFrame),
}

/// Lifetime counters for the current player, including loops and a decoder retry.
/// `stream_fps_milli` describes the opened stream (the proxy when one is used).
/// Published frames enter the coalescing mailbox; they are not display presents.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VideoPlayerStats {
    pub stream_fps_milli: u32,
    pub decoded_frames: u64,
    pub published_frames: u64,
    pub busy_drops: u64,
    pub mailbox_replaced_frames: u64,
    pub temporal_filter_active: bool,
    pub temporal_filter_fell_back: bool,
}

#[derive(Default)]
struct PlaybackStats {
    stream_fps_milli: AtomicU32,
    decoded_frames: AtomicU64,
    published_frames: AtomicU64,
    busy_drops: AtomicU64,
    mailbox_replaced_frames: AtomicU64,
    temporal_filter_active: AtomicBool,
    temporal_filter_fell_back: AtomicBool,
}
impl PlaybackStats {
    fn snapshot(&self) -> VideoPlayerStats {
        VideoPlayerStats {
            stream_fps_milli: self.stream_fps_milli.load(Ordering::Relaxed),
            decoded_frames: self.decoded_frames.load(Ordering::Relaxed),
            published_frames: self.published_frames.load(Ordering::Relaxed),
            busy_drops: self.busy_drops.load(Ordering::Relaxed),
            mailbox_replaced_frames: self.mailbox_replaced_frames.load(Ordering::Relaxed),
            temporal_filter_active: self.temporal_filter_active.load(Ordering::Relaxed),
            temporal_filter_fell_back: self.temporal_filter_fell_back.load(Ordering::Relaxed),
        }
    }
    fn decoder(&self, decoder: &Decoder<'_>) {
        self.stream_fps_milli.store(
            (decoder.fps * 1000.0).round().clamp(0.0, u32::MAX as f64) as u32,
            Ordering::Relaxed,
        );
        self.temporal_filter_active
            .store(decoder.temporal_filter_active(), Ordering::Relaxed);
        if decoder.temporal_filter_fell_back() {
            self.temporal_filter_fell_back
                .store(true, Ordering::Relaxed);
        }
    }
}

#[derive(Default)]
struct PlaybackState {
    paused: bool,
    stopped: bool,
}
struct Playback {
    state: Mutex<PlaybackState>,
    wake: Condvar,
    latest: Mutex<Option<VideoFrame>>,
    error: Mutex<Option<String>>,
    hardware: AtomicBool,
    stats: PlaybackStats,
    notify: Box<dyn Fn() + Send + Sync>,
}
impl Playback {
    fn stopped(&self) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).stopped
    }
    fn publish(&self, frame: VideoFrame) {
        let mut latest = self.latest.lock().unwrap_or_else(|e| e.into_inner());
        let notify = latest.is_none();
        if !notify {
            self.stats
                .mailbox_replaced_frames
                .fetch_add(1, Ordering::Relaxed);
        }
        *latest = Some(frame);
        self.stats.published_frames.fetch_add(1, Ordering::Relaxed);
        drop(latest);
        if notify {
            (self.notify)();
        }
    }
    fn wait(&self, anchor: &mut Instant, due: Duration, first: bool) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if state.stopped {
                return false;
            }
            if state.paused && !first {
                let begin = Instant::now();
                while state.paused && !state.stopped {
                    state = self.wake.wait(state).unwrap_or_else(|e| e.into_inner());
                }
                *anchor += begin.elapsed();
                continue;
            }
            let delay = due.saturating_sub(anchor.elapsed());
            if delay.is_zero() || first {
                return true;
            }
            let (next, _) = self
                .wake
                .wait_timeout(state, delay)
                .unwrap_or_else(|e| e.into_inner());
            state = next;
        }
    }
    fn wait_until(
        &self,
        anchor: &mut Instant,
        due: Duration,
        interval: Duration,
        first: bool,
    ) -> bool {
        if !self.wait(anchor, due, first) {
            return false;
        }
        // Keep absolute ticks through ordinary coarse Windows wake-up jitter.
        // A half-interval stall moves the epoch forward; smaller jitter may
        // shorten the next gap, but not below half a nominal interval for CFR.
        // This bounds catch-up without accumulating a delay on every wake.
        let late = if first {
            anchor.elapsed().saturating_sub(due)
        } else {
            pacing_rebase(anchor.elapsed(), due, interval)
        };
        *anchor += late;
        true
    }
}

/// Decoding, pacing and conversion run on one worker. Paused players wait on a
/// condition variable; only the coalesced latest frame crosses to the UI thread.
pub struct VideoPlayer {
    playback: Arc<Playback>,
    worker: Option<JoinHandle<()>>,
    path: PathBuf,
}
impl VideoPlayer {
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        runtime: PathBuf,
        path: PathBuf,
        original_source: Option<PathBuf>,
        adapter: LUID,
        target: (u32, u32),
        max_fps: u32,
        paused: bool,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self> {
        if !path.is_file() {
            return Err(Error::new(E_FAIL, "动态视频文件不存在"));
        }
        let playback = Arc::new(Playback {
            state: Mutex::new(PlaybackState {
                paused,
                stopped: false,
            }),
            wake: Condvar::new(),
            latest: Mutex::new(None),
            error: Mutex::new(None),
            hardware: AtomicBool::new(false),
            stats: PlaybackStats::default(),
            notify: Box::new(notify),
        });
        let max_fps = max_fps.clamp(1, 60);
        let shared = playback.clone();
        let worker_path = path.clone();
        let worker = thread::Builder::new()
            .name("deskweave-video".into())
            .spawn(move || {
                let result = (|| -> Result<()> {
                    let api = Ffmpeg::load(&runtime)?;
                    let original = original_source
                        .as_deref()
                        .and_then(|source| probe_dimensions(&api, source));
                    let format = PlaybackFormat { max_fps, original };
                    if run(&api, &worker_path, adapter, target, format, &shared, true).is_err()
                        && !shared.stopped()
                    {
                        // A codec/driver may advertise D3D11VA yet fail after opening.
                        // Restart once using software decoding, including conversion failures.
                        *shared.latest.lock().unwrap_or_else(|e| e.into_inner()) = None;
                        run(&api, &worker_path, adapter, target, format, &shared, false)?;
                    }
                    Ok(())
                })();
                if let Err(error) = result {
                    *shared.error.lock().unwrap_or_else(|e| e.into_inner()) =
                        Some(error.to_string());
                    (shared.notify)();
                }
            })
            .map_err(|e| Error::new(E_FAIL, e.to_string()))?;
        Ok(Self {
            playback,
            worker: Some(worker),
            path,
        })
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn try_take_frame(&self) -> Option<VideoFrame> {
        self.playback
            .latest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }
    pub fn last_error(&self) -> Option<String> {
        self.playback
            .error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }
    pub fn is_hardware_decoded(&self) -> bool {
        self.playback.hardware.load(Ordering::Relaxed)
    }
    pub fn stats(&self) -> VideoPlayerStats {
        self.playback.stats.snapshot()
    }
    pub fn set_paused(&self, paused: bool) {
        self.playback
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .paused = paused;
        self.playback.wake.notify_all();
    }
    pub fn is_paused(&self) -> bool {
        self.playback
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .paused
    }
    pub fn stop(&mut self) {
        self.playback
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .stopped = true;
        self.playback.wake.notify_all();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        self.playback
            .latest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
    }
}
impl Drop for VideoPlayer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn parse_hvcc(extra: &[u8]) -> Option<(usize, u8)> {
    if extra.len() < 23 || extra[0] != 1 {
        return None;
    }
    Some((((extra[21] & 3) + 1) as usize, (extra[21] >> 3) & 7))
}

/// Offline conversion must see every source frame. Only live playback may use
/// a conservative, monitored optimization on a substantially faster stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DecodePolicy {
    AllFrames,
    Live { max_fps: u32 },
}
impl DecodePolicy {
    fn max_fps(self) -> u32 {
        match self {
            Self::AllFrames => 60,
            Self::Live { max_fps } => max_fps.clamp(1, 60),
        }
    }
    fn temporal_layer(self, stream_fps: f64, layers: u8) -> Option<u8> {
        match self {
            Self::AllFrames => None,
            Self::Live { .. } => temporal_layer_limit(stream_fps, self.max_fps(), layers),
        }
    }
}

fn temporal_layer_limit(stream_fps: f64, max_fps: u32, layers: u8) -> Option<u8> {
    if !(2..=7).contains(&layers) || !stream_fps.is_finite() || stream_fps < max_fps as f64 * 2.0 {
        return None;
    }
    let base = stream_fps / (1u32 << (layers - 1)) as f64;
    (0..layers - 1).find(|tid| base * (1u32 << tid) as f64 >= max_fps as f64 - 0.5)
}

/// Preserve reference, multilayer, reserved, metadata and random-access NALs.
/// A sublayer-N picture can still be referenced by a *higher* temporal layer, so
/// only known non-reference VCLs in the highest advertised layer are dispensable.
fn should_drop_hevc_packet(
    data: &[u8],
    nal_length_size: usize,
    max_tid: u8,
    highest_tid: u8,
) -> bool {
    if !(1..=4).contains(&nal_length_size) {
        return false;
    }
    let mut cursor = 0usize;
    let mut saw_vcl = false;
    while cursor < data.len() {
        let Some(length_bytes) = data.get(cursor..cursor.saturating_add(nal_length_size)) else {
            return false;
        };
        let length = length_bytes
            .iter()
            .fold(0usize, |length, byte| (length << 8) | usize::from(*byte));
        cursor += nal_length_size;
        let Some(nal) = data.get(cursor..cursor.saturating_add(length)) else {
            return false;
        };
        if nal.len() < 2 || nal[0] & 0x80 != 0 || nal[1] & 7 == 0 {
            return false;
        }
        let kind = (nal[0] >> 1) & 0x3f;
        let tid = (nal[1] & 7).saturating_sub(1);
        let layer = ((nal[0] & 1) << 5) | (nal[1] >> 3);
        if !matches!(kind, 0 | 2 | 4 | 6 | 8) || layer != 0 || tid <= max_tid || tid != highest_tid
        {
            return false;
        }
        saw_vcl = true;
        cursor += length;
    }
    saw_vcl
}

struct TemporalFilter {
    nal_length_size: usize,
    max_tid: u8,
    highest_tid: u8,
    guard: TemporalFilterGuard,
}

/// Return to all-frame decoding if advertised layering cannot sustain cadence.
/// The skipped-packet budget also covers starvation before any frame is output.
struct TemporalFilterGuard {
    max_gap: f64,
    last_position: Option<f64>,
    oversized_gaps: u8,
    skipped_packets: u64,
    skipped_since: Option<f64>,
    max_skipped_packets: u64,
}
impl TemporalFilterGuard {
    fn new(source_fps: f64, max_fps: u32) -> Self {
        let max_gap = 1.6 / max_fps.clamp(1, 60) as f64;
        Self {
            max_gap,
            last_position: None,
            oversized_gaps: 0,
            skipped_packets: 0,
            skipped_since: None,
            max_skipped_packets: (source_fps * max_gap * 3.0).ceil().clamp(3.0, 10_000.0) as u64,
        }
    }
    fn observe_frame(&mut self, position: Option<f64>) -> bool {
        self.skipped_packets = 0;
        self.skipped_since = None;
        let Some(position) = position.filter(|position| position.is_finite()) else {
            // Without usable timestamps the promised live cadence is unverified.
            return true;
        };
        if let Some(previous) = self.last_position {
            if position - previous > self.max_gap + 0.000_001 {
                self.oversized_gaps = self.oversized_gaps.saturating_add(1);
            } else {
                self.oversized_gaps = 0;
            }
        }
        self.last_position = Some(position);
        self.oversized_gaps >= 3
    }
    fn skipping_packet(&mut self, position: Option<f64>) -> bool {
        self.skipped_packets = self.skipped_packets.saturating_add(1);
        let starved = position
            .filter(|position| position.is_finite())
            .is_some_and(|position| {
                let start = *self.skipped_since.get_or_insert(position);
                position - start > self.max_gap * 3.0
            });
        starved || self.skipped_packets > self.max_skipped_packets
    }
    fn rewind(&mut self) {
        self.last_position = None;
        self.oversized_gaps = 0;
        self.skipped_packets = 0;
        self.skipped_since = None;
    }
}

pub(super) struct Decoder<'a> {
    pub(super) api: &'a Ffmpeg,
    format: *mut Opaque,
    codec: *mut Opaque,
    packet: *mut Opaque,
    pub(super) frame: *mut Opaque,
    stream: i32,
    pub(super) time_base: Rational,
    pub(super) fps: f64,
    draining: bool,
    pub(super) sws: *mut Opaque,
    pub(super) hardware: Option<Hardware>,
    temporal_filter: Option<TemporalFilter>,
    temporal_filter_fell_back: bool,
}
impl<'a> Decoder<'a> {
    pub(super) fn open(
        api: &'a Ffmpeg,
        path: &Path,
        adapter: LUID,
        hardware: bool,
        policy: DecodePolicy,
    ) -> Result<Self> {
        let max_fps = policy.max_fps();
        let mut decoder = Self {
            api,
            format: ptr::null_mut(),
            codec: ptr::null_mut(),
            packet: ptr::null_mut(),
            frame: ptr::null_mut(),
            stream: 0,
            time_base: Rational::default(),
            fps: 30.0,
            draining: false,
            sws: ptr::null_mut(),
            hardware: None,
            temporal_filter: None,
            temporal_filter_fell_back: false,
        };
        let path = CString::new(path.to_string_lossy().as_bytes())
            .map_err(|_| Error::new(E_FAIL, "视频路径无效"))?;
        unsafe {
            api.check(
                (api.open_input)(
                    &mut decoder.format,
                    path.as_ptr(),
                    ptr::null(),
                    ptr::null_mut(),
                ),
                "打开视频失败",
            )?;
            api.check(
                (api.find_stream_info)(decoder.format, ptr::null_mut()),
                "读取视频信息失败",
            )?;
            let mut codec = ptr::null();
            let index = (api.best_stream)(decoder.format, 0, -1, -1, &mut codec, 0);
            api.check(index, "找不到可解码的视频轨道")?;
            decoder.stream = index;
            let count: u32 = ffi::read(decoder.format, 44);
            if index as u32 >= count || codec.is_null() {
                return Err(Error::new(E_FAIL, "视频轨道信息无效"));
            }
            let streams: *mut *mut Opaque = ffi::read(decoder.format, 48);
            let stream = *streams.add(index as usize);
            decoder.time_base = ffi::read(stream, 32);
            let fps: Rational = ffi::read(stream, 88);
            let rate = fps.num as f64 / fps.den.max(1) as f64;
            if rate.is_finite() && rate > 0.0 {
                decoder.fps = rate;
            }
            decoder.codec = (api.alloc_context)(codec);
            if decoder.codec.is_null() {
                return Err(Error::new(E_FAIL, "分配视频解码器失败"));
            }
            let params: *const Opaque = ffi::read(stream, 16);
            api.check(
                (api.parameters_to_context)(decoder.codec, params),
                "初始化视频解码参数失败",
            )?;
            let codec_id: i32 = ffi::read(params, 4);
            if codec_id == 173 {
                let data: *const u8 = ffi::read(params, 16);
                let length: i32 = ffi::read(params, 24);
                if !data.is_null() && (23..=1_048_576).contains(&length) {
                    let extra = std::slice::from_raw_parts(data, length as usize);
                    if let Some((nal_length_size, layers)) = parse_hvcc(extra)
                        && let Some(max_tid) = policy.temporal_layer(decoder.fps, layers)
                    {
                        decoder.temporal_filter = Some(TemporalFilter {
                            nal_length_size,
                            max_tid,
                            highest_tid: layers - 1,
                            guard: TemporalFilterGuard::new(decoder.fps, max_fps),
                        });
                    }
                }
            }
            let threads = thread::available_parallelism()
                .map_or(2, |n| n.get() / 2)
                .clamp(1, 6) as i32;
            ffi::write(decoder.codec, 656, threads);
            if hardware {
                let mut supported = false;
                for i in 0..64 {
                    let config = (api.hw_config)(codec, i);
                    if config.is_null() {
                        break;
                    }
                    if (*config).device_type == ffi::D3D11VA && (*config).methods & 1 != 0 {
                        supported = true;
                        break;
                    }
                }
                if supported {
                    let hw = Hardware::new(adapter, max_fps)?;
                    let mut hw_ref = (api.hw_alloc)(ffi::D3D11VA);
                    if hw_ref.is_null() {
                        return Err(Error::new(E_FAIL, "分配 D3D11VA 上下文失败"));
                    }
                    let ctx: *mut Opaque = ffi::read(hw_ref, 8);
                    let hwctx: *mut Opaque = ffi::read(ctx, 16);
                    ffi::write(hwctx, 0, hw.device.clone().into_raw());
                    let init = (api.hw_init)(hw_ref);
                    if init < 0 {
                        (api.buffer_unref)(&mut hw_ref);
                        api.check(init, "初始化 D3D11VA 失败")?;
                    }
                    ffi::write(decoder.codec, 560, hw_ref);
                    ffi::write(
                        decoder.codec,
                        192,
                        choose_hardware_format
                            as unsafe extern "C" fn(*mut Opaque, *const i32) -> i32,
                    );
                    decoder.hardware = Some(hw);
                }
            }
            api.check(
                (api.open_codec)(decoder.codec, codec, ptr::null_mut()),
                "启动视频解码器失败",
            )?;
            decoder.packet = (api.packet_alloc)();
            decoder.frame = (api.frame_alloc)();
            if decoder.packet.is_null() || decoder.frame.is_null() {
                return Err(Error::new(E_FAIL, "分配解码帧失败"));
            }
        }
        Ok(decoder)
    }
    pub(super) fn next(&mut self) -> Result<bool> {
        unsafe {
            (self.api.frame_unref)(self.frame);
            loop {
                let received = (self.api.receive_frame)(self.codec, self.frame);
                if received >= 0 {
                    let position = self.frame_position();
                    if self
                        .temporal_filter
                        .as_mut()
                        .is_some_and(|filter| filter.guard.observe_frame(position))
                    {
                        self.disable_temporal_filter();
                    }
                    return Ok(true);
                }
                if received == ffi::EOF {
                    return Ok(false);
                }
                self.api.check(
                    if received == ffi::AGAIN { 0 } else { received },
                    "视频解码失败",
                )?;
                if self.draining {
                    return Err(Error::new(E_FAIL, "解码器在排空时没有返回帧"));
                }
                loop {
                    let read = (self.api.read_frame)(self.format, self.packet);
                    if read == ffi::EOF {
                        self.api.check(
                            (self.api.send_packet)(self.codec, ptr::null()),
                            "排空视频解码器失败",
                        )?;
                        self.draining = true;
                        break;
                    }
                    self.api.check(read, "读取视频帧失败")?;
                    let stream: i32 = ffi::read(self.packet, 36);
                    if stream == self.stream {
                        if let Some(filter) = self.temporal_filter.as_mut() {
                            let data: *const u8 = ffi::read(self.packet, 24);
                            let size: i32 = ffi::read(self.packet, 32);
                            if !data.is_null()
                                && size > 0
                                && should_drop_hevc_packet(
                                    std::slice::from_raw_parts(data, size as usize),
                                    filter.nal_length_size,
                                    filter.max_tid,
                                    filter.highest_tid,
                                )
                            {
                                let pts: i64 = ffi::read(self.packet, 8);
                                let pts = if pts == ffi::NOPTS {
                                    ffi::read(self.packet, 16)
                                } else {
                                    pts
                                };
                                let position =
                                    (pts != ffi::NOPTS).then(|| self.time_base.seconds(pts));
                                if filter.guard.skipping_packet(position) {
                                    // The current packet is forwarded intact; no
                                    // reference picture was dropped, so no seek or
                                    // decoder flush is needed for safe recovery.
                                    self.disable_temporal_filter();
                                } else {
                                    (self.api.packet_unref)(self.packet);
                                    continue;
                                }
                            }
                        }
                        let sent = (self.api.send_packet)(self.codec, self.packet);
                        (self.api.packet_unref)(self.packet);
                        self.api.check(sent, "提交视频帧失败")?;
                        break;
                    }
                    (self.api.packet_unref)(self.packet);
                }
            }
        }
    }
    pub(super) fn frame_position(&self) -> Option<f64> {
        let pts: i64 = unsafe { ffi::read(self.frame, 304) };
        let pts = if pts == ffi::NOPTS {
            unsafe { ffi::read(self.frame, 136) }
        } else {
            pts
        };
        (pts != ffi::NOPTS)
            .then(|| self.time_base.seconds(pts))
            .filter(|position| position.is_finite())
    }
    fn temporal_filter_active(&self) -> bool {
        self.temporal_filter.is_some()
    }
    fn temporal_filter_fell_back(&self) -> bool {
        self.temporal_filter_fell_back
    }
    fn disable_temporal_filter(&mut self) {
        self.temporal_filter = None;
        self.temporal_filter_fell_back = true;
    }
    fn rewind(&mut self) -> Result<()> {
        unsafe {
            self.api.check(
                (self.api.seek_frame)(self.format, self.stream, 0, 1),
                "循环视频定位失败",
            )?;
            (self.api.flush_buffers)(self.codec);
        }
        self.draining = false;
        if let Some(filter) = self.temporal_filter.as_mut() {
            filter.guard.rewind();
        }
        Ok(())
    }
}
impl Drop for Decoder<'_> {
    fn drop(&mut self) {
        unsafe {
            if !self.sws.is_null() {
                (self.api.sws_free)(self.sws);
            }
            if !self.frame.is_null() {
                (self.api.frame_free)(&mut self.frame);
            }
            if !self.packet.is_null() {
                (self.api.packet_free)(&mut self.packet);
            }
            if !self.codec.is_null() {
                (self.api.free_context)(&mut self.codec);
            }
            if !self.format.is_null() {
                (self.api.close_input)(&mut self.format);
            }
        }
    }
}
unsafe extern "C" fn choose_hardware_format(_: *mut Opaque, formats: *const i32) -> i32 {
    // Returning NONE causes a controlled retry through the software-only path.
    for i in 0..64 {
        let value = unsafe { *formats.add(i) };
        if value == ffi::D3D11 {
            return value;
        }
        if value == -1 {
            break;
        }
    }
    -1
}

/// Probe container dimensions once on the decoding worker, without opening a codec.
fn probe_dimensions(api: &Ffmpeg, path: &Path) -> Option<(u32, u32)> {
    let path = CString::new(path.to_string_lossy().as_bytes()).ok()?;
    let mut format = ptr::null_mut();
    unsafe {
        let opened = (api.open_input)(&mut format, path.as_ptr(), ptr::null(), ptr::null_mut());
        let dimensions = if opened >= 0 {
            let mut result = None;
            for attempt in 0..2 {
                let index = (api.best_stream)(format, 0, -1, -1, ptr::null_mut(), 0);
                let count: u32 = ffi::read(format, 44);
                let streams: *mut *mut Opaque = ffi::read(format, 48);
                if index >= 0 && (index as u32) < count && !streams.is_null() {
                    let stream = *streams.add(index as usize);
                    if !stream.is_null() {
                        let params: *const Opaque = ffi::read(stream, 16);
                        if !params.is_null() {
                            let width: i32 = ffi::read(params, 72);
                            let height: i32 = ffi::read(params, 76);
                            if (1..=16384).contains(&width) && (1..=16384).contains(&height) {
                                result = Some((width as u32, height as u32));
                                break;
                            }
                        }
                    }
                }
                if attempt != 0 || (api.find_stream_info)(format, ptr::null_mut()) < 0 {
                    break;
                }
            }
            result
        } else {
            None
        };
        if !format.is_null() {
            (api.close_input)(&mut format);
        }
        dimensions
    }
}

#[derive(Clone, Copy)]
struct PlaybackFormat {
    max_fps: u32,
    original: Option<(u32, u32)>,
}

fn frame_tick(seconds: f64, max_fps: u32) -> i64 {
    (seconds * max_fps as f64 + 0.000_001).floor() as i64
}

fn pacing_rebase(elapsed: Duration, due: Duration, interval: Duration) -> Duration {
    let late = elapsed.saturating_sub(due);
    if late >= interval / 2 {
        late
    } else {
        Duration::ZERO
    }
}

/// Normalize source PTS without substituting a dense frame index for real gaps.
/// A missing timestamp continues from the previous source position instead.
pub(super) struct SourceClock {
    interval: f64,
    base: Option<f64>,
    previous: Option<f64>,
}
impl SourceClock {
    pub(super) fn new(fps: f64) -> Self {
        Self {
            interval: 1.0
                / if fps.is_finite() && fps > 0.0 {
                    fps
                } else {
                    30.0
                },
            base: None,
            previous: None,
        }
    }
    pub(super) fn seconds(&mut self, position: Option<f64>) -> f64 {
        let fallback = self
            .previous
            .map_or(0.0, |previous| previous + self.interval);
        let seconds = position
            .filter(|position| position.is_finite())
            .map(|position| position - *self.base.get_or_insert(position - fallback))
            .filter(|seconds| {
                seconds.is_finite() && self.previous.is_none_or(|previous| *seconds >= previous)
            })
            .unwrap_or(fallback)
            .max(0.0);
        self.previous = Some(seconds);
        seconds
    }
}

struct PlaybackClock {
    source: SourceClock,
    max_fps: u32,
    decimate: bool,
    last_tick: i64,
    last_due: Option<Duration>,
    end: Duration,
}
impl PlaybackClock {
    fn new(source_fps: f64, max_fps: u32) -> Self {
        let max_fps = max_fps.clamp(1, 60);
        Self {
            source: SourceClock::new(source_fps),
            max_fps,
            // CFR proxy timestamps may round to either side of a 100ms bin.
            // Do not bin an already-at-target stream and accidentally halve it.
            decimate: source_fps > max_fps as f64 + 0.5,
            last_tick: -1,
            last_due: None,
            end: Duration::ZERO,
        }
    }
    fn interval(&self) -> Duration {
        Duration::from_secs_f64(if self.decimate {
            1.0 / self.max_fps as f64
        } else {
            self.source.interval
        })
    }
    fn select(&mut self, position: Option<f64>) -> Option<Duration> {
        let seconds = self.source.seconds(position);
        let duration = |seconds: f64| Duration::from_secs_f64(seconds.clamp(0.0, 86400.0));
        self.end = self.end.max(duration(seconds + self.source.interval));
        let (mut due, interval) = if self.decimate {
            let tick = frame_tick(seconds, self.max_fps);
            if tick <= self.last_tick {
                return None;
            }
            self.last_tick = tick;
            // Selection follows the source, but presentation follows uniform
            // output ticks: 24/25/29.97Hz inputs must not produce 83/125ms jitter.
            (
                duration(tick as f64 / self.max_fps as f64),
                1.0 / self.max_fps as f64,
            )
        } else {
            (duration(seconds), self.source.interval)
        };
        if let Some(previous) = self.last_due
            && due <= previous
        {
            due = previous + duration(interval);
        }
        self.end = self.end.max(due + duration(interval));
        self.last_due = Some(due);
        Some(due)
    }
}

fn output_size(original: (u32, u32), target: (u32, u32)) -> (u32, u32) {
    let factor = (target.0 as f64 / original.0 as f64)
        .min(target.1 as f64 / original.1 as f64)
        .min(1.0);
    (
        (original.0 as f64 * factor).round().max(1.0) as u32,
        (original.1 as f64 * factor).round().max(1.0) as u32,
    )
}
fn run(
    api: &Ffmpeg,
    path: &Path,
    adapter: LUID,
    target: (u32, u32),
    playback_format: PlaybackFormat,
    playback: &Playback,
    hardware: bool,
) -> Result<()> {
    let max_fps = playback_format.max_fps;
    let mut decoder = Decoder::open(api, path, adapter, hardware, DecodePolicy::Live { max_fps })?;
    if playback
        .stats
        .temporal_filter_fell_back
        .load(Ordering::Relaxed)
    {
        // A later hardware-to-software retry must not re-enable a live filter
        // already rejected by this player's cadence/starvation guard.
        decoder.disable_temporal_filter();
    }
    playback.stats.decoder(&decoder);
    let pool: Arc<Mutex<Vec<Vec<u8>>>> = Arc::new(Mutex::new(Vec::with_capacity(2)));
    let mut wall = Instant::now();
    let mut clock = PlaybackClock::new(decoder.fps, max_fps);
    let mut loop_frames = 0u64;
    let mut first = true;
    loop {
        if !playback.wait(&mut wall, Duration::ZERO, first) {
            return Ok(());
        }
        if !decoder.next()? {
            if loop_frames == 0 {
                return Err(Error::new(E_FAIL, "视频没有可播放的画面"));
            }
            // Keep the terminal frame visible for its complete interval before
            // rewinding; resetting the epoch immediately creates a loop burst.
            if !playback.wait_until(&mut wall, clock.end, clock.interval(), first) {
                return Ok(());
            }
            decoder.rewind()?;
            wall += clock.end;
            clock = PlaybackClock::new(decoder.fps, max_fps);
            loop_frames = 0;
            continue;
        }
        loop_frames += 1;
        playback
            .stats
            .decoded_frames
            .fetch_add(1, Ordering::Relaxed);
        playback.stats.decoder(&decoder);
        let frame = decoder.frame;
        let (width, height, format) = unsafe {
            (
                ffi::read::<i32>(frame, 104),
                ffi::read::<i32>(frame, 108),
                ffi::read::<i32>(frame, 116),
            )
        };
        if width <= 0
            || height <= 0
            || width > 16384
            || height > 16384
            || width as u64 * height as u64 > 120_000_000
        {
            return Err(Error::new(E_FAIL, "视频画面尺寸超出支持范围"));
        }
        let Some(due) = clock.select(decoder.frame_position()) else {
            continue;
        };
        let original = (width as u32, height as u32);
        let size = output_size(original, target);
        let result = if format == ffi::D3D11 {
            playback.hardware.store(true, Ordering::Relaxed);
            decoder
                .hardware
                .as_mut()
                .ok_or_else(|| Error::new(E_FAIL, "缺少硬件帧上下文"))?
                .convert(frame, size, original)?
        } else {
            playback.hardware.store(false, Ordering::Relaxed);
            let mut pixels = pool
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pop()
                .unwrap_or_default();
            pixels.resize(size.0 as usize * size.1 as usize * 4, 0);
            unsafe {
                decoder.sws = (api.sws_context)(
                    decoder.sws,
                    width,
                    height,
                    format,
                    size.0 as i32,
                    size.1 as i32,
                    ffi::BGRA,
                    2,
                    ptr::null(),
                    ptr::null(),
                    ptr::null(),
                );
                if decoder.sws.is_null() {
                    return Err(Error::new(E_FAIL, "初始化视频颜色转换失败"));
                }
                let data: [*const u8; 8] = ffi::read(frame, 0);
                let stride: [i32; 8] = ffi::read(frame, 64);
                let dst = [
                    pixels.as_mut_ptr(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                ];
                let dst_stride = [size.0 as i32 * 4, 0, 0, 0];
                api.check(
                    (api.sws_scale)(
                        decoder.sws,
                        data.as_ptr(),
                        stride.as_ptr(),
                        0,
                        height,
                        dst.as_ptr(),
                        dst_stride.as_ptr(),
                    ),
                    "视频颜色转换失败",
                )?;
            }
            Some(VideoFrame::CpuBgra(CpuVideoFrame {
                pixels,
                size,
                original,
                pool: pool.clone(),
            }))
        };
        // Prepare one frame ahead, then pace publication. A conversion stall
        // rebases *after* preparation when at least half an interval late, so
        // catch-up from ordinary wake jitter stays bounded instead of bursting.
        if !playback.wait_until(&mut wall, due, clock.interval(), first) {
            return Ok(());
        }
        if let Some(mut frame) = result {
            if let Some(original) = playback_format.original {
                match &mut frame {
                    VideoFrame::SharedTexture(frame) => frame.original = original,
                    VideoFrame::CpuBgra(frame) => frame.original = original,
                }
            }
            playback.publish(frame);
            first = false;
        } else {
            // A selected output tick is consumed even when all shared textures
            // are still owned. Retrying another source frame in the same tick
            // would defeat the cap and distort the busy-drop diagnostic.
            playback.stats.busy_drops.fetch_add(1, Ordering::Relaxed);
        }
    }
}

struct VideoOutput {
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    slots: Vec<Arc<SharedSlot>>,
    size: (u32, u32),
    original: (u32, u32),
    input_views: HashMap<(usize, u32), ID3D11VideoProcessorInputView>,
}
pub(super) struct Hardware {
    pub(super) device: ID3D11Device,
    pub(super) context: ID3D11DeviceContext,
    pub(super) video_device: ID3D11VideoDevice,
    pub(super) video_context: ID3D11VideoContext,
    output: Option<VideoOutput>,
    max_fps: u32,
}
impl Hardware {
    fn new(luid: LUID, max_fps: u32) -> Result<Self> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            let mut found = None;
            for index in 0..32 {
                let Ok(adapter) = factory.EnumAdapters1(index) else {
                    break;
                };
                let desc = adapter.GetDesc1()?;
                if desc.AdapterLuid.LowPart == luid.LowPart
                    && desc.AdapterLuid.HighPart == luid.HighPart
                {
                    found = Some(adapter);
                    break;
                }
            }
            let adapter = found.ok_or_else(|| Error::new(E_FAIL, "未发现对应视频 GPU"))?;
            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device = device.ok_or_else(|| Error::new(E_FAIL, "创建视频设备失败"))?;
            let context = context.ok_or_else(|| Error::new(E_FAIL, "创建视频设备上下文失败"))?;
            let multithread: ID3D11Multithread = context.cast()?;
            let _ = multithread.SetMultithreadProtected(true);
            Ok(Self {
                video_device: device.cast()?,
                video_context: context.cast()?,
                device,
                context,
                output: None,
                max_fps,
            })
        }
    }
    fn make_output(&self, size: (u32, u32), original: (u32, u32)) -> Result<VideoOutput> {
        unsafe {
            let description = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: DXGI_RATIONAL {
                    Numerator: self.max_fps,
                    Denominator: 1,
                },
                InputWidth: original.0,
                InputHeight: original.1,
                OutputFrameRate: DXGI_RATIONAL {
                    Numerator: self.max_fps,
                    Denominator: 1,
                },
                OutputWidth: size.0,
                OutputHeight: size.1,
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            };
            let enumerator = self
                .video_device
                .CreateVideoProcessorEnumerator(&description)?;
            let processor = self.video_device.CreateVideoProcessor(&enumerator, 0)?;
            let src = RECT {
                left: 0,
                top: 0,
                right: original.0 as i32,
                bottom: original.1 as i32,
            };
            let dst = RECT {
                left: 0,
                top: 0,
                right: size.0 as i32,
                bottom: size.1 as i32,
            };
            self.video_context.VideoProcessorSetStreamFrameFormat(
                &processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            self.video_context
                .VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            self.video_context
                .VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&src));
            self.video_context
                .VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&dst));
            self.video_context
                .VideoProcessorSetOutputTargetRect(&processor, true, Some(&dst));
            // SDR BT.709 YCbCr limited input -> full-range RGB output.
            self.video_context.VideoProcessorSetStreamColorSpace(
                &processor,
                0,
                &D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                    _bitfield: (1 << 2) | (1 << 4),
                },
            );
            self.video_context.VideoProcessorSetOutputColorSpace(
                &processor,
                &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 2 << 4 },
            );
            let mut slots = Vec::with_capacity(3);
            for _ in 0..3 {
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: size.0,
                    Height: size.1,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
                    CPUAccessFlags: 0,
                    MiscFlags: D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0 as u32,
                };
                let mut texture = None;
                self.device
                    .CreateTexture2D(&desc, None, Some(&mut texture))?;
                let texture = texture.ok_or_else(|| Error::new(E_FAIL, "分配视频共享纹理失败"))?;
                let resource: IDXGIResource = texture.cast()?;
                let handle = resource.GetSharedHandle()?.0 as usize;
                let view_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                };
                let mut output = None;
                self.video_device.CreateVideoProcessorOutputView(
                    &texture,
                    &enumerator,
                    &view_desc,
                    Some(&mut output),
                )?;
                let output = output.ok_or_else(|| Error::new(E_FAIL, "分配视频输出视图失败"))?;
                slots.push(Arc::new(SharedSlot {
                    mutex: texture.cast()?,
                    _texture: texture,
                    handle,
                    busy: AtomicBool::new(false),
                    output,
                }));
            }
            Ok(VideoOutput {
                enumerator,
                processor,
                slots,
                size,
                original,
                input_views: HashMap::new(),
            })
        }
    }
    fn convert(
        &mut self,
        frame: *mut Opaque,
        size: (u32, u32),
        original: (u32, u32),
    ) -> Result<Option<VideoFrame>> {
        if self
            .output
            .as_ref()
            .is_none_or(|o| o.size != size || o.original != original)
        {
            self.output = Some(self.make_output(size, original)?);
        }
        let output = self.output.as_mut().expect("video output initialized");
        let Some(slot) = output.slots.iter().find(|slot| {
            if slot.busy.load(Ordering::Acquire) {
                return false;
            }
            if try_acquire(&slot.mutex, 0) {
                return true;
            }
            // A skipped mailbox frame may have become ready after its Drop's
            // nonblocking key-1 attempt. Only reclaim slots no frame owns.
            if try_acquire(&slot.mutex, 1) {
                unsafe {
                    let _ = slot.mutex.ReleaseSync(0);
                }
            }
            try_acquire(&slot.mutex, 0)
        }) else {
            return Ok(None);
        };
        unsafe {
            let operation = (|| -> Result<()> {
                let raw: *mut std::ffi::c_void = ffi::read(frame, 0);
                let slice: usize = ffi::read(frame, 8);
                if raw.is_null() {
                    return Err(Error::new(E_FAIL, "视频硬件帧纹理为空"));
                }
                let texture = ID3D11Texture2D::from_raw_borrowed(&raw)
                    .ok_or_else(|| Error::new(E_FAIL, "视频硬件帧纹理无效"))?;
                let key = (raw as usize, slice as u32);
                if output.input_views.len() > 32 {
                    output.input_views.clear();
                }
                let input = if let Some(view) = output.input_views.get(&key) {
                    Some(view.clone())
                } else {
                    let view_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                        ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                        Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                            Texture2D: D3D11_TEX2D_VPIV {
                                MipSlice: 0,
                                ArraySlice: slice as u32,
                            },
                        },
                        ..Default::default()
                    };
                    let mut input = None;
                    self.video_device.CreateVideoProcessorInputView(
                        texture,
                        &output.enumerator,
                        &view_desc,
                        Some(&mut input),
                    )?;
                    let view = input.ok_or_else(|| Error::new(E_FAIL, "分配视频输入视图失败"))?;
                    output.input_views.insert(key, view.clone());
                    Some(view)
                };
                let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                    Enable: true.into(),
                    pInputSurface: ManuallyDrop::new(input),
                    ..Default::default()
                };
                let result = self.video_context.VideoProcessorBlt(
                    &output.processor,
                    &slot.output,
                    0,
                    std::slice::from_ref(&stream),
                );
                ManuallyDrop::drop(&mut stream.pInputSurface);
                self.context.Flush();
                result
            })();
            if operation.is_err() {
                let _ = slot.mutex.ReleaseSync(0);
                operation?;
            }
            slot.busy.store(true, Ordering::Release);
            slot.mutex.ReleaseSync(1)?;
        }
        Ok(Some(VideoFrame::SharedTexture(SharedVideoFrame {
            slot: slot.clone(),
            size,
            original,
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture_paths() -> (PathBuf, PathBuf) {
        let source =
            PathBuf::from(std::env::var_os("DESKWEAVE_VIDEO_TEST_FILE").expect("set fixture path"));
        let runtime =
            PathBuf::from(std::env::var_os("DESKWEAVE_FFMPEG_DIR").expect("set runtime path"));
        (source, runtime)
    }

    fn inspect_fixture(
        runtime: &Path,
        source: &Path,
        max_fps: u32,
    ) -> Result<(u64, (u32, u32), f64, Duration)> {
        let api = Ffmpeg::load(runtime)?;
        let mut decoder = Decoder::open(
            &api,
            source,
            LUID::default(),
            false,
            DecodePolicy::AllFrames,
        )?;
        let fps = decoder.fps;
        let mut clock = PlaybackClock::new(fps, max_fps);
        let mut frames = 0;
        let mut size = (0, 0);
        while decoder.next()? {
            size = unsafe {
                (
                    ffi::read::<i32>(decoder.frame, 104) as u32,
                    ffi::read::<i32>(decoder.frame, 108) as u32,
                )
            };
            if clock.select(decoder.frame_position()).is_some() {
                frames += 1;
            }
        }
        assert!(frames > 0, "fixture must contain video frames");
        assert!(
            clock.end <= Duration::from_secs(10),
            "use a short fixture, because playback tests cross a complete loop"
        );
        Ok((frames, size, fps, clock.end))
    }

    #[test]
    #[ignore = "requires FFmpeg runtime and a short CFR DESKWEAVE_VIDEO_TEST_FILE"]
    fn native_decoder_loops_pauses_and_stops() -> Result<()> {
        let (source, runtime) = fixture_paths();
        let (loop_frames, original, _, _) = inspect_fixture(&runtime, &source, 60)?;
        let expected_size = output_size(original, (320, 180));
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut player = VideoPlayer::start(
            runtime,
            source,
            None,
            LUID::default(),
            (320, 180),
            60,
            false,
            move || {
                let _ = sender.send(());
            },
        )?;
        // Count the fixture rather than assuming a particular 15-frame file.
        // Two complete loops plus three frames exercise both terminal intervals.
        for _ in 0..loop_frames * 2 + 3 {
            receiver
                .recv_timeout(Duration::from_secs(10))
                .expect("decoder notification");
            if let Some(error) = player.last_error() {
                return Err(Error::new(E_FAIL, error));
            }
            let frame = player.try_take_frame().expect("decoded frame");
            match frame {
                VideoFrame::CpuBgra(frame) => {
                    assert_eq!(frame.size, expected_size);
                    assert_eq!(
                        frame.pixels.len(),
                        expected_size.0 as usize * expected_size.1 as usize * 4
                    );
                }
                VideoFrame::SharedTexture(_) => panic!("zero LUID must use software fallback"),
            }
        }
        player.set_paused(true);
        // At most one in-flight decoded frame may arrive after pausing.
        if receiver.recv_timeout(Duration::from_millis(150)).is_ok() {
            drop(player.try_take_frame());
        }
        assert!(receiver.recv_timeout(Duration::from_millis(150)).is_err());
        player.set_paused(false);
        receiver
            .recv_timeout(Duration::from_secs(2))
            .expect("resumed frame");
        drop(player.try_take_frame());
        let stopped = Instant::now();
        player.stop();
        assert!(stopped.elapsed() < Duration::from_secs(2));
        Ok(())
    }

    #[test]
    #[ignore = "requires FFmpeg and a short >10.5Hz CFR/B-frame DESKWEAVE_VIDEO_TEST_FILE"]
    fn native_playback_has_steady_ten_hz_cadence() -> Result<()> {
        assert_native_ten_hz_cadence(false)
    }

    #[test]
    #[ignore = "requires FFmpeg and a short ~10Hz CFR DESKWEAVE_VIDEO_TEST_FILE"]
    fn native_ten_hz_proxy_keeps_each_frame() -> Result<()> {
        assert_native_ten_hz_cadence(true)
    }

    fn assert_native_ten_hz_cadence(already_ten_hz: bool) -> Result<()> {
        let (source, runtime) = fixture_paths();
        let (loop_frames, _, source_fps, _) = inspect_fixture(&runtime, &source, 10)?;
        if already_ten_hz {
            assert!(
                (source_fps - 10.0).abs() <= 0.5,
                "use a ~10Hz proxy fixture"
            );
        } else {
            assert!(source_fps > 10.5, "use an undecimated source fixture");
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut player = VideoPlayer::start(
            runtime,
            source,
            None,
            LUID::default(),
            (320, 180),
            10,
            false,
            move || {
                let _ = sender.send(Instant::now());
            },
        )?;
        // Include a complete loop boundary as well as at least three seconds of
        // real publications. This checks the worker, not a synthetic sleep loop.
        let samples = loop_frames.max(30) + 4;
        let mut times = Vec::with_capacity(samples as usize);
        for _ in 0..samples {
            let at = receiver
                .recv_timeout(Duration::from_secs(5))
                .expect("paced decoder notification");
            if let Some(error) = player.last_error() {
                return Err(Error::new(E_FAIL, error));
            }
            drop(player.try_take_frame().expect("published video frame"));
            times.push(at);
        }
        let stats = player.stats();
        player.stop();
        let mut gaps: Vec<_> = times
            .windows(2)
            .map(|pair| pair[1].duration_since(pair[0]).as_secs_f64())
            .collect();
        let mean = gaps.iter().sum::<f64>() / gaps.len() as f64;
        gaps.sort_by(f64::total_cmp);
        let p95 = gaps[(gaps.len() - 1) * 95 / 100];
        eprintln!(
            "source={source_fps:.3}Hz mean={mean:.4}s p95={p95:.4}s min={:.4}s max={:.4}s stats={stats:?}",
            gaps[0],
            gaps[gaps.len() - 1]
        );
        // Permit ordinary Windows wake-up jitter, but reject the old ~6Hz
        // NONREF decode path, half-rate proxies, and loop/catch-up bursts.
        assert!((0.095..=0.120).contains(&mean), "mean interval {mean}s");
        assert!(gaps[0] >= 0.075, "catch-up/loop burst: {}s", gaps[0]);
        assert!(p95 <= 0.150, "cadence p95 {p95}s");
        assert!(gaps[gaps.len() - 1] <= 0.230, "long publication gap");
        assert_eq!(stats.stream_fps_milli, (source_fps * 1000.0).round() as u32);
        assert!(stats.published_frames >= samples);
        assert!(stats.decoded_frames >= stats.published_frames);
        assert_eq!(
            stats.busy_drops, 0,
            "software frames never occupy shared slots"
        );
        assert_eq!(
            stats.mailbox_replaced_frames, 0,
            "test drains every notification"
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires FFmpeg and a short CFR/B-frame DESKWEAVE_VIDEO_TEST_FILE"]
    fn native_all_frames_decode_does_not_discard_b_frames() -> Result<()> {
        let (source, runtime) = fixture_paths();
        let api = Ffmpeg::load(&runtime)?;
        let mut decoder = Decoder::open(
            &api,
            &source,
            LUID::default(),
            false,
            DecodePolicy::AllFrames,
        )?;
        let mut first = None;
        let mut last = 0.0;
        let mut frames = 0u64;
        while decoder.next()? {
            let position = decoder.frame_position().expect("CFR fixture needs PTS");
            first.get_or_insert(position);
            last = position;
            frames += 1;
        }
        let expected = ((last - first.expect("fixture frames")) * decoder.fps).round() as u64 + 1;
        assert_eq!(
            frames, expected,
            "every CFR frame, including B-frames, must decode"
        );
        assert!(!decoder.temporal_filter_active());
        assert!(!decoder.temporal_filter_fell_back());
        Ok(())
    }

    #[test]
    fn output_clocks_are_uniform_for_common_source_and_target_rates() {
        for source_fps in [24.0, 25.0, 30_000.0 / 1001.0, 30.0, 60.0] {
            for max_fps in [10, 20, 30] {
                let mut clock = PlaybackClock::new(source_fps, max_fps);
                let frame_count = (source_fps * 10.0).ceil() as u64;
                let due: Vec<_> = (0..frame_count)
                    .filter_map(|frame| clock.select(Some(500.0 + frame as f64 / source_fps)))
                    .collect();
                let decimated = source_fps > max_fps as f64 + 0.5;
                let expected = if decimated {
                    max_fps as usize * 10
                } else {
                    frame_count as usize
                };
                assert_eq!(due.len(), expected, "{source_fps} -> {max_fps}");
                assert_eq!(due[0], Duration::ZERO);
                let interval = 1.0
                    / if decimated {
                        max_fps as f64
                    } else {
                        source_fps
                    };
                for pair in due.windows(2) {
                    assert!(
                        ((pair[1] - pair[0]).as_secs_f64() - interval).abs() <= 0.000_000_002,
                        "{source_fps} -> {max_fps}: {:?}",
                        pair
                    );
                }
            }
        }
    }

    #[test]
    fn near_target_proxies_bypass_timestamp_bins() {
        for source_fps in [9.999, 10.0, 10.5] {
            let mut clock = PlaybackClock::new(source_fps, 10);
            let positions = [0.0, 0.0999, 0.2001, 0.2999, 0.4001, 0.4999, 0.6001];
            let due: Vec<_> = positions
                .into_iter()
                .filter_map(|position| clock.select(Some(position)))
                .collect();
            assert!(!clock.decimate);
            assert_eq!(due.len(), positions.len());
            for (actual, expected) in due.into_iter().zip(positions) {
                assert!((actual.as_secs_f64() - expected).abs() < 0.000_000_002);
            }
        }
        assert!(PlaybackClock::new(10.5001, 10).decimate);
    }

    #[test]
    fn near_target_duplicate_timestamps_are_paced_without_dropping_frames() {
        let mut clock = PlaybackClock::new(10.0, 10);
        let due: Vec<_> = [0.0, 0.0, 0.1, 0.2]
            .into_iter()
            .filter_map(|position| clock.select(Some(position)))
            .collect();
        assert_eq!(due, [0, 100, 200, 300].map(Duration::from_millis).to_vec());
    }

    #[test]
    fn loop_boundary_retains_a_full_terminal_frame_interval() {
        for source_fps in [10.0, 24.0, 25.0, 30_000.0 / 1001.0, 30.0, 60.0] {
            for frame_count in [1, 2, 14, 15, 96] {
                let mut clock = PlaybackClock::new(source_fps, 10);
                let last_due = (0..frame_count)
                    .filter_map(|frame| clock.select(Some(frame as f64 / source_fps)))
                    .last()
                    .expect("first frame always selected");
                let interval = if clock.decimate {
                    0.1
                } else {
                    1.0 / source_fps
                };
                assert!((clock.end - last_due).as_secs_f64() + 0.000_000_002 >= interval);
                assert!(clock.end.as_secs_f64() + 0.000_000_002 >= frame_count as f64 / source_fps);
                let next_first = PlaybackClock::new(source_fps, 10)
                    .select(Some(0.0))
                    .unwrap();
                assert!(
                    (clock.end + next_first - last_due).as_secs_f64() + 0.000_000_002 >= interval
                );
            }
        }
    }

    #[test]
    fn decode_stalls_rebase_and_bound_cfr_catch_up_to_half_an_interval() {
        let due = Duration::from_millis(200);
        let stalled_elapsed = Duration::from_millis(475);
        let interval = Duration::from_millis(100);
        let rebase = pacing_rebase(stalled_elapsed, due, interval);
        assert_eq!(rebase, Duration::from_millis(275));
        let next_deadline = rebase + Duration::from_millis(300);
        assert_eq!(next_deadline - stalled_elapsed, Duration::from_millis(100));
        assert_eq!(
            pacing_rebase(Duration::from_millis(199), due, interval),
            Duration::ZERO
        );
        assert_eq!(
            pacing_rebase(Duration::from_millis(215), due, interval),
            Duration::ZERO
        );
        assert_eq!(
            pacing_rebase(Duration::from_millis(249), due, interval),
            Duration::ZERO
        );
        assert_eq!(
            pacing_rebase(Duration::from_millis(250), due, interval),
            Duration::from_millis(50)
        );
        assert_eq!(
            pacing_rebase(Duration::from_millis(299), due, interval),
            Duration::from_millis(99)
        );
        assert_eq!(
            pacing_rebase(Duration::from_millis(300), due, interval),
            interval
        );
        for completed_ms in 200..=475 {
            let completed = Duration::from_millis(completed_ms);
            let rebase = pacing_rebase(completed, due, interval);
            let next = due + interval + rebase;
            let next_gap = next - completed;
            assert!(next_gap >= interval / 2, "completion at {completed_ms}ms");
            if completed_ms >= 250 {
                assert_eq!(next_gap, interval, "stall at {completed_ms}ms");
            }
        }
        // Pause extends the epoch, not the source position or remaining delay.
        let pause = Duration::from_secs(7);
        assert_eq!(
            (next_deadline + pause) - (stalled_elapsed + pause),
            Duration::from_millis(100)
        );
    }

    #[test]
    fn missing_timestamps_continue_from_sparse_source_time() {
        let mut source = SourceClock::new(10.0);
        for (position, expected) in [
            (None, 0.0),
            (Some(500.0), 0.1),
            (Some(500.5), 0.6),
            (None, 0.7),
            (Some(f64::NAN), 0.8),
            (Some(499.0), 0.9),
        ] {
            assert!((source.seconds(position) - expected).abs() < 0.000_001);
        }
    }

    #[test]
    fn timestamp_bins_keep_requested_frame_rate_without_divisor_rounding() {
        for (source_fps, target_fps, expected) in
            [(30, 24, 24), (60, 30, 30), (24, 24, 24), (50, 30, 30)]
        {
            let mut last_tick = -1;
            let mut emitted = 0;
            for frame in 0..source_fps {
                let tick = frame_tick(frame as f64 / source_fps as f64, target_fps);
                if tick > last_tick {
                    last_tick = tick;
                    emitted += 1;
                }
            }
            assert_eq!(emitted, expected);
        }
    }

    #[test]
    fn hvcc_temporal_layers_use_the_packed_byte_21() {
        let mut extra = [0u8; 23];
        extra[0] = 1;
        extra[13] = 0xf0;
        extra[21] = (5 << 3) | 3;
        assert_eq!(parse_hvcc(&extra), Some((4, 5)));
        assert_eq!(parse_hvcc(&extra[..22]), None);
        extra[0] = 0;
        assert_eq!(parse_hvcc(&extra), None);
        assert_eq!(temporal_layer_limit(239.76, 24, 5), Some(1));
        assert_eq!(temporal_layer_limit(239.76, 30, 5), Some(1));
        assert_eq!(temporal_layer_limit(239.76, 60, 5), Some(2));
        assert_eq!(temporal_layer_limit(24.0, 24, 1), None);
        assert_eq!(temporal_layer_limit(30.0, 60, 3), None);
        assert_eq!(temporal_layer_limit(f64::NAN, 24, 5), None);
    }

    #[test]
    fn temporal_filter_is_live_only_and_requires_twice_the_requested_rate() {
        assert_eq!(DecodePolicy::AllFrames.temporal_layer(240.0, 5), None);
        let live = DecodePolicy::Live { max_fps: 10 };
        assert_eq!(live.temporal_layer(19.999, 2), None);
        assert_eq!(live.temporal_layer(20.0, 2), Some(0));
        assert_eq!(live.temporal_layer(30.0, 1), None);
        assert_eq!(live.temporal_layer(f64::NAN, 5), None);
        assert_eq!(live.temporal_layer(f64::INFINITY, 5), None);
        assert_eq!(
            DecodePolicy::Live { max_fps: 20 }.temporal_layer(30.0, 3),
            None
        );
    }

    #[test]
    fn temporal_filter_runtime_guard_requires_three_consecutive_large_pts_gaps() {
        let mut guard = TemporalFilterGuard::new(240.0, 10);
        for pts in [0.0, 0.16, 0.32, 0.48] {
            assert!(
                !guard.observe_frame(Some(pts)),
                "the 1.6/frame threshold is inclusive"
            );
        }
        assert!(!guard.observe_frame(Some(0.65)));
        assert!(!guard.observe_frame(Some(0.82)));
        // A healthy interval cancels an incomplete failure window.
        assert!(!guard.observe_frame(Some(0.92)));
        assert!(!guard.observe_frame(Some(1.10)));
        assert!(!guard.observe_frame(Some(1.28)));
        assert!(guard.observe_frame(Some(1.46)));
        guard.rewind();
        assert!(!guard.observe_frame(Some(0.0)));
        assert!(!guard.observe_frame(Some(0.2)));
        assert!(!guard.observe_frame(Some(0.4)));
        assert!(guard.observe_frame(Some(0.6)));
    }

    #[test]
    fn temporal_filter_recovers_from_no_output_or_missing_timestamps() {
        let mut guard = TemporalFilterGuard::new(60.0, 10);
        assert!(!guard.skipping_packet(Some(0.0)));
        assert!(!guard.skipping_packet(Some(0.2)));
        assert!(!guard.skipping_packet(Some(0.4)));
        assert!(
            guard.skipping_packet(Some(0.6)),
            "starved decoder must forward a packet"
        );
        let mut guard = TemporalFilterGuard::new(60.0, 10);
        for _ in 0..guard.max_skipped_packets {
            assert!(!guard.skipping_packet(None));
        }
        assert!(
            guard.skipping_packet(None),
            "packet budget also works without PTS"
        );
        assert!(TemporalFilterGuard::new(60.0, 10).observe_frame(None));
    }

    #[test]
    fn mailbox_stats_distinguish_publication_from_replacement() {
        let notifications = Arc::new(AtomicU64::new(0));
        let notified = notifications.clone();
        let playback = Playback {
            state: Mutex::new(PlaybackState::default()),
            wake: Condvar::new(),
            latest: Mutex::new(None),
            error: Mutex::new(None),
            hardware: AtomicBool::new(false),
            stats: PlaybackStats::default(),
            notify: Box::new(move || {
                notified.fetch_add(1, Ordering::Relaxed);
            }),
        };
        let pool = Arc::new(Mutex::new(Vec::new()));
        let frame = || {
            VideoFrame::CpuBgra(CpuVideoFrame {
                pixels: vec![0; 4],
                size: (1, 1),
                original: (1, 1),
                pool: pool.clone(),
            })
        };
        playback.publish(frame());
        playback.publish(frame());
        assert_eq!(notifications.load(Ordering::Relaxed), 1);
        assert_eq!(playback.stats.snapshot().published_frames, 2);
        assert_eq!(playback.stats.snapshot().mailbox_replaced_frames, 1);
        drop(playback.latest.lock().unwrap().take());
        playback.publish(frame());
        assert_eq!(notifications.load(Ordering::Relaxed), 2);
        assert_eq!(playback.stats.snapshot().published_frames, 3);
        assert_eq!(playback.stats.snapshot().mailbox_replaced_frames, 1);
        assert_eq!(playback.stats.snapshot().busy_drops, 0);
    }

    #[test]
    fn hevc_packet_filter_preserves_dependencies_and_bad_headers() {
        let packet = |kind: u8, tid: u8| vec![0, 0, 0, 3, kind << 1, tid + 1, 0x80];
        for kind in [0, 2, 4, 6, 8] {
            assert!(should_drop_hevc_packet(&packet(kind, 4), 4, 1, 4));
            assert!(!should_drop_hevc_packet(&packet(kind, 1), 4, 1, 4));
            assert!(!should_drop_hevc_packet(&packet(kind, 3), 4, 1, 4));
        }
        for kind in [1, 3, 5, 7, 9, 10, 15, 16, 19, 21, 23, 32, 33, 34, 39] {
            assert!(!should_drop_hevc_packet(&packet(kind, 4), 4, 1, 4));
        }
        let mut combined = packet(2, 4);
        combined.extend_from_slice(&packet(4, 4));
        assert!(should_drop_hevc_packet(&combined, 4, 1, 4));
        combined.extend_from_slice(&packet(1, 0));
        assert!(!should_drop_hevc_packet(&combined, 4, 1, 4));
        let mut multilayer = packet(2, 4);
        multilayer[5] |= 1 << 3;
        assert!(!should_drop_hevc_packet(&multilayer, 4, 1, 4));
        for data in [
            vec![],
            vec![0, 0, 0],
            vec![0, 0, 0, 8, 6, 5],
            vec![0, 0, 0, 1, 6],
            vec![0, 0, 0, 2, 6, 0],
        ] {
            assert!(!should_drop_hevc_packet(&data, 4, 1, 4));
        }
        assert!(!should_drop_hevc_packet(&packet(2, 4), 0, 1, 4));
        assert!(should_drop_hevc_packet(&[2, 4, 5], 1, 1, 4));
    }

    #[test]
    fn video_upload_size_preserves_aspect_and_never_upscales() {
        assert_eq!(output_size((3840, 2160), (1920, 1080)), (1920, 1080));
        assert_eq!(output_size((1080, 1920), (1920, 1080)), (608, 1080));
        assert_eq!(output_size((640, 360), (1920, 1080)), (640, 360));
    }
}
