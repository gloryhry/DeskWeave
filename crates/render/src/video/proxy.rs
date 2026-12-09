//! Optional, hardware-encoded playback proxies. Call on a background worker;
//! cancellation never publishes a partially written MP4.
use super::{
    ffi::{self, EncoderApi, Ffmpeg, Opaque, Rational},
    player::{DecodePolicy, Decoder, Hardware, SourceClock},
};
use std::{
    ffi::{CString, c_void},
    mem::ManuallyDrop,
    path::{Path, PathBuf},
    ptr,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use windows::{
    Win32::{
        Foundation::{E_FAIL, LUID, RECT},
        Graphics::{Direct3D11::*, Dxgi::Common::*},
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
    },
    core::{Error, Interface, Result},
};

// Source and mode changes can start a new worker before cancellation has
// finished in the old one. Serialize ownership of all .mp4.pending files.
static PROXY_WORKER: Mutex<()> = Mutex::new(());

/// Bounds and encoding settings for a low-power playback proxy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProxyProfile {
    pub max_width: u32,
    pub max_height: u32,
    pub fps: i32,
    pub bitrate: i64,
    pub gop: i32,
}
impl ProxyProfile {
    /// Prefer full-HD detail with a lower frame rate.
    pub const ECO_QUALITY: Self = Self {
        max_width: 1920,
        max_height: 1080,
        fps: 10,
        bitrate: 4_000_000,
        gop: 20,
    };
    /// Prefer smoother motion within a 720p frame.
    pub const ECO_SMOOTH: Self = Self {
        max_width: 1280,
        max_height: 720,
        fps: 20,
        bitrate: 3_500_000,
        gop: 40,
    };
}

