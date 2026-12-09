//! Minimal bindings for the x64 FFmpeg 8.1 public ABI. Offsets were checked
//! against the distributed C headers with MSVC offsetof; reject any other ABI.
use std::{
    ffi::{c_char, c_int, c_uint, c_void},
    path::Path,
};
use windows::{
    Win32::{
        Foundation::{E_FAIL, HMODULE},
        System::LibraryLoader::*,
    },
    core::{Error, PCSTR, PCWSTR, Result},
};

pub(super) type Opaque = c_void;
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Rational {
    pub num: c_int,
    pub den: c_int,
}
impl Rational {
    pub fn seconds(self, value: i64) -> f64 {
        if self.den == 0 {
            0.0
        } else {
            value as f64 * self.num as f64 / self.den as f64
        }
    }
}
#[repr(C)]
pub(super) struct HwConfig {
    pub pix_fmt: c_int,
    pub methods: c_int,
    pub device_type: c_int,
}

pub(super) const EOF: c_int = -541478725;
pub(super) const AGAIN: c_int = -11;
pub(super) const NOPTS: i64 = i64::MIN;
pub(super) const D3D11: c_int = 171;
pub(super) const BGRA: c_int = 28;
pub(super) const D3D11VA: c_int = 7;
pub(super) const NV12: c_int = 23;
pub(super) const GLOBAL_HEADER: c_int = 1 << 22;
pub(super) const AVFMT_GLOBALHEADER: c_int = 64;
pub(super) const AVFMT_NOFILE: c_int = 1;
pub(super) const AVIO_WRITE: c_int = 2;

/// Only FFmpeg-allocated structures are accessed. Never allocate or copy their
/// full layout; fields stay ABI-stable within the checked major library version.
pub(super) unsafe fn read<T: Copy>(object: *const Opaque, offset: usize) -> T {
    unsafe { object.cast::<u8>().add(offset).cast::<T>().read() }
}
pub(super) unsafe fn write<T>(object: *mut Opaque, offset: usize, value: T) {
    unsafe {
        object.cast::<u8>().add(offset).cast::<T>().write(value);
    }
}

struct Library(HMODULE);
impl Library {
    fn load(path: &Path) -> Result<Self> {
        use std::os::windows::ffi::OsStrExt;
        // LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR requires a fully qualified path,
        // including when the caller selected a relative --profile directory.
        let path = path
            .canonicalize()
            .map_err(|error| Error::new(E_FAIL, format!("无法定位视频解码组件：{error}")))?;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        unsafe {
            LoadLibraryExW(
                PCWSTR(wide.as_ptr()),
                None,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
            )
            .map(Self)
        }
    }
    unsafe fn symbol<T: Copy>(&self, name: &'static [u8]) -> Result<T> {
        let proc = unsafe { GetProcAddress(self.0, PCSTR(name.as_ptr())) }.ok_or_else(|| {
            Error::new(
                E_FAIL,
                format!("FFmpeg 缺少接口 {}", String::from_utf8_lossy(name)),
            )
        })?;
        assert_eq!(std::mem::size_of::<T>(), std::mem::size_of_val(&proc));
        Ok(unsafe { std::mem::transmute_copy(&proc) })
    }
}
impl Drop for Library {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::FreeLibrary(self.0);
        }
    }
}

