//! Background preparation has no HWND/GPU dependency and may run on a worker.
use crate::canvas::{MAX_IMAGE_EDGE, average_luminance, validate_image_dimensions};
use std::{
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{E_FAIL, GENERIC_READ, RPC_E_CHANGED_MODE},
        Graphics::Imaging::*,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
    },
    core::{Error, Interface, PCWSTR, Result},
};

/// Temporary, sendable CPU pixels, consumed immediately after GPU upload.
/// Never store this in the persistent application model.
pub struct PreparedImage {
    pub(crate) path: PathBuf,
    pub(crate) pixels: Vec<u8>,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) original: (u32, u32),
    pub(crate) luminance: f32,
}

impl PreparedImage {
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    pub fn source_dimensions(&self) -> (u32, u32) {
        self.original
    }
    pub fn luminance(&self) -> f32 {
        self.luminance
    }
}

struct ComScope(bool);
impl Drop for ComScope {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

/// Decodes and samples an image on the calling thread. Intended for a background
/// worker; it initializes COM for that thread and releases it on return. Existing
/// STA initialization is supported without changing the thread's apartment.
pub fn prepare_background(
    path: &Path,
    display_width: u32,
    display_height: u32,
) -> Result<PreparedImage> {
    let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if initialized.is_err() && initialized != RPC_E_CHANGED_MODE {
        return Err(initialized.into());
    }
    let _com = ComScope(initialized.is_ok());
    match decode_wic(path, display_width, display_height) {
        Ok(prepared) => Ok(prepared),
        Err(error)
            if path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("webp")) =>
        {
            decode_webp(path, display_width, display_height).map_err(|fallback| {
                Error::new(fallback.code(), format!("WIC: {error}; WebP: {fallback}"))
            })
        }
        Err(error) => Err(error),
    }
}

pub(crate) fn target_dimensions(original: (u32, u32), width: u32, height: u32) -> (u32, u32) {
    // Retain enough source pixels for a Fill crop, including portrait images on
    // landscape displays; bounding only by the display's longest edge blurs it.
    let scale = (width.max(1920) as f64 / original.0 as f64)
        .max(height.max(1080) as f64 / original.1 as f64)
        .min(1.0)
        .min(8192.0 / original.0.max(original.1) as f64);
    (
        (original.0 as f64 * scale).round().max(1.0) as u32,
        (original.1 as f64 * scale).round().max(1.0) as u32,
    )
}

fn decode_wic(path: &Path, display_width: u32, display_height: u32) -> Result<PreparedImage> {
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let decoder = factory.CreateDecoderFromFilename(
            PCWSTR(wide.as_ptr()),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnDemand,
        )?;
        let frame = decoder.GetFrame(0)?;
        let mut width = 0;
        let mut height = 0;
        frame.GetSize(&mut width, &mut height)?;
        validate_image_dimensions(width, height)?;
        let original = (width, height);
        let source: IWICBitmapSource = frame.cast()?;
        let dimensions = target_dimensions(original, display_width, display_height);
        let scaled: IWICBitmapSource = if dimensions == original {
            source
        } else {
            let scaler = factory.CreateBitmapScaler()?;
            scaler.Initialize(
                &source,
                dimensions.0,
                dimensions.1,
                WICBitmapInterpolationModeFant,
            )?;
            scaler.cast()?
        };
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &scaled,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let mut pixels = vec![0; dimensions.0 as usize * dimensions.1 as usize * 4];
        converter.CopyPixels(std::ptr::null(), dimensions.0 * 4, &mut pixels)?;
        let luminance = sampled_bgra_luminance(&pixels);
        Ok(PreparedImage {
            path: path.to_owned(),
            pixels,
            width: dimensions.0,
            height: dimensions.1,
            original,
            luminance,
        })
    }
}

fn decode_webp(path: &Path, display_width: u32, display_height: u32) -> Result<PreparedImage> {
    let original = image::ImageReader::open(path)
        .map_err(image_error)?
        .into_dimensions()
        .map_err(image_error)?;
    validate_image_dimensions(original.0, original.1)?;
    let mut reader = image::ImageReader::open(path).map_err(image_error)?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_EDGE);
    limits.max_image_height = Some(MAX_IMAGE_EDGE);
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader.decode().map_err(image_error)?;
    let dimensions = target_dimensions(original, display_width, display_height);
    let resized = decoded.resize_exact(
        dimensions.0,
        dimensions.1,
        image::imageops::FilterType::Triangle,
    );
    let mut pixels = resized.to_rgba8().into_raw();
    let luminance = average_luminance(&pixels);
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let a = pixel[3] as u16;
        let r = (pixel[0] as u16 * a / 255) as u8;
        pixel[1] = (pixel[1] as u16 * a / 255) as u8;
        pixel[0] = (pixel[2] as u16 * a / 255) as u8;
        pixel[2] = r;
    }
    Ok(PreparedImage {
        path: path.to_owned(),
        pixels,
        width: dimensions.0,
        height: dimensions.1,
        original,
        luminance,
    })
}

fn image_error(error: impl std::fmt::Display) -> Error {
    Error::new(E_FAIL, error.to_string())
}

fn sampled_bgra_luminance(pixels: &[u8]) -> f32 {
    let stride = (pixels.len() / 4 / 1024).max(1);
    let mut sample = Vec::with_capacity(4096);
    for p in pixels.as_chunks::<4>().0.iter().step_by(stride) {
        // The wallpaper normally has opaque pixels. Unpremultiply samples so a
        // transparent edge does not incorrectly darken the contrast estimate.
        let alpha = p[3].max(1) as u16;
        sample.extend_from_slice(&[
            (p[2] as u16 * 255 / alpha).min(255) as u8,
            (p[1] as u16 * 255 / alpha).min(255) as u8,
            (p[0] as u16 * 255 / alpha).min(255) as u8,
            p[3],
        ]);
    }
    average_luminance(&sample)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decoded_resolution_is_bounded_without_aspect_distortion() {
        assert_eq!(target_dimensions((7680, 4320), 3840, 2160), (3840, 2160));
        assert_eq!(target_dimensions((600, 400), 1920, 1080), (600, 400));
        let portrait = target_dimensions((4320, 7680), 3840, 2160);
        assert_eq!(portrait.0, 3840);
        assert!(portrait.1 > 6800);
    }
}