struct Com;
impl Com {
    fn initialize() -> Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        Ok(Self)
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

// Keep the optional encoder independent of extra windows crate features.
#[link(name = "kernel32")]
unsafe extern "system" {
    #[link_name = "GetCurrentThread"]
    fn current_thread() -> *mut c_void;
    #[link_name = "GetThreadPriority"]
    fn thread_priority(thread: *mut c_void) -> i32;
    #[link_name = "SetThreadPriority"]
    fn set_thread_priority(thread: *mut c_void, priority: i32) -> i32;
}
struct WorkerPriority(Option<i32>);
impl WorkerPriority {
    fn lower() -> Result<Self> {
        unsafe {
            let thread = current_thread();
            let previous = thread_priority(thread);
            if previous == i32::MAX {
                return Err(Error::from_thread());
            }
            if previous > -1 {
                if set_thread_priority(thread, -1) == 0 {
                    return Err(Error::from_thread());
                }
                Ok(Self(Some(previous)))
            } else {
                Ok(Self(None))
            }
        }
    }
}
impl Drop for WorkerPriority {
    fn drop(&mut self) {
        if let Some(previous) = self.0 {
            unsafe {
                let _ = set_thread_priority(current_thread(), previous);
            }
        }
    }
}

/// Returns true only after a completed proxy has been closed and renamed to
/// `destination`. False means the source is already inexpensive or was cancelled.
/// Only Media Foundation encoders explicitly configured for hardware are used.
pub fn build_low_power_proxy(
    runtime: &Path,
    source: &Path,
    destination: &Path,
    adapter: LUID,
    profile: ProxyProfile,
    cancel: &AtomicBool,
) -> Result<bool> {
    if cancel.load(Ordering::Acquire) {
        return Ok(false);
    }
    if profile.max_width < 2
        || profile.max_height < 2
        || profile.fps <= 0
        || profile.bitrate <= 0
        || profile.gop <= 0
    {
        return Err(Error::new(E_FAIL, "视频代理配置无效"));
    }
    let _worker = PROXY_WORKER
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if cancel.load(Ordering::Acquire) {
        return Ok(false);
    }
    let _com = Com::initialize()?;
    let _priority = WorkerPriority::lower()?;
    let api = Ffmpeg::load(runtime)?;
    match build_attempt(&api, source, destination, adapter, profile, cancel, true) {
        // A decoder or GPU conversion failure can be retried through CPU decode
        // and swscale. Encoding remains hardware-only in either attempt.
        Err(BuildFailure::Decode(_)) if !cancel.load(Ordering::Acquire) => {
            build_attempt(&api, source, destination, adapter, profile, cancel, false)
                .map_err(BuildFailure::into_error)
        }
        result => result.map_err(BuildFailure::into_error),
    }
}

enum BuildFailure {
    Decode(Error),
    Encode(Error),
}
impl BuildFailure {
    fn into_error(self) -> Error {
        match self {
            Self::Decode(error) | Self::Encode(error) => error,
        }
    }
}

fn build_attempt(
    api: &Ffmpeg,
    source: &Path,
    destination: &Path,
    adapter: LUID,
    profile: ProxyProfile,
    cancel: &AtomicBool,
    hardware: bool,
) -> std::result::Result<bool, BuildFailure> {
    let mut decoder = Decoder::open(api, source, adapter, hardware, DecodePolicy::AllFrames)
        .map_err(BuildFailure::Decode)?;
    if cancel.load(Ordering::Acquire) {
        return Ok(false);
    }
    if !decoder.next().map_err(BuildFailure::Decode)? {
        return Err(BuildFailure::Decode(Error::new(
            E_FAIL,
            "视频没有可转换的画面",
        )));
    }
    let original = source_size(decoder.frame).map_err(BuildFailure::Decode)?;
    if !needs_proxy(original, decoder.fps, profile) {
        return Ok(false);
    }
    let encoder_api = api.encoder.as_ref().ok_or_else(|| {
        BuildFailure::Encode(Error::new(E_FAIL, "视频组件不支持可选的硬件代理编码接口"))
    })?;
    let size = proxy_size(original, profile);
    let pending = PendingOutput::new(destination).map_err(BuildFailure::Encode)?;
    let mut encoder = Encoder::open(api, encoder_api, &pending.path, size, profile)
        .map_err(BuildFailure::Encode)?;
    let mut gpu_output: Option<Nv12Readback> = None;
    let mut clock = FrameClock::new(decoder.fps, profile.fps);
    loop {
        if cancel.load(Ordering::Acquire) {
            return Ok(false);
        }
        let current_size = source_size(decoder.frame).map_err(BuildFailure::Decode)?;
        let (format, pts) = unsafe {
            let best: i64 = ffi::read(decoder.frame, 304);
            (
                ffi::read::<i32>(decoder.frame, 116),
                if best == ffi::NOPTS {
                    ffi::read::<i64>(decoder.frame, 136)
                } else {
                    best
                },
            )
        };
        let position = (pts != ffi::NOPTS).then(|| decoder.time_base.seconds(pts));
        if let Some(output_pts) = clock.select(position) {
            encoder.make_writable().map_err(BuildFailure::Encode)?;
            if format == ffi::D3D11 {
                let hw = decoder.hardware.as_ref().ok_or_else(|| {
                    BuildFailure::Decode(Error::new(E_FAIL, "缺少视频硬件转换上下文"))
                })?;
                if gpu_output
                    .as_ref()
                    .is_none_or(|output| output.original != current_size)
                {
                    gpu_output = Some(
                        Nv12Readback::new(hw, current_size, size, profile.fps)
                            .map_err(BuildFailure::Decode)?,
                    );
                }
                gpu_output
                    .as_ref()
                    .expect("NV12 output initialized")
                    .convert(hw, decoder.frame, encoder.frame)
                    .map_err(BuildFailure::Decode)?;
            } else {
                convert_cpu(&mut decoder, encoder.frame, current_size, size, format)
                    .map_err(BuildFailure::Decode)?;
            }
            encoder.submit(output_pts).map_err(BuildFailure::Encode)?;
        }
        if !decoder.next().map_err(BuildFailure::Decode)? {
            break;
        }
    }
    if cancel.load(Ordering::Acquire) {
        return Ok(false);
    }
    encoder
        .finish(clock.end_tick)
        .map_err(BuildFailure::Encode)?;
    if cancel.load(Ordering::Acquire) {
        return Ok(false);
    }
    pending.publish(destination).map_err(BuildFailure::Encode)?;
    Ok(true)
}

fn source_size(frame: *const Opaque) -> Result<(u32, u32)> {
    let (width, height) = unsafe { (ffi::read::<i32>(frame, 104), ffi::read::<i32>(frame, 108)) };
    if width < 2
        || height < 2
        || width > 16384
        || height > 16384
        || width as u64 * height as u64 > 120_000_000
    {
        return Err(Error::new(E_FAIL, "视频画面尺寸超出代理支持范围"));
    }
    Ok((width as u32, height as u32))
}

fn needs_proxy(size: (u32, u32), fps: f64, profile: ProxyProfile) -> bool {
    size.0 > profile.max_width || size.1 > profile.max_height || fps > profile.fps as f64 + 0.5
}

fn proxy_size(original: (u32, u32), profile: ProxyProfile) -> (u32, u32) {
    let scale = (profile.max_width as f64 / original.0 as f64)
        .min(profile.max_height as f64 / original.1 as f64)
        .min(1.0);
    let even = |value: u32| ((value as f64 * scale).round() as u32 & !1).max(2);
    (even(original.0), even(original.1))
}

/// Selecting by timestamp bins removes excess frames without compressing the
/// timeline. Missing timestamps advance from the previous source position, not
/// from a dense frame count that would compress earlier real timestamp gaps.
struct FrameClock {
    source: SourceClock,
    source_interval: f64,
    target_fps: f64,
    last_tick: i64,
    end_tick: i64,
}
impl FrameClock {
    fn new(fps: f64, target_fps: i32) -> Self {
        Self {
            source: SourceClock::new(fps),
            source_interval: 1.0
                / if fps.is_finite() && fps > 0.0 {
                    fps
                } else {
                    30.0
                },
            target_fps: target_fps as f64,
            last_tick: -1,
            end_tick: 0,
        }
    }
    fn select(&mut self, position: Option<f64>) -> Option<i64> {
        let seconds = self.source.seconds(position);
        let tick = (seconds * self.target_fps + 0.000_001).floor() as i64;
        let end = ((seconds + self.source_interval) * self.target_fps - 0.000_001).ceil() as i64;
        self.end_tick = self.end_tick.max(end).max(tick.saturating_add(1));
        if tick <= self.last_tick {
            None
        } else {
            self.last_tick = tick;
            Some(tick)
        }
    }
}

struct PendingOutput {
    path: PathBuf,
    published: bool,
}
impl PendingOutput {
    fn new(destination: &Path) -> Result<Self> {
        let path = destination.with_extension("mp4.pending");
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)
                .map_err(|error| Error::new(E_FAIL, format!("创建代理目录失败：{error}")))?;
        }
        Ok(Self {
            path,
            published: false,
        })
    }
    fn publish(mut self, destination: &Path) -> Result<()> {
        std::fs::rename(&self.path, destination)
            .map_err(|error| Error::new(E_FAIL, format!("保存视频代理失败：{error}")))?;
        self.published = true;
        Ok(())
    }
}
impl Drop for PendingOutput {
    fn drop(&mut self) {
        if !self.published {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

struct Encoder<'a> {
    api: &'a Ffmpeg,
    encoder_api: &'a EncoderApi,
    codec: *mut Opaque,
    format: *mut Opaque,
    stream: *mut Opaque,
    frame: *mut Opaque,
    packet: *mut Opaque,
    pending_packet: *mut Opaque,
    has_pending_packet: bool,
    time_base: Rational,
}
impl<'a> Encoder<'a> {
    fn open(
        api: &'a Ffmpeg,
        encoder_api: &'a EncoderApi,
        path: &Path,
        size: (u32, u32),
        profile: ProxyProfile,
    ) -> Result<Self> {
        let mut encoder = Self {
            api,
            encoder_api,
            codec: ptr::null_mut(),
            format: ptr::null_mut(),
            stream: ptr::null_mut(),
            frame: ptr::null_mut(),
            packet: ptr::null_mut(),
            pending_packet: ptr::null_mut(),
            has_pending_packet: false,
            time_base: Rational {
                num: 1,
                den: profile.fps,
            },
        };
        let path = CString::new(path.to_string_lossy().as_bytes())
            .map_err(|_| Error::new(E_FAIL, "视频代理路径无效"))?;
        unsafe {
            api.check(
                (encoder_api.alloc_output)(
                    &mut encoder.format,
                    ptr::null(),
                    c"mp4".as_ptr(),
                    path.as_ptr(),
                ),
                "创建 MP4 代理失败",
            )?;
            if encoder.format.is_null() {
                return Err(Error::new(E_FAIL, "MP4 代理上下文为空"));
            }
            let output_format: *const Opaque = ffi::read(encoder.format, 16);
            if output_format.is_null() {
                return Err(Error::new(E_FAIL, "MP4 输出格式为空"));
            }
            let format_flags: i32 = ffi::read(output_format, 44);
            let mut failures = Vec::new();
            for name in [c"h264_mf", c"hevc_mf"] {
                let codec = (encoder_api.find_encoder)(name.as_ptr());
                if codec.is_null() {
                    failures.push(format!("{}：运行时没有提供", name.to_string_lossy()));
                    continue;
                }
                encoder.codec = (api.alloc_context)(codec);
                if encoder.codec.is_null() {
                    return Err(Error::new(E_FAIL, "分配视频硬件编码器失败"));
                }
                ffi::write(encoder.codec, 56, profile.bitrate);
                ffi::write(encoder.codec, 84, encoder.time_base);
                ffi::write(
                    encoder.codec,
                    100,
                    Rational {
                        num: profile.fps,
                        den: 1,
                    },
                );
                ffi::write(encoder.codec, 112, size.0 as i32);
                ffi::write(encoder.codec, 116, size.1 as i32);
                ffi::write(encoder.codec, 136, ffi::NV12);
                ffi::write(encoder.codec, 200, 0i32);
                ffi::write(encoder.codec, 332, profile.gop);
                if format_flags & ffi::AVFMT_GLOBALHEADER != 0 {
                    let flags: i32 = ffi::read(encoder.codec, 64);
                    ffi::write(encoder.codec, 64, flags | ffi::GLOBAL_HEADER);
                }
                let private: *mut Opaque = ffi::read(encoder.codec, 32);
                // MF defaults can select a software MFT. Never open an encoder
                // unless hardware-only selection was explicitly accepted.
                let hardware_option = if private.is_null() {
                    -1
                } else {
                    (encoder_api.opt_set)(private, c"hw_encoding".as_ptr(), c"1".as_ptr(), 0)
                };
                let opened = if hardware_option < 0 {
                    hardware_option
                } else {
                    (api.open_codec)(encoder.codec, codec, ptr::null_mut())
                };
                if opened >= 0 {
                    break;
                }
                let context = format!(
                    "{} {}失败",
                    name.to_string_lossy(),
                    if hardware_option < 0 {
                        "设置硬件编码模式"
                    } else {
                        "启动硬件编码器"
                    }
                );
                if let Err(error) = api.check(opened, &context) {
                    failures.push(error.to_string());
                }
                (api.free_context)(&mut encoder.codec);
            }
            if encoder.codec.is_null() {
                return Err(Error::new(
                    E_FAIL,
                    format!(
                        "未发现可用的 Media Foundation 硬件编码器：{}",
                        failures.join("；")
                    ),
                ));
            }
            encoder.stream = (encoder_api.new_stream)(encoder.format, ptr::null());
            if encoder.stream.is_null() {
                return Err(Error::new(E_FAIL, "创建代理视频轨道失败"));
            }
            let parameters: *mut Opaque = ffi::read(encoder.stream, 16);
            if parameters.is_null() {
                return Err(Error::new(E_FAIL, "代理视频参数为空"));
            }
            api.check(
                (encoder_api.parameters_from_context)(parameters, encoder.codec),
                "设置代理视频参数失败",
            )?;
            ffi::write(encoder.stream, 32, encoder.time_base);
            if format_flags & ffi::AVFMT_NOFILE == 0 {
                let mut io = ptr::null_mut();
                let opened = (encoder_api.io_open)(&mut io, path.as_ptr(), ffi::AVIO_WRITE);
                ffi::write(encoder.format, 32, io);
                api.check(opened, "打开代理输出文件失败")?;
            }
            api.check(
                (encoder_api.write_header)(encoder.format, ptr::null_mut()),
                "写入代理 MP4 文件头失败",
            )?;
            encoder.frame = (api.frame_alloc)();
            encoder.packet = (api.packet_alloc)();
            encoder.pending_packet = (api.packet_alloc)();
            if encoder.frame.is_null()
                || encoder.packet.is_null()
                || encoder.pending_packet.is_null()
            {
                return Err(Error::new(E_FAIL, "分配视频代理编码帧失败"));
            }
            ffi::write(encoder.frame, 104, size.0 as i32);
            ffi::write(encoder.frame, 108, size.1 as i32);
            ffi::write(encoder.frame, 116, ffi::NV12);
            api.check(
                (encoder_api.frame_get_buffer)(encoder.frame, 32),
                "分配 NV12 编码缓冲失败",
            )?;
        }
        Ok(encoder)
    }
    fn make_writable(&self) -> Result<()> {
        self.api.check(
            unsafe { (self.encoder_api.frame_make_writable)(self.frame) },
            "准备 NV12 编码缓冲失败",
        )
    }
    fn submit(&mut self, pts: i64) -> Result<()> {
        unsafe {
            ffi::write(self.frame, 136, pts);
            let mut sent = (self.encoder_api.send_frame)(self.codec, self.frame);
            if sent == ffi::AGAIN {
                self.drain(false)?;
                sent = (self.encoder_api.send_frame)(self.codec, self.frame);
            }
            self.api.check(sent, "提交代理编码帧失败")?;
        }
        self.drain(false)
    }
    fn drain(&mut self, flushing: bool) -> Result<()> {
        loop {
            let received = unsafe { (self.encoder_api.receive_packet)(self.codec, self.packet) };
            if received == ffi::EOF {
                return Ok(());
            }
            if received == ffi::AGAIN {
                return if flushing {
                    Err(Error::new(E_FAIL, "硬件编码器排空时未完成输出"))
                } else {
                    Ok(())
                };
            }
            self.api.check(received, "读取代理编码包失败")?;
            if self.has_pending_packet {
                let duration = unsafe {
                    let previous: i64 = ffi::read(self.pending_packet, 8);
                    let next: i64 = ffi::read(self.packet, 8);
                    if previous != ffi::NOPTS && next != ffi::NOPTS {
                        next.saturating_sub(previous).max(1)
                    } else {
                        1
                    }
                };
                self.write_pending(duration)?;
            }
            std::mem::swap(&mut self.packet, &mut self.pending_packet);
            self.has_pending_packet = true;
        }
    }
    fn write_pending(&mut self, duration: i64) -> Result<()> {
        unsafe {
            ffi::write(self.pending_packet, 64, duration.max(1));
            ffi::write(self.pending_packet, 36, 0i32);
            let output_time_base = ffi::read(self.stream, 32);
            (self.encoder_api.packet_rescale_ts)(
                self.pending_packet,
                self.time_base,
                output_time_base,
            );
            let written = (self.encoder_api.write_packet)(self.format, self.pending_packet);
            (self.api.packet_unref)(self.pending_packet);
            self.has_pending_packet = false;
            self.api.check(written, "写入代理视频数据失败")
        }
    }
    fn finish(mut self, end_tick: i64) -> Result<()> {
        unsafe {
            let mut sent = (self.encoder_api.send_frame)(self.codec, ptr::null());
            if sent == ffi::AGAIN {
                self.drain(false)?;
                sent = (self.encoder_api.send_frame)(self.codec, ptr::null());
            }
            self.api.check(sent, "排空代理编码器失败")?;
        }
        self.drain(true)?;
        if self.has_pending_packet {
            let pts: i64 = unsafe { ffi::read(self.pending_packet, 8) };
            let duration = if pts == ffi::NOPTS {
                1
            } else {
                end_tick.saturating_sub(pts).max(1)
            };
            self.write_pending(duration)?;
        }
        self.api.check(
            unsafe { (self.encoder_api.write_trailer)(self.format) },
            "完成代理 MP4 文件失败",
        )?;
        self.close_io()
    }
    fn close_io(&mut self) -> Result<()> {
        if self.format.is_null() {
            return Ok(());
        }
        unsafe {
            let mut io: *mut Opaque = ffi::read(self.format, 32);
            if io.is_null() {
                return Ok(());
            }
            let result = (self.encoder_api.io_close)(&mut io);
            ffi::write(self.format, 32, io);
            self.api.check(result, "关闭代理 MP4 文件失败")
        }
    }
}
impl Drop for Encoder<'_> {
    fn drop(&mut self) {
        let _ = self.close_io();
        unsafe {
            if !self.frame.is_null() {
                (self.api.frame_free)(&mut self.frame);
            }
            if !self.packet.is_null() {
                (self.api.packet_free)(&mut self.packet);
            }
            if !self.pending_packet.is_null() {
                (self.api.packet_free)(&mut self.pending_packet);
            }
            if !self.codec.is_null() {
                (self.api.free_context)(&mut self.codec);
            }
            if !self.format.is_null() {
                (self.encoder_api.free_output)(self.format);
            }
        }
    }
}

fn convert_cpu(
    decoder: &mut Decoder<'_>,
    destination: *mut Opaque,
    original: (u32, u32),
    size: (u32, u32),
    format: i32,
) -> Result<()> {
    unsafe {
        decoder.sws = (decoder.api.sws_context)(
            decoder.sws,
            original.0 as i32,
            original.1 as i32,
            format,
            size.0 as i32,
            size.1 as i32,
            ffi::NV12,
            2,
            ptr::null(),
            ptr::null(),
            ptr::null(),
        );
        if decoder.sws.is_null() {
            return Err(Error::new(E_FAIL, "初始化代理 NV12 颜色转换失败"));
        }
        let source_data: [*const u8; 8] = ffi::read(decoder.frame, 0);
        let source_stride: [i32; 8] = ffi::read(decoder.frame, 64);
        let destination_data: [*mut u8; 8] = ffi::read(destination, 0);
        let destination_stride: [i32; 8] = ffi::read(destination, 64);
        let rows = (decoder.api.sws_scale)(
            decoder.sws,
            source_data.as_ptr(),
            source_stride.as_ptr(),
            0,
            original.1 as i32,
            destination_data.as_ptr(),
            destination_stride.as_ptr(),
        );
        decoder.api.check(rows, "转换代理 NV12 画面失败")?;
        if rows != size.1 as i32 {
            return Err(Error::new(E_FAIL, "代理 NV12 画面转换不完整"));
        }
    }
    Ok(())
}

struct Nv12Readback {
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    texture: ID3D11Texture2D,
    staging: ID3D11Texture2D,
    output: ID3D11VideoProcessorOutputView,
    original: (u32, u32),
    size: (u32, u32),
}
impl Nv12Readback {
    fn new(hw: &Hardware, original: (u32, u32), size: (u32, u32), fps: i32) -> Result<Self> {
        unsafe {
            let description = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: DXGI_RATIONAL {
                    Numerator: fps as u32,
                    Denominator: 1,
                },
                InputWidth: original.0,
                InputHeight: original.1,
                OutputFrameRate: DXGI_RATIONAL {
                    Numerator: fps as u32,
                    Denominator: 1,
                },
                OutputWidth: size.0,
                OutputHeight: size.1,
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            };
            let enumerator = hw
                .video_device
                .CreateVideoProcessorEnumerator(&description)?;
            let processor = hw.video_device.CreateVideoProcessor(&enumerator, 0)?;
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
            hw.video_context.VideoProcessorSetStreamFrameFormat(
                &processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            hw.video_context
                .VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            hw.video_context
                .VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&src));
            hw.video_context
                .VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&dst));
            hw.video_context
                .VideoProcessorSetOutputTargetRect(&processor, true, Some(&dst));
            let color_space = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                _bitfield: (1 << 2) | (1 << 4),
            };
            hw.video_context
                .VideoProcessorSetStreamColorSpace(&processor, 0, &color_space);
            hw.video_context
                .VideoProcessorSetOutputColorSpace(&processor, &color_space);
            let mut desc = D3D11_TEXTURE2D_DESC {
                Width: size.0,
                Height: size.1,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                ..Default::default()
            };
            let mut texture = None;
            hw.device.CreateTexture2D(&desc, None, Some(&mut texture))?;
            let texture = texture.ok_or_else(|| Error::new(E_FAIL, "分配 NV12 GPU 输出失败"))?;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let mut staging = None;
            hw.device.CreateTexture2D(&desc, None, Some(&mut staging))?;
            let staging = staging.ok_or_else(|| Error::new(E_FAIL, "分配 NV12 回读纹理失败"))?;
            let output_description = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            let mut output = None;
            hw.video_device.CreateVideoProcessorOutputView(
                &texture,
                &enumerator,
                &output_description,
                Some(&mut output),
            )?;
            Ok(Self {
                enumerator,
                processor,
                texture,
                staging,
                output: output.ok_or_else(|| Error::new(E_FAIL, "创建 NV12 输出视图失败"))?,
                original,
                size,
            })
        }
    }
    fn convert(
        &self,
        hw: &Hardware,
        source: *const Opaque,
        destination: *mut Opaque,
    ) -> Result<()> {
        unsafe {
            let raw: *mut c_void = ffi::read(source, 0);
            let slice: usize = ffi::read(source, 8);
            let texture = ID3D11Texture2D::from_raw_borrowed(&raw)
                .ok_or_else(|| Error::new(E_FAIL, "视频硬件源纹理为空"))?;
            let description = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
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
            hw.video_device.CreateVideoProcessorInputView(
                texture,
                &self.enumerator,
                &description,
                Some(&mut input),
            )?;
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(input),
                ..Default::default()
            };
            let result = hw.video_context.VideoProcessorBlt(
                &self.processor,
                &self.output,
                0,
                std::slice::from_ref(&stream),
            );
            ManuallyDrop::drop(&mut stream.pInputSurface);
            result?;
            hw.context.CopyResource(&self.staging, &self.texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            hw.context
                .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let _mapping = Mapping {
                context: &hw.context,
                texture: &self.staging,
            };
            if mapped.pData.is_null() || mapped.RowPitch < self.size.0 {
                return Err(Error::new(E_FAIL, "NV12 GPU 回读缓冲无效"));
            }
            let data: [*mut u8; 8] = ffi::read(destination, 0);
            let stride: [i32; 8] = ffi::read(destination, 64);
            let pitch = mapped.RowPitch as usize;
            for plane in 0..2 {
                if data[plane].is_null() || stride[plane] < self.size.0 as i32 {
                    return Err(Error::new(E_FAIL, "NV12 编码平面无效"));
                }
                let offset = if plane == 0 {
                    0
                } else {
                    pitch * self.size.1 as usize
                };
                let rows = if plane == 0 {
                    self.size.1
                } else {
                    self.size.1 / 2
                };
                for row in 0..rows as usize {
                    ptr::copy_nonoverlapping(
                        mapped.pData.cast::<u8>().add(offset + row * pitch),
                        data[plane].add(row * stride[plane] as usize),
                        self.size.0 as usize,
                    );
                }
            }
        }
        Ok(())
    }
}
struct Mapping<'a> {
    context: &'a ID3D11DeviceContext,
    texture: &'a ID3D11Texture2D,
}
impl Drop for Mapping<'_> {
    fn drop(&mut self) {
        unsafe { self.context.Unmap(self.texture, 0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROFILES: [ProxyProfile; 2] = [ProxyProfile::ECO_QUALITY, ProxyProfile::ECO_SMOOTH];

    #[test]
    #[ignore = "requires FFmpeg, a >20.5fps fixture, and an MF hardware encoder"]
    fn hardware_quality_proxy_preserves_profile_and_duration() -> Result<()> {
        hardware_proxy_preserves_profile_and_duration(ProxyProfile::ECO_QUALITY, "eco-quality")
    }

    #[test]
    #[ignore = "requires FFmpeg, a >20.5fps fixture, and an MF hardware encoder"]
    fn hardware_smooth_proxy_preserves_profile_and_duration() -> Result<()> {
        hardware_proxy_preserves_profile_and_duration(ProxyProfile::ECO_SMOOTH, "eco-smooth")
    }

    fn hardware_proxy_preserves_profile_and_duration(
        profile: ProxyProfile,
        suffix: &str,
    ) -> Result<()> {
        let runtime = PathBuf::from(
            std::env::var_os("DESKWEAVE_FFMPEG_DIR").expect("set FFmpeg runtime directory"),
        );
        let source = PathBuf::from(
            std::env::var_os("DESKWEAVE_PROXY_TEST_FILE").expect("set high-frame-rate fixture"),
        );
        let destination = PathBuf::from(
            std::env::var_os("DESKWEAVE_PROXY_TEST_OUTPUT").expect("set unused output path"),
        )
        .with_extension(format!("{suffix}.mp4"));
        assert!(!destination.exists(), "proxy test output must be unused");
        assert!(!destination.with_extension("mp4.pending").exists());
        let cancelled = AtomicBool::new(true);
        assert!(!build_low_power_proxy(
            &runtime,
            &source,
            &destination,
            LUID::default(),
            profile,
            &cancelled,
        )?);
        assert!(!destination.exists());
        assert!(!destination.with_extension("mp4.pending").exists());
        cancelled.store(false, Ordering::Release);
        assert!(build_low_power_proxy(
            &runtime,
            &source,
            &destination,
            LUID::default(),
            profile,
            &cancelled,
        )?);
        assert!(destination.is_file());
        assert!(!destination.with_extension("mp4.pending").exists());
        let api = Ffmpeg::load(&runtime)?;
        let inspect = |path: &Path| -> Result<((u32, u32), f64, f64)> {
            let mut decoder =
                Decoder::open(&api, path, LUID::default(), false, DecodePolicy::AllFrames)?;
            let mut first = None;
            let mut last = 0.0;
            let mut count = 0u64;
            let mut size = (0, 0);
            while decoder.next()? {
                size = source_size(decoder.frame)?;
                let pts: i64 = unsafe { ffi::read(decoder.frame, 136) };
                let position = if pts == ffi::NOPTS {
                    count as f64 / decoder.fps
                } else {
                    decoder.time_base.seconds(pts)
                };
                let zero = *first.get_or_insert(position);
                last = (position - zero).max(0.0);
                count += 1;
            }
            assert!(count > 0);
            Ok((size, decoder.fps, last + 1.0 / decoder.fps))
        };
        let original = inspect(&source)?;
        let proxy = inspect(&destination)?;
        assert!(needs_proxy(original.0, original.1, profile));
        assert_eq!(proxy.0, proxy_size(original.0, profile));
        assert!(proxy.1 > 0.0 && proxy.1 <= profile.fps as f64 + 0.1);
        assert!((proxy.2 - original.2).abs() <= 1.0 / profile.fps as f64 + 1.0 / original.1);
        Ok(())
    }

    #[test]
    fn dimensions_are_even_bounded_and_preserve_aspect() {
        let quality = ProxyProfile::ECO_QUALITY;
        let smooth = ProxyProfile::ECO_SMOOTH;
        assert_eq!(proxy_size((3840, 2160), quality), (1920, 1080));
        assert_eq!(proxy_size((1080, 1920), quality), (608, 1080));
        assert_eq!(proxy_size((3840, 2160), smooth), (1280, 720));
        assert_eq!(proxy_size((1080, 1920), smooth), (404, 720));
        for profile in PROFILES {
            assert_eq!(proxy_size((640, 360), profile), (640, 360));
            assert_eq!(proxy_size((641, 361), profile), (640, 360));
            for original in [
                (4096, 1716),
                (7680, 4320),
                (1080, 1920),
                (2, 16384),
                (16384, 2),
            ] {
                let size = proxy_size(original, profile);
                assert!(size.0 <= profile.max_width && size.1 <= profile.max_height);
                assert!(size.0 <= original.0 && size.1 <= original.1);
                assert_eq!((size.0 % 2, size.1 % 2), (0, 0));
            }
        }
    }

    #[test]
    fn inexpensive_sources_are_skipped_for_each_profile() {
        for profile in PROFILES {
            let size = (profile.max_width, profile.max_height);
            let fps = profile.fps as f64;
            assert!(!needs_proxy(size, fps + 0.5, profile));
            assert!(!needs_proxy((640, 360), fps, profile));
            assert!(needs_proxy(size, fps + 0.6, profile));
            assert!(needs_proxy((size.0 + 1, size.1), fps, profile));
            assert!(needs_proxy((size.0, size.1 + 1), fps, profile));
            assert!(needs_proxy((720, 1280), fps, profile));
        }
        assert!(needs_proxy((1280, 720), 20.0, ProxyProfile::ECO_QUALITY));
        assert!(!needs_proxy((1280, 720), 20.0, ProxyProfile::ECO_SMOOTH));
    }

    #[test]
    fn decimation_retains_ten_seconds_at_each_profile_rate() {
        for source_fps in [24.0, 25.0, 30_000.0 / 1001.0, 30.0, 60.0] {
            for profile in PROFILES {
                let mut clock = FrameClock::new(source_fps, profile.fps);
                let frames = (source_fps * 10.0).ceil() as u64;
                let selected: Vec<_> = (0..frames)
                    .filter_map(|index| clock.select(Some(100.0 + index as f64 / source_fps)))
                    .collect();
                let ticks = 10 * profile.fps as i64;
                assert_eq!(
                    selected,
                    (0..ticks).collect::<Vec<_>>(),
                    "{source_fps}Hz -> {}Hz",
                    profile.fps
                );
                let source_duration = frames as f64 / source_fps;
                let output_duration = clock.end_tick as f64 / profile.fps as f64;
                assert!(output_duration + 0.000_001 >= source_duration);
                assert!(output_duration - source_duration <= 1.0 / profile.fps as f64 + 0.000_001);
                if source_fps.fract() == 0.0 {
                    assert_eq!(clock.end_tick, ticks);
                }
            }
        }
    }

    #[test]
    fn sparse_and_missing_timestamps_keep_their_spacing() {
        for (profile, sparse_tick, end_tick) in [
            (ProxyProfile::ECO_QUALITY, 2, 4),
            (ProxyProfile::ECO_SMOOTH, 5, 7),
        ] {
            let mut clock = FrameClock::new(10.0, profile.fps);
            assert_eq!(clock.select(Some(500.0)), Some(0));
            assert_eq!(clock.select(Some(500.1)), Some((profile.fps / 10) as i64));
            assert_eq!(clock.select(Some(500.25)), Some(sparse_tick));
            assert_eq!(clock.end_tick, end_tick);
            let mut clock = FrameClock::new(60.0, profile.fps);
            let selected: Vec<_> = (0..600).filter_map(|_| clock.select(None)).collect();
            let ticks = 10 * profile.fps as i64;
            assert_eq!(selected, (0..ticks).collect::<Vec<_>>());
            assert_eq!(clock.end_tick, ticks);
        }
    }

    #[test]
    fn missing_pts_after_a_sparse_gap_does_not_compress_proxy_duration() {
        let mut clock = FrameClock::new(30.0, 10);
        assert_eq!(clock.select(Some(500.0)), Some(0));
        assert_eq!(clock.select(Some(500.5)), Some(5));
        // A dense index fallback would jump back near zero after that gap.
        assert_eq!(clock.select(None), None);
        assert_eq!(clock.select(None), None);
        assert_eq!(clock.select(None), Some(6));
        assert_eq!(clock.end_tick, 7);
        assert_eq!(clock.select(Some(501.0)), Some(10));
        assert_eq!(clock.end_tick, 11);
    }

    #[test]
    fn sparse_real_timestamps_keep_nonconsecutive_output_ticks() {
        for profile in PROFILES {
            let mut clock = FrameClock::new(60.0, profile.fps);
            let selected: Vec<_> = [500.0, 500.25, 501.0, 501.5]
                .into_iter()
                .filter_map(|position| clock.select(Some(position)))
                .collect();
            let expected = [
                0,
                profile.fps as i64 / 4,
                profile.fps as i64,
                profile.fps as i64 * 3 / 2,
            ];
            assert_eq!(selected, expected);
            assert!(clock.end_tick > profile.fps as i64 * 3 / 2);
        }
    }

    #[test]
    fn invalid_profiles_are_rejected_before_loading_runtime() {
        let profile = ProxyProfile::ECO_QUALITY;
        for invalid in [
            ProxyProfile {
                max_width: 1,
                ..profile
            },
            ProxyProfile {
                max_height: 1,
                ..profile
            },
            ProxyProfile { fps: 0, ..profile },
            ProxyProfile {
                bitrate: 0,
                ..profile
            },
            ProxyProfile { gop: 0, ..profile },
        ] {
            assert!(
                build_low_power_proxy(
                    Path::new(""),
                    Path::new(""),
                    Path::new(""),
                    LUID::default(),
                    invalid,
                    &AtomicBool::new(false),
                )
                .is_err()
            );
        }
    }
}