/// Encoding and muxing stay optional so a runtime that can decode videos is
/// still usable when its encoder exports are absent.
pub(super) struct EncoderApi {
    pub find_encoder: unsafe extern "C" fn(*const c_char) -> *const Opaque,
    pub send_frame: unsafe extern "C" fn(*mut Opaque, *const Opaque) -> c_int,
    pub receive_packet: unsafe extern "C" fn(*mut Opaque, *mut Opaque) -> c_int,
    pub parameters_from_context: unsafe extern "C" fn(*mut Opaque, *const Opaque) -> c_int,
    pub alloc_output: unsafe extern "C" fn(
        *mut *mut Opaque,
        *const Opaque,
        *const c_char,
        *const c_char,
    ) -> c_int,
    pub new_stream: unsafe extern "C" fn(*mut Opaque, *const Opaque) -> *mut Opaque,
    pub write_header: unsafe extern "C" fn(*mut Opaque, *mut *mut Opaque) -> c_int,
    pub write_packet: unsafe extern "C" fn(*mut Opaque, *mut Opaque) -> c_int,
    pub write_trailer: unsafe extern "C" fn(*mut Opaque) -> c_int,
    pub free_output: unsafe extern "C" fn(*mut Opaque),
    pub io_open: unsafe extern "C" fn(*mut *mut Opaque, *const c_char, c_int) -> c_int,
    pub io_close: unsafe extern "C" fn(*mut *mut Opaque) -> c_int,
    pub frame_get_buffer: unsafe extern "C" fn(*mut Opaque, c_int) -> c_int,
    pub frame_make_writable: unsafe extern "C" fn(*mut Opaque) -> c_int,
    pub packet_rescale_ts: unsafe extern "C" fn(*mut Opaque, Rational, Rational),
    pub opt_set: unsafe extern "C" fn(*mut Opaque, *const c_char, *const c_char, c_int) -> c_int,
}
impl EncoderApi {
    unsafe fn load(util: &Library, codec: &Library, format: &Library) -> Option<Self> {
        // Each failure is confined to the optional proxy feature. In particular,
        // none of these lookups can make the decode-only Ffmpeg::load fail.
        unsafe {
            Some(Self {
                find_encoder: codec.symbol(b"avcodec_find_encoder_by_name\0").ok()?,
                send_frame: codec.symbol(b"avcodec_send_frame\0").ok()?,
                receive_packet: codec.symbol(b"avcodec_receive_packet\0").ok()?,
                parameters_from_context: codec.symbol(b"avcodec_parameters_from_context\0").ok()?,
                alloc_output: format.symbol(b"avformat_alloc_output_context2\0").ok()?,
                new_stream: format.symbol(b"avformat_new_stream\0").ok()?,
                write_header: format.symbol(b"avformat_write_header\0").ok()?,
                write_packet: format.symbol(b"av_interleaved_write_frame\0").ok()?,
                write_trailer: format.symbol(b"av_write_trailer\0").ok()?,
                free_output: format.symbol(b"avformat_free_context\0").ok()?,
                io_open: format.symbol(b"avio_open\0").ok()?,
                io_close: format.symbol(b"avio_closep\0").ok()?,
                frame_get_buffer: util.symbol(b"av_frame_get_buffer\0").ok()?,
                frame_make_writable: util.symbol(b"av_frame_make_writable\0").ok()?,
                packet_rescale_ts: codec.symbol(b"av_packet_rescale_ts\0").ok()?,
                opt_set: util.symbol(b"av_opt_set\0").ok()?,
            })
        }
    }
}

pub(super) struct Ffmpeg {
    // Dependents unloaded first (reverse order below), after all codec objects.
    _libs: Vec<Library>,
    pub encoder: Option<EncoderApi>,
    pub open_input: unsafe extern "C" fn(
        *mut *mut Opaque,
        *const c_char,
        *const Opaque,
        *mut *mut Opaque,
    ) -> c_int,
    pub find_stream_info: unsafe extern "C" fn(*mut Opaque, *mut *mut Opaque) -> c_int,
    pub best_stream:
        unsafe extern "C" fn(*mut Opaque, c_int, c_int, c_int, *mut *const Opaque, c_int) -> c_int,
    pub read_frame: unsafe extern "C" fn(*mut Opaque, *mut Opaque) -> c_int,
    pub seek_frame: unsafe extern "C" fn(*mut Opaque, c_int, i64, c_int) -> c_int,
    pub close_input: unsafe extern "C" fn(*mut *mut Opaque),
    pub alloc_context: unsafe extern "C" fn(*const Opaque) -> *mut Opaque,
    pub parameters_to_context: unsafe extern "C" fn(*mut Opaque, *const Opaque) -> c_int,
    pub open_codec: unsafe extern "C" fn(*mut Opaque, *const Opaque, *mut *mut Opaque) -> c_int,
    pub send_packet: unsafe extern "C" fn(*mut Opaque, *const Opaque) -> c_int,
    pub receive_frame: unsafe extern "C" fn(*mut Opaque, *mut Opaque) -> c_int,
    pub flush_buffers: unsafe extern "C" fn(*mut Opaque),
    pub free_context: unsafe extern "C" fn(*mut *mut Opaque),
    pub packet_alloc: unsafe extern "C" fn() -> *mut Opaque,
    pub packet_unref: unsafe extern "C" fn(*mut Opaque),
    pub packet_free: unsafe extern "C" fn(*mut *mut Opaque),
    pub frame_alloc: unsafe extern "C" fn() -> *mut Opaque,
    pub frame_unref: unsafe extern "C" fn(*mut Opaque),
    pub frame_free: unsafe extern "C" fn(*mut *mut Opaque),
    pub hw_config: unsafe extern "C" fn(*const Opaque, c_int) -> *const HwConfig,
    pub hw_alloc: unsafe extern "C" fn(c_int) -> *mut Opaque,
    pub hw_init: unsafe extern "C" fn(*mut Opaque) -> c_int,
    pub buffer_unref: unsafe extern "C" fn(*mut *mut Opaque),
    pub error_string: unsafe extern "C" fn(c_int, *mut c_char, usize) -> c_int,
    pub sws_context: unsafe extern "C" fn(
        *mut Opaque,
        c_int,
        c_int,
        c_int,
        c_int,
        c_int,
        c_int,
        c_int,
        *const Opaque,
        *const Opaque,
        *const f64,
    ) -> *mut Opaque,
    pub sws_scale: unsafe extern "C" fn(
        *mut Opaque,
        *const *const u8,
        *const c_int,
        c_int,
        c_int,
        *const *mut u8,
        *const c_int,
    ) -> c_int,
    pub sws_free: unsafe extern "C" fn(*mut Opaque),
}
impl Ffmpeg {
    pub fn load(directory: &Path) -> Result<Self> {
        let util = Library::load(&directory.join("avutil-60.dll"))?;
        let resample = Library::load(&directory.join("swresample-6.dll"))?;
        let scale = Library::load(&directory.join("swscale-9.dll"))?;
        let codec = Library::load(&directory.join("avcodec-62.dll"))?;
        let format = Library::load(&directory.join("avformat-62.dll"))?;
        unsafe {
            for (lib, name, major) in [
                (&util, b"avutil_version\0".as_slice(), 60),
                (&resample, b"swresample_version\0", 6),
                (&scale, b"swscale_version\0", 9),
                (&codec, b"avcodec_version\0", 62),
                (&format, b"avformat_version\0", 62),
            ] {
                let version: unsafe extern "C" fn() -> c_uint = lib.symbol(name)?;
                if version() >> 16 != major {
                    return Err(Error::new(
                        E_FAIL,
                        "解码组件 ABI 不匹配，请安装 FFmpeg 8.1 LGPL 共享版",
                    ));
                }
            }
            let log_level: unsafe extern "C" fn(c_int) = util.symbol(b"av_log_set_level\0")?;
            log_level(-8);
            Ok(Self {
                encoder: EncoderApi::load(&util, &codec, &format),
                open_input: format.symbol(b"avformat_open_input\0")?,
                find_stream_info: format.symbol(b"avformat_find_stream_info\0")?,
                best_stream: format.symbol(b"av_find_best_stream\0")?,
                read_frame: format.symbol(b"av_read_frame\0")?,
                seek_frame: format.symbol(b"av_seek_frame\0")?,
                close_input: format.symbol(b"avformat_close_input\0")?,
                alloc_context: codec.symbol(b"avcodec_alloc_context3\0")?,
                parameters_to_context: codec.symbol(b"avcodec_parameters_to_context\0")?,
                open_codec: codec.symbol(b"avcodec_open2\0")?,
                send_packet: codec.symbol(b"avcodec_send_packet\0")?,
                receive_frame: codec.symbol(b"avcodec_receive_frame\0")?,
                flush_buffers: codec.symbol(b"avcodec_flush_buffers\0")?,
                free_context: codec.symbol(b"avcodec_free_context\0")?,
                packet_alloc: codec.symbol(b"av_packet_alloc\0")?,
                packet_unref: codec.symbol(b"av_packet_unref\0")?,
                packet_free: codec.symbol(b"av_packet_free\0")?,
                frame_alloc: util.symbol(b"av_frame_alloc\0")?,
                frame_unref: util.symbol(b"av_frame_unref\0")?,
                frame_free: util.symbol(b"av_frame_free\0")?,
                hw_config: codec.symbol(b"avcodec_get_hw_config\0")?,
                hw_alloc: util.symbol(b"av_hwdevice_ctx_alloc\0")?,
                hw_init: util.symbol(b"av_hwdevice_ctx_init\0")?,
                buffer_unref: util.symbol(b"av_buffer_unref\0")?,
                error_string: util.symbol(b"av_strerror\0")?,
                sws_context: scale.symbol(b"sws_getCachedContext\0")?,
                sws_scale: scale.symbol(b"sws_scale\0")?,
                sws_free: scale.symbol(b"sws_freeContext\0")?,
                _libs: vec![format, codec, scale, resample, util],
            })
        }
    }
    pub fn check(&self, code: c_int, context: &str) -> Result<()> {
        if code >= 0 {
            return Ok(());
        }
        let mut buf = [0u8; 256];
        unsafe {
            (self.error_string)(code, buf.as_mut_ptr().cast(), buf.len());
        }
        let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
        Err(Error::new(
            E_FAIL,
            format!(
                "{context}: {} ({code})",
                String::from_utf8_lossy(&buf[..end])
            ),
        ))
    }
}
