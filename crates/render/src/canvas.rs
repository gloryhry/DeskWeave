use crate::{Color, FontWeight, Glyph, Rect, TextAlign, TextStyle, VAlign, image_destination};
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    time::Instant,
};
use windows::{
    Win32::{
        Foundation::{E_FAIL, E_INVALIDARG, HANDLE, HMODULE, HWND, LUID, POINT, RECT},
        Graphics::{
            Direct2D::{Common::*, *},
            Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
            Direct3D11::*,
            DirectComposition::*,
            DirectWrite::*,
            Dxgi::{Common::*, *},
            Imaging::*,
        },
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::{
            HiDpi::GetDpiForWindow,
            WindowsAndMessaging::{GetClientRect, HICON},
        },
    },
    core::{Error, Interface, Result, w},
};
use windows_numerics::{Matrix3x2, Vector2};

const MAX_ICON_CACHE: usize = 256;
const MAX_THUMBNAIL_CACHE: usize = 128;
const MAX_FORMAT_CACHE: usize = 96;
const MAX_BACKDROP_EDGE: u32 = 640;
const MAX_VIDEO_BACKDROP_EDGE: u32 = 256;
const MAX_VIDEO_BLUR_EDGE: u32 = 480;
const TEMPORAL_TAU_SECS: f32 = 0.18;
const TEMPORAL_ALPHA_FLOOR: f32 = 0.18;
const TEMPORAL_ALPHA_CEIL: f32 = 0.45;
const TEMPORAL_AVG_SLOPE: f32 = 1.25;
const MAX_SHARED_VIDEO_TEXTURES: usize = 3;
pub(crate) const MAX_IMAGE_EDGE: u32 = 16_384;
const MAX_IMAGE_PIXELS: u64 = 120_000_000;

thread_local! {
    static SHARED: RefCell<Weak<Graphics>> = const { RefCell::new(Weak::new()) };
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct FormatKey {
    size_q4: u32,
    weight: FontWeight,
    wrap: bool,
}

#[derive(Clone)]
struct LiveBackdropHandle {
    surface: IDCompositionSurface,
    size: (u32, u32),
    monitor_dips: (f32, f32),
}

struct SharedBackdrop {
    bitmap: ID2D1Bitmap1,
    live: Option<LiveBackdropHandle>,
    path: Option<PathBuf>,
    // Original physical pixels, rather than the reduced texture dimensions.
    source_size: (u32, u32),
    monitor_dips: (f32, f32),
    scale_mode: String,
    dim: f32,
    luminance: f32,
}

#[derive(Clone)]
struct SharedVideoTexture {
    handle: isize,
    texture: ID3D11Texture2D,
    bitmap: ID2D1Bitmap1,
    mutex: IDXGIKeyedMutex,
    size: (u32, u32),
}

struct ActiveSharedVideo {
    d3d_context: ID3D11DeviceContext,
    mutex: IDXGIKeyedMutex,
    // Dropped after Drop releases key 0; the decoder may then reuse its slot.
    _frame: crate::video::SharedVideoFrame,
}

impl Drop for ActiveSharedVideo {
    fn drop(&mut self) {
        unsafe {
            self.d3d_context.Flush();
            let _ = self.mutex.ReleaseSync(0);
        }
    }
}

/// Intermediate stages leave at most a 2:1 reduction for the final draw.
fn downsample_pyramid_sizes(source: (u32, u32), target: (u32, u32)) -> Vec<(u32, u32)> {
    let target = (target.0.max(1), target.1.max(1));
    let mut current = (source.0.max(1), source.1.max(1));
    let mut steps = Vec::new();
    while current.0 > target.0.saturating_mul(2) || current.1 > target.1.saturating_mul(2) {
        current = (
            if current.0 > target.0.saturating_mul(2) {
                current.0.div_ceil(2)
            } else {
                current.0
            },
            if current.1 > target.1.saturating_mul(2) {
                current.1.div_ceil(2)
            } else {
                current.1
            },
        );
        steps.push(current);
    }
    steps
}

#[derive(Default)]
struct DownsamplePyramid {
    geometry: Option<[(u32, u32); 2]>,
    stages: Vec<((u32, u32), ID2D1Bitmap1)>,
}

impl DownsamplePyramid {
    fn reduce<'a>(
        &'a mut self,
        context: &ID2D1DeviceContext,
        background: &'a ID2D1Bitmap1,
        source: Rect,
        target: (u32, u32),
    ) -> Result<(&'a ID2D1Bitmap1, Rect)> {
        let source_size = (
            source.width().round().max(1.0) as u32,
            source.height().round().max(1.0) as u32,
        );
        let geometry = [source_size, target];
        if self.geometry != Some(geometry) {
            let mut properties = bitmap_properties();
            properties.bitmapOptions = D2D1_BITMAP_OPTIONS_TARGET;
            let stages = downsample_pyramid_sizes(source_size, target)
                .into_iter()
                .map(|size| unsafe {
                    context
                        .CreateBitmap(
                            D2D_SIZE_U {
                                width: size.0,
                                height: size.1,
                            },
                            None,
                            0,
                            &properties,
                        )
                        .map(|bitmap| (size, bitmap))
                })
                .collect::<Result<Vec<_>>>()?;
            self.stages = stages;
            self.geometry = Some(geometry);
        }
        let mut input = background;
        let mut input_rect = source;
        let mut input_size = source_size;
        for (size, bitmap) in &self.stages {
            let output_rect = Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
            // An exact even 2x reduction is a nonnegative 2x2 box average.
            // Fractional/odd reductions need a wider reconstruction footprint.
            let interpolation = if input_size.0 == size.0.saturating_mul(2)
                && input_size.1 == size.1.saturating_mul(2)
            {
                D2D1_INTERPOLATION_MODE_LINEAR
            } else {
                D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR
            };
            draw_bitmap_to_target(
                context,
                bitmap,
                input,
                output_rect,
                input_rect,
                interpolation,
            )?;
            input = bitmap;
            input_rect = output_rect;
            input_size = *size;
        }
        Ok((input, input_rect))
    }
}

fn draw_bitmap_to_target(
    context: &ID2D1DeviceContext,
    target: &ID2D1Bitmap1,
    input: &ID2D1Bitmap1,
    destination: Rect,
    source: Rect,
    interpolation: D2D1_INTERPOLATION_MODE,
) -> Result<()> {
    unsafe {
        context.SetTarget(target);
        context.BeginDraw();
        context.Clear(Some(&color([0.0, 0.0, 0.0, 1.0])));
        context.DrawBitmap(
            input,
            Some(&native_rect(destination)),
            1.0,
            interpolation,
            Some(&native_rect(source)),
            None,
        );
        let result = context.EndDraw(None, None);
        context.SetTarget(None);
        result
    }
}

/// Split Gaussian variance between the anti-alias prefilter (source pixels)
/// and material blur (destination pixels). The normal 22-DIP material keeps
/// its existing blur rather than becoming softer with each downsample pass.
fn prefilter_sigmas(source_size: (f32, f32), dest_size: (f32, f32), deviation: f32) -> (f32, f32) {
    let deviation = deviation.clamp(0.5, 32.0);
    let ratio = (source_size.0 / dest_size.0.max(1.0)).max(source_size.1 / dest_size.1.max(1.0));
    if !ratio.is_finite() || ratio <= 1.05 {
        return (0.0, deviation);
    }
    let sigma_pre = (0.50 * ratio).clamp(0.25, 2.0);
    let scaled_pre = sigma_pre / ratio;
    let sigma_main = (deviation * deviation - scaled_pre * scaled_pre)
        .max(0.25)
        .sqrt()
        .clamp(0.5, 32.0);
    (sigma_pre, sigma_main)
}

#[allow(clippy::too_many_arguments)]
fn draw_prefiltered_to_target(
    context: &ID2D1DeviceContext,
    target: &ID2D1Bitmap1,
    input: &ID2D1Bitmap1,
    pre_blur: &ID2D1Effect,
    pre_blur_output: &ID2D1Image,
    destination: Rect,
    source: Rect,
    sigma_pre: f32,
) -> Result<()> {
    if sigma_pre <= 0.0 {
        return draw_bitmap_to_target(
            context,
            target,
            input,
            destination,
            source,
            D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR,
        );
    }
    let sx = destination.width() / source.width().max(1.0);
    let sy = destination.height() / source.height().max(1.0);
    unsafe {
        pre_blur.SetInput(0, input, true);
        pre_blur.SetValue(
            D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
            D2D1_PROPERTY_TYPE_FLOAT,
            &sigma_pre.to_ne_bytes(),
        )?;
        context.SetTarget(target);
        context.BeginDraw();
        context.Clear(Some(&color([0.0, 0.0, 0.0, 1.0])));
        context.PushAxisAlignedClip(&native_rect(destination), D2D1_ANTIALIAS_MODE_ALIASED);
        context.SetTransform(&Matrix3x2 {
            M11: sx,
            M12: 0.0,
            M21: 0.0,
            M22: sy,
            M31: destination.left - source.left * sx,
            M32: destination.top - source.top * sy,
        });
        context.DrawImage(
            pre_blur_output,
            None,
            None,
            D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR,
            D2D1_COMPOSITE_MODE_SOURCE_OVER,
        );
        context.SetTransform(&Matrix3x2::identity());
        context.PopAxisAlignedClip();
        let result = context.EndDraw(None, None);
        context.SetTarget(None);
        result
    }
}

fn create_video_blur(context: &ID2D1DeviceContext, input: &ID2D1Bitmap1) -> Result<ID2D1Effect> {
    unsafe {
        let blur = context.CreateEffect(&CLSID_D2D1GaussianBlur)?;
        blur.SetInput(0, input, true);
        blur.SetValue(
            D2D1_GAUSSIANBLUR_PROP_OPTIMIZATION.0 as u32,
            D2D1_PROPERTY_TYPE_ENUM,
            &(D2D1_GAUSSIANBLUR_OPTIMIZATION_QUALITY.0 as u32).to_ne_bytes(),
        )?;
        blur.SetValue(
            D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32,
            D2D1_PROPERTY_TYPE_ENUM,
            &(D2D1_BORDER_MODE_HARD.0 as u32).to_ne_bytes(),
        )?;
        blur.SetValue(
            D2D1_PROPERTY_CACHED.0 as u32,
            D2D1_PROPERTY_TYPE_BOOL,
            &0u32.to_ne_bytes(),
        )?;
        Ok(blur)
    }
}

struct VideoBackdrop {
    context: ID2D1DeviceContext,
    pyramid: DownsamplePyramid,
    downsample: ID2D1Bitmap1,
    output: ID2D1Bitmap1,
    pre_blur: ID2D1Effect,
    pre_blur_output: ID2D1Image,
    blur: ID2D1Effect,
    blur_output: ID2D1Image,
    size: (u32, u32),
}

impl VideoBackdrop {
    fn new(graphics: &Graphics, size: (u32, u32)) -> Result<Self> {
        unsafe {
            let context = graphics
                .d2d
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            context.SetDpi(96.0, 96.0);
            let mut properties = bitmap_properties();
            properties.bitmapOptions = D2D1_BITMAP_OPTIONS_TARGET;
            let dimensions = D2D_SIZE_U {
                width: size.0,
                height: size.1,
            };
            let downsample = context.CreateBitmap(dimensions, None, 0, &properties)?;
            let output = context.CreateBitmap(dimensions, None, 0, &properties)?;
            let pre_blur = create_video_blur(&context, &downsample)?;
            let pre_blur_output = pre_blur.GetOutput()?;
            let blur = create_video_blur(&context, &downsample)?;
            let blur_output = blur.GetOutput()?;
            Ok(Self {
                context,
                pyramid: DownsamplePyramid::default(),
                downsample,
                output,
                pre_blur,
                pre_blur_output,
                blur,
                blur_output,
                size,
            })
        }
    }

    fn render(&mut self, background: &ID2D1Bitmap1, source: Rect, deviation: f32) -> Result<()> {
        let (reduced, source) =
            self.pyramid
                .reduce(&self.context, background, source, self.size)?;
        let destination = Rect::new(0.0, 0.0, self.size.0 as f32, self.size.1 as f32);
        let (sigma_pre, sigma_main) = prefilter_sigmas(
            (source.width(), source.height()),
            (destination.width(), destination.height()),
            deviation,
        );
        draw_prefiltered_to_target(
            &self.context,
            &self.downsample,
            reduced,
            &self.pre_blur,
            &self.pre_blur_output,
            destination,
            source,
            sigma_pre,
        )?;
        unsafe {
            let context = &self.context;
            self.blur.SetInput(0, &self.downsample, true);
            self.blur.SetValue(
                D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
                D2D1_PROPERTY_TYPE_FLOAT,
                &sigma_main.to_ne_bytes(),
            )?;
            context.SetTarget(&self.output);
            context.BeginDraw();
            context.Clear(Some(&color([0.0; 4])));
            context.DrawImage(
                &self.blur_output,
                None,
                None,
                D2D1_INTERPOLATION_MODE_LINEAR,
                D2D1_COMPOSITE_MODE_SOURCE_OVER,
            );
            let blurred = context.EndDraw(None, None);
            context.SetTarget(None);
            blurred
        }
    }
}

/// One low-resolution composition surface, shared by all cards without
/// repainting their foreground swapchains as the video advances.
struct LiveVideoBackdrop {
    context: ID2D1DeviceContext,
    d3d_context: ID3D11DeviceContext,
    pyramid: DownsamplePyramid,
    downsample: ID2D1Bitmap1,
    blurred: ID2D1Bitmap1,
    history: [(ID3D11Texture2D, ID2D1Bitmap1); 2],
    history_index: usize,
    history_valid: bool,
    last_mapping: Option<(Rect, Rect)>,
    last_render: Option<Instant>,
    pre_blur: ID2D1Effect,
    pre_blur_output: ID2D1Image,
    blur: ID2D1Effect,
    blur_output: ID2D1Image,
    difference: ID2D1Effect,
    weight: ID2D1Effect,
    mask: ID2D1Effect,
    masked_current: ID2D1Image,
    surface: IDCompositionSurface,
    size: (u32, u32),
    #[cfg(test)]
    pixel_probe: Option<ID2D1Bitmap1>,
}

impl LiveVideoBackdrop {
    fn new(graphics: &Graphics, size: (u32, u32)) -> Result<Self> {
        unsafe {
            let context = graphics
                .d2d
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            context.SetDpi(96.0, 96.0);
            let mut properties = bitmap_properties();
            properties.bitmapOptions = D2D1_BITMAP_OPTIONS_TARGET;
            let downsample = context.CreateBitmap(
                D2D_SIZE_U {
                    width: size.0,
                    height: size.1,
                },
                None,
                0,
                &properties,
            )?;
            let blurred = context.CreateBitmap(
                D2D_SIZE_U {
                    width: size.0,
                    height: size.1,
                },
                None,
                0,
                &properties,
            )?;
            let create_history = || -> Result<(ID3D11Texture2D, ID2D1Bitmap1)> {
                let mut texture = None;
                graphics.d3d.CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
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
                        ..Default::default()
                    },
                    None,
                    Some(&mut texture),
                )?;
                let texture =
                    texture.ok_or_else(|| Error::new(E_FAIL, "Missing video history texture"))?;
                let dxgi: IDXGISurface = texture.cast()?;
                let bitmap = context.CreateBitmapFromDxgiSurface(&dxgi, Some(&properties))?;
                Ok((texture, bitmap))
            };
            let history = [create_history()?, create_history()?];
            let pre_blur = create_video_blur(&context, &downsample)?;
            let pre_blur_output = pre_blur.GetOutput()?;
            let blur = create_video_blur(&context, &downsample)?;
            let blur_output = blur.GetOutput()?;
            let difference = context.CreateEffect(&CLSID_D2D1Blend)?;
            difference.SetValue(
                D2D1_BLEND_PROP_MODE.0 as u32,
                D2D1_PROPERTY_TYPE_ENUM,
                &D2D1_BLEND_MODE_DIFFERENCE.0.to_ne_bytes(),
            )?;
            difference.SetInput(1, &blurred, true);
            let weight = context.CreateEffect(&CLSID_D2D1ColorMatrix)?;
            weight.SetInput(0, &difference.GetOutput()?, true);
            weight.SetValue(
                D2D1_COLORMATRIX_PROP_ALPHA_MODE.0 as u32,
                D2D1_PROPERTY_TYPE_ENUM,
                &D2D1_COLORMATRIX_ALPHA_MODE_STRAIGHT.0.to_ne_bytes(),
            )?;
            weight.SetValue(
                D2D1_COLORMATRIX_PROP_CLAMP_OUTPUT.0 as u32,
                D2D1_PROPERTY_TYPE_BOOL,
                &1u32.to_ne_bytes(),
            )?;
            weight.SetValue(
                D2D1_COLORMATRIX_PROP_COLOR_MATRIX.0 as u32,
                D2D1_PROPERTY_TYPE_MATRIX_5X4,
                temporal_weight_matrix(TEMPORAL_ALPHA_FLOOR)
                    .map(f32::to_ne_bytes)
                    .as_flattened(),
            )?;
            let mask = context.CreateEffect(&CLSID_D2D1Composite)?;
            mask.SetValue(
                D2D1_COMPOSITE_PROP_MODE.0 as u32,
                D2D1_PROPERTY_TYPE_ENUM,
                &D2D1_COMPOSITE_MODE_SOURCE_IN.0.to_ne_bytes(),
            )?;
            // Source-in applies the destination's alpha to the current frame.
            mask.SetInput(0, &weight.GetOutput()?, true);
            mask.SetInput(1, &blurred, true);
            let masked_current = mask.GetOutput()?;
            let surface = graphics.composition.CreateSurface(
                size.0,
                size.1,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_ALPHA_MODE_IGNORE,
            )?;
            Ok(Self {
                context,
                d3d_context: graphics.d3d_context.clone(),
                pyramid: DownsamplePyramid::default(),
                downsample,
                blurred,
                history,
                history_index: 0,
                history_valid: false,
                last_mapping: None,
                last_render: None,
                pre_blur,
                pre_blur_output,
                blur,
                blur_output,
                difference,
                weight,
                mask,
                masked_current,
                surface,
                size,
                #[cfg(test)]
                pixel_probe: None,
            })
        }
    }

    fn render(
        &mut self,
        background: &ID2D1Bitmap1,
        source: Rect,
        monitor_dips: (f32, f32),
        destination: Rect,
        deviation: f32,
    ) -> Result<()> {
        self.render_at(
            background,
            source,
            monitor_dips,
            destination,
            deviation,
            Instant::now(),
        )
    }

    // The same path accepts an explicit clock in pixel tests: no sleeps or
    // CPU/GPU scheduling differences should change the smoothing assertions.
    fn render_at(
        &mut self,
        background: &ID2D1Bitmap1,
        source: Rect,
        monitor_dips: (f32, f32),
        destination: Rect,
        deviation: f32,
        now: Instant,
    ) -> Result<()> {
        let sx = self.size.0 as f32 / monitor_dips.0;
        let sy = self.size.1 as f32 / monitor_dips.1;
        let destination = Rect::new(
            destination.left * sx,
            destination.top * sy,
            destination.right * sx,
            destination.bottom * sy,
        );
        let mapping = (source, destination);
        let use_history = self.history_valid && self.last_mapping == Some(mapping);
        let target = (
            destination.width().floor().max(1.0) as u32,
            destination.height().floor().max(1.0) as u32,
        );
        let (reduced, reduced_source) =
            self.pyramid
                .reduce(&self.context, background, source, target)?;
        let (sigma_pre, sigma_main) = prefilter_sigmas(
            (reduced_source.width(), reduced_source.height()),
            (destination.width(), destination.height()),
            deviation,
        );
        draw_prefiltered_to_target(
            &self.context,
            &self.downsample,
            reduced,
            &self.pre_blur,
            &self.pre_blur_output,
            destination,
            reduced_source,
            sigma_pre,
        )?;
        let next = 1 - self.history_index;
        unsafe {
            let context = &self.context;
            self.blur.SetInput(0, &self.downsample, true);
            self.blur.SetValue(
                D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
                D2D1_PROPERTY_TYPE_FLOAT,
                &sigma_main.to_ne_bytes(),
            )?;
            let blur_target = if use_history {
                &self.blurred
            } else {
                &self.history[next].1
            };
            context.SetTarget(blur_target);
            context.BeginDraw();
            context.Clear(Some(&color([0.0, 0.0, 0.0, 1.0])));
            context.DrawImage(
                &self.blur_output,
                None,
                None,
                D2D1_INTERPOLATION_MODE_LINEAR,
                D2D1_COMPOSITE_MODE_SOURCE_OVER,
            );
            let result = context.EndDraw(None, None);
            context.SetTarget(None);
            result?;

            if use_history {
                let dt = self.last_render.map_or(1.0 / 30.0, |last| {
                    now.saturating_duration_since(last).as_secs_f32()
                });
                self.weight.SetValue(
                    D2D1_COLORMATRIX_PROP_COLOR_MATRIX.0 as u32,
                    D2D1_PROPERTY_TYPE_MATRIX_5X4,
                    temporal_weight_matrix(temporal_alpha_min(dt))
                        .map(f32::to_ne_bytes)
                        .as_flattened(),
                )?;
                let previous = &self.history[self.history_index].1;
                self.difference.SetInput(0, previous, true);
                // Reusing the bitmap does not itself invalidate the effect input.
                self.difference.SetInput(1, &self.blurred, true);
                self.mask.SetInput(1, &self.blurred, true);
                context.SetTarget(&self.history[next].1);
                context.BeginDraw();
                context.DrawBitmap(
                    previous,
                    None,
                    1.0,
                    D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                    None,
                    None,
                );
                context.DrawImage(
                    &self.masked_current,
                    None,
                    None,
                    D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                    D2D1_COMPOSITE_MODE_SOURCE_OVER,
                );
                let result = context.EndDraw(None, None);
                context.SetTarget(None);
                result?;
            }
            #[cfg(test)]
            if let Some(probe) = self.pixel_probe.as_ref() {
                probe.CopyFromBitmap(None, &self.history[next].1, None)?;
            }
            let mut offset = POINT::default();
            let target: ID3D11Texture2D = self.surface.BeginDraw(None, &mut offset)?;
            if offset.x < 0 || offset.y < 0 {
                drop(target);
                let _ = self.surface.EndDraw();
                return Err(Error::new(
                    E_FAIL,
                    "Negative composition surface update offset",
                ));
            }
            self.d3d_context.CopySubresourceRegion(
                &target,
                0,
                offset.x as u32,
                offset.y as u32,
                0,
                &self.history[next].0,
                0,
                None,
            );
            drop(target);
            self.surface.EndDraw()?;
        }
        self.history_index = next;
        self.history_valid = true;
        self.last_mapping = Some(mapping);
        self.last_render = Some(now);
        // Canvas::end commits this update together with pending visual changes.
        Ok(())
    }
}

fn temporal_alpha_min(dt_secs: f32) -> f32 {
    let dt = if dt_secs.is_finite() {
        dt_secs.clamp(0.008, 0.25)
    } else {
        1.0 / 30.0
    };
    (1.0 - (-dt / TEMPORAL_TAU_SECS).exp()).clamp(TEMPORAL_ALPHA_FLOOR, TEMPORAL_ALPHA_CEIL)
}

fn temporal_weight_matrix(alpha_min: f32) -> [f32; 20] {
    let slope = TEMPORAL_AVG_SLOPE / 3.0;
    [
        0.0,
        0.0,
        0.0,
        slope,
        0.0,
        0.0,
        0.0,
        slope,
        0.0,
        0.0,
        0.0,
        slope,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        alpha_min.clamp(TEMPORAL_ALPHA_FLOOR, 1.0),
    ]
}

struct LiveBackdropLayer {
    clip_visual: IDCompositionVisual,
    clip: IDCompositionRectangleClip,
    content_visual: IDCompositionVisual,
    attached: bool,
    bound_surface: usize,
    last_clip: Option<(Rect, f32)>,
    last_transform: Option<Matrix3x2>,
}

fn live_backdrop_clip_pixels(card: Rect, radius: f32, dpi: f32) -> (Rect, f32) {
    let scale = dpi / 96.0;
    (
        Rect::new(
            card.left * scale,
            card.top * scale,
            card.right * scale,
            card.bottom * scale,
        ),
        radius.max(0.0).min(card.width().min(card.height()) * 0.5) * scale,
    )
}

fn live_backdrop_visual_transform(
    monitor_dips: (f32, f32),
    size: (u32, u32),
    origin: (f32, f32),
    dpi: f32,
) -> Matrix3x2 {
    let scale = dpi / 96.0;
    Matrix3x2 {
        M11: monitor_dips.0 * scale / size.0 as f32,
        M12: 0.0,
        M21: 0.0,
        M22: monitor_dips.1 * scale / size.1 as f32,
        M31: -origin.0 * scale,
        M32: -origin.1 * scale,
    }
}

fn shadow_ring_rect(card: Rect, offset: f32) -> Rect {
    Rect::new(
        card.left - offset,
        card.top - offset,
        card.right + offset,
        card.bottom + offset + 2.0,
    )
}

fn frosted_brush_transform(destination: Rect, size: (f32, f32), origin: (f32, f32)) -> Matrix3x2 {
    Matrix3x2 {
        M11: destination.width() / size.0.max(1.0),
        M12: 0.0,
        M21: 0.0,
        M22: destination.height() / size.1.max(1.0),
        M31: destination.left - origin.0,
        M32: destination.top - origin.1,
    }
}

fn combine_frosted_overlay(dim: f32, tint: Color) -> Color {
    let d = dim.clamp(0.0, 1.0);
    let a = tint[3].clamp(0.0, 1.0);
    let out_alpha = a + d - a * d;
    if out_alpha <= 1e-6 {
        return [0.0; 4];
    }
    let scale = a / out_alpha;
    [tint[0] * scale, tint[1] * scale, tint[2] * scale, out_alpha]
}

fn frosted_needs_crop(card: Rect, crop: Rect) -> bool {
    crop.left > card.left + 0.25
        || crop.top > card.top + 0.25
        || crop.right < card.right - 0.25
        || crop.bottom < card.bottom - 0.25
}

// A successful raw AcquireSync owns the lock even if a later operation fails.
struct AcquiredVideoTexture<'a>(&'a IDXGIKeyedMutex);

impl Drop for AcquiredVideoTexture<'_> {
    fn drop(&mut self) {
        unsafe {
            let _ = self.0.ReleaseSync(0);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Clip {
    Rect,
    Rounded,
    // Preserve balanced push/pop if geometry allocation fails.
    RoundedFallback,
}

struct Graphics {
    d3d: ID3D11Device,
    d3d_context: ID3D11DeviceContext,
    d2d: ID2D1Device,
    composition: IDCompositionDevice,
    write: IDWriteFactory,
    wic: IWICImagingFactory,
    formats: RefCell<HashMap<FormatKey, IDWriteTextFormat>>,
    format_order: RefCell<VecDeque<FormatKey>>,
    backdrop: RefCell<Option<SharedBackdrop>>,
}

impl Graphics {
    fn shared() -> Result<Rc<Self>> {
        SHARED.with(|cell| {
            if let Some(graphics) = cell.borrow().upgrade() {
                return Ok(graphics);
            }
            let graphics = Rc::new(Self::new()?);
            *cell.borrow_mut() = Rc::downgrade(&graphics);
            Ok(graphics)
        })
    }

    fn new() -> Result<Self> {
        unsafe {
            let mut device = None;
            let hardware = D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            );
            if hardware.is_err() {
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_WARP,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    None,
                )?;
            }
            let d3d = device.ok_or_else(|| Error::new(E_FAIL, "Direct3D 未返回设备"))?;
            let dxgi: IDXGIDevice = d3d.cast()?;
            let factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let d2d = factory.CreateDevice(&dxgi)?;
            // Limits Direct2D's own intermediate texture cache, not wallpaper textures.
            d2d.SetMaximumTextureMemory(16 * 1024 * 1024);
            Ok(Self {
                d3d_context: d3d.GetImmediateContext()?,
                d3d,
                d2d,
                composition: DCompositionCreateDevice(&dxgi)?,
                write: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?,
                wic: CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?,
                formats: RefCell::new(HashMap::new()),
                format_order: RefCell::new(VecDeque::new()),
                backdrop: RefCell::new(None),
            })
        }
    }

    fn format(&self, style: TextStyle) -> Result<IDWriteTextFormat> {
        // Quantize to 1/4 DIP; alignment and decoration stay on the text layout.
        let key = FormatKey {
            size_q4: (style.size.clamp(6.0, 96.0) * 4.0).round() as u32,
            weight: style.weight,
            wrap: style.wrap,
        };
        if let Some(format) = self.formats.borrow().get(&key) {
            return Ok(format.clone());
        }
        let format = create_text_format(&self.write, key)?;
        let mut formats = self.formats.borrow_mut();
        let mut order = self.format_order.borrow_mut();
        if formats.len() >= MAX_FORMAT_CACHE
            && let Some(old) = order.pop_front()
        {
            formats.remove(&old);
        }
        formats.insert(key, format.clone());
        order.push_back(key);
        Ok(format)
    }
}

fn create_text_format(write: &IDWriteFactory, key: FormatKey) -> Result<IDWriteTextFormat> {
    unsafe {
        let weight = match key.weight {
            FontWeight::Regular => DWRITE_FONT_WEIGHT_NORMAL,
            FontWeight::Medium => DWRITE_FONT_WEIGHT_MEDIUM,
            FontWeight::SemiBold => DWRITE_FONT_WEIGHT_SEMI_BOLD,
            FontWeight::Bold => DWRITE_FONT_WEIGHT_BOLD,
        };
        let format = write.CreateTextFormat(
            w!("Microsoft YaHei UI"),
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            key.size_q4 as f32 / 4.0,
            w!("zh-CN"),
        )?;
        format.SetWordWrapping(if key.wrap {
            DWRITE_WORD_WRAPPING_WRAP
        } else {
            DWRITE_WORD_WRAPPING_NO_WRAP
        })?;
        let ellipsis = write.CreateEllipsisTrimmingSign(&format)?;
        format.SetTrimming(
            &DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                ..Default::default()
            },
            &ellipsis,
        )?;
        Ok(format)
    }
}

fn single_line_text_width(
    write: &IDWriteFactory,
    format: &IDWriteTextFormat,
    text: &str,
) -> Result<f32> {
    let utf16: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let layout = write.CreateTextLayout(&utf16, format, 10_000.0, 10_000.0)?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut metrics)?;
        Ok(metrics.widthIncludingTrailingWhitespace.ceil())
    }
}

fn fallback_text_width(text: &str, style: TextStyle) -> f32 {
    text.chars().count() as f32 * style.size
}

/// Measures single-line text in DIPs without creating a canvas or graphics device.
/// Empty text has zero width; DirectWrite failures estimate one em per character.
pub fn measure_text_width(text: &str, style: TextStyle) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let measured = (|| -> Result<f32> {
        let write: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let format = create_text_format(
            &write,
            FormatKey {
                size_q4: (style.size.clamp(6.0, 96.0) * 4.0).round() as u32,
                weight: style.weight,
                wrap: false,
            },
        )?;
        single_line_text_width(&write, &format, text)
    })();
    measured.unwrap_or_else(|_| fallback_text_width(text, style))
}

fn wrapped_text_height(
    write: &IDWriteFactory,
    format: &IDWriteTextFormat,
    text: &str,
    max_width: f32,
    style: TextStyle,
) -> Result<f32> {
    // A representative glyph keeps an empty task's row at one measured line.
    let text = if text.is_empty() { "国" } else { text };
    let utf16: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let layout = write.CreateTextLayout(&utf16, format, max_width.max(1.0), 10_000.0)?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut metrics)?;
        Ok(metrics.height.ceil().max(style.size * 1.25))
    }
}

/// Measures wrapped text in DIPs without creating a canvas or graphics device.
/// Empty text reserves one measured line; DirectWrite failures use a line-height fallback.
pub fn measure_wrapped_text_height(text: &str, max_width: f32, style: TextStyle) -> f32 {
    let measured = (|| -> Result<f32> {
        let write: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let format = create_text_format(
            &write,
            FormatKey {
                size_q4: (style.size.clamp(6.0, 96.0) * 4.0).round() as u32,
                weight: style.weight,
                wrap: true,
            },
        )?;
        wrapped_text_height(&write, &format, text, max_width, style)
    })();
    measured.unwrap_or(style.size * 1.25)
}

/// A GPU-backed composition surface for one native HWND.
///
/// The owner draws only after invalidation. A frame is `begin`, drawing methods,
/// then `end`. Physical swap-chain dimensions are separate from DIP coordinates.
pub struct Canvas {
    hwnd: HWND,
    graphics: Rc<Graphics>,
    context: ID2D1DeviceContext,
    swapchain: IDXGISwapChain1,
    target: Option<IDCompositionTarget>,
    visual: IDCompositionVisual,
    root_visual: IDCompositionVisual,
    live_backdrop_layer: Option<LiveBackdropLayer>,
    brush: ID2D1SolidColorBrush,
    dpi: f32,
    present_scale: (f32, f32),
    opaque: bool,
    width: u32,
    height: u32,
    drawing: bool,
    background: Option<ID2D1Bitmap1>,
    background_texture: Option<ID3D11Texture2D>,
    video_background: bool,
    shared_video_textures: VecDeque<SharedVideoTexture>,
    active_shared_video: Option<ActiveSharedVideo>,
    video_frame_size: (u32, u32),
    video_backdrop: Option<VideoBackdrop>,
    live_video_backdrop: Option<LiveVideoBackdrop>,
    backdrop_brush: Option<ID2D1BitmapBrush1>,
    video_blur: Option<VideoBackdrop>,
    video_blur_dirty: bool,
    video_blur_deviation: f32,
    background_path: Option<PathBuf>,
    background_dimensions: (u32, u32),
    background_luminance: f32,
    blur: Option<(f32, ID2D1Effect)>,
    icons: HashMap<isize, ID2D1Bitmap1>,
    icon_order: VecDeque<isize>,
    thumbnails: HashMap<String, ID2D1Bitmap1>,
    thumbnail_order: VecDeque<String>,
    clips: Vec<Clip>,
}

impl Canvas {
    pub fn new(hwnd: HWND) -> Result<Self> {
        Self::new_with_alpha(hwnd, false)
    }

    /// Creates an opaque composition surface for a wallpaper background HWND.
    pub fn new_opaque(hwnd: HWND) -> Result<Self> {
        Self::new_with_alpha(hwnd, true)
    }

    fn new_with_alpha(hwnd: HWND, opaque: bool) -> Result<Self> {
        let graphics = Graphics::shared()?;
        unsafe {
            let mut rect = RECT::default();
            GetClientRect(hwnd, &mut rect)?;
            let width = (rect.right - rect.left).max(1) as u32;
            let height = (rect.bottom - rect.top).max(1) as u32;
            let dpi = GetDpiForWindow(hwnd).max(96) as f32;
            let context = graphics
                .d2d
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            context.SetUnitMode(D2D1_UNIT_MODE_DIPS);
            context.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            context.SetDpi(dpi, dpi);
            let dxgi: IDXGIDevice = graphics.d3d.cast()?;
            let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width,
                Height: height,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: if opaque {
                    DXGI_ALPHA_MODE_IGNORE
                } else {
                    DXGI_ALPHA_MODE_PREMULTIPLIED
                },
                ..Default::default()
            };
            let swapchain = factory.CreateSwapChainForComposition(&graphics.d3d, &desc, None)?;
            // Render behind native EDIT/BUTTON child controls in memo/settings
            // windows. A topmost composition target would cover those HWNDs.
            let target = graphics.composition.CreateTargetForHwnd(hwnd, false)?;
            let visual = graphics.composition.CreateVisual()?;
            visual.SetContent(&swapchain)?;
            let root_visual = graphics.composition.CreateVisual()?;
            root_visual.AddVisual(&visual, false, None::<&IDCompositionVisual>)?;
            target.SetRoot(&root_visual)?;
            let brush = context.CreateSolidColorBrush(&color([1.0; 4]), None)?;
            let mut canvas = Self {
                hwnd,
                graphics,
                context,
                swapchain,
                target: Some(target),
                visual,
                root_visual,
                live_backdrop_layer: None,
                brush,
                dpi,
                present_scale: (1.0, 1.0),
                opaque,
                width,
                height,
                drawing: false,
                background: None,
                background_texture: None,
                video_background: false,
                shared_video_textures: VecDeque::with_capacity(MAX_SHARED_VIDEO_TEXTURES),
                active_shared_video: None,
                video_frame_size: (0, 0),
                video_backdrop: None,
                live_video_backdrop: None,
                backdrop_brush: None,
                video_blur: None,
                video_blur_dirty: true,
                video_blur_deviation: 0.0,
                background_path: None,
                background_dimensions: (0, 0),
                background_luminance: 0.25,
                blur: None,
                icons: HashMap::new(),
                icon_order: VecDeque::new(),
                thumbnails: HashMap::new(),
                thumbnail_order: VecDeque::new(),
                clips: Vec::new(),
            };
            canvas.bind_surface()?;
            canvas.graphics.composition.Commit()?;
            Ok(canvas)
        }
    }

    fn bind_surface(&mut self) -> Result<()> {
        unsafe {
            let surface: IDXGISurface = self.swapchain.GetBuffer(0)?;
            let bitmap = self.context.CreateBitmapFromDxgiSurface(
                &surface,
                Some(&D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: if self.opaque {
                            D2D1_ALPHA_MODE_IGNORE
                        } else {
                            D2D1_ALPHA_MODE_PREMULTIPLIED
                        },
                    },
                    dpiX: self.dpi * self.present_scale.0,
                    dpiY: self.dpi * self.present_scale.1,
                    bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                    ..Default::default()
                }),
            )?;
            self.context.SetTarget(&bitmap);
            self.context.SetDpi(
                self.dpi * self.present_scale.0,
                self.dpi * self.present_scale.1,
            );
        }
        Ok(())
    }

    pub fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        if width == 0 || height == 0 || (width == self.width && height == self.height) {
            return Ok(());
        }
        if self.drawing {
            self.end()?;
        }
        unsafe {
            self.context.SetTarget(None);
            self.swapchain.ResizeBuffers(
                0,
                width,
                height,
                DXGI_FORMAT_UNKNOWN,
                DXGI_SWAP_CHAIN_FLAG(0),
            )?;
        }
        self.width = width;
        self.height = height;
        self.bind_surface()
    }

    pub fn set_dpi(&mut self, dpi: f32) {
        self.dpi = dpi.clamp(48.0, 768.0);
        unsafe {
            self.context.SetDpi(
                self.dpi * self.present_scale.0,
                self.dpi * self.present_scale.1,
            );
        }
    }

    pub fn dpi(&self) -> f32 {
        self.dpi
    }

    /// Keeps public drawing coordinates in monitor DIPs while presenting a
    /// smaller backing surface. Call resize separately with the backing size.
    pub fn set_present_scale(&mut self, sx: f32, sy: f32) -> Result<()> {
        let scale = validated_present_scale(sx, sy)?;
        if scale == self.present_scale {
            return Ok(());
        }
        if self.drawing {
            self.end()?;
        }
        unsafe {
            self.visual.SetTransform2(&Matrix3x2 {
                M11: 1.0 / scale.0,
                M22: 1.0 / scale.1,
                ..Matrix3x2::identity()
            })?;
            self.graphics.composition.Commit()?;
            self.context.SetDpi(self.dpi * scale.0, self.dpi * scale.1);
        }
        self.present_scale = scale;
        Ok(())
    }

    pub fn begin(&mut self) {
        if !self.drawing {
            unsafe {
                self.context.BeginDraw();
            }
            self.drawing = true;
        }
    }

    pub fn end(&mut self) -> Result<()> {
        if !self.drawing {
            return Ok(());
        }
        while !self.clips.is_empty() {
            self.pop_last_clip();
        }
        self.drawing = false;
        unsafe {
            self.context.EndDraw(None, None)?;
            // DirectComposition schedules display for all panes together; a
            // per-pane sync interval would serialize waits during scrolling.
            self.swapchain.Present(0, DXGI_PRESENT(0)).ok()?;
            self.graphics.composition.Commit()
        }
    }

    /// Recreates device resources after EndDraw/Present reports device loss.
    /// The caller must invalidate the HWND afterwards to issue a fresh frame.
    pub fn recover(&mut self) -> Result<()> {
        self.clear_live_video_backdrop();
        let path = self.background_path.clone();
        let backdrop = self.graphics.backdrop.borrow().as_ref().map(|backdrop| {
            (
                backdrop.path.clone(),
                backdrop.monitor_dips,
                backdrop.scale_mode.clone(),
                backdrop.dim,
            )
        });
        let dpi = self.dpi;
        let present_scale = self.present_scale;
        let backing_size = (self.width, self.height);
        let opaque = self.opaque;
        if self.drawing {
            while !self.clips.is_empty() {
                self.pop_last_clip();
            }
            unsafe {
                let _ = self.context.EndDraw(None, None);
            }
            self.drawing = false;
        }
        unsafe {
            if let Some(target) = self.target.take() {
                let _ = target.SetRoot(None);
                let _ = self.graphics.composition.Commit();
            }
            self.context.SetTarget(None);
        }
        self.active_shared_video.take();
        SHARED.with(|cell| *cell.borrow_mut() = Weak::new());
        let mut replacement = Self::new_with_alpha(self.hwnd, opaque)?;
        replacement.resize(backing_size.0, backing_size.1)?;
        replacement.set_dpi(dpi);
        replacement.set_present_scale(present_scale.0, present_scale.1)?;
        if let Some(path) = path {
            replacement.set_background(&path)?;
        }
        if let Some((Some(path), monitor_dips, scale_mode, dim)) = backdrop {
            let image = crate::prepare_background(&path, self.width, self.height)?;
            replacement.set_shared_backdrop(&image, monitor_dips, &scale_mode, dim)?;
        }
        *self = replacement;
        Ok(())
    }

    /// Builds one immutable, at most 640-pixel-edge blurred texture shared by
    /// all canvases on this UI thread. Call between frames, before consuming the
    /// PreparedImage in set_prepared_background.
    pub fn set_shared_backdrop(
        &mut self,
        image: &crate::PreparedImage,
        monitor_dips: (f32, f32),
        scale_mode: &str,
        dim: f32,
    ) -> Result<()> {
        if self.drawing
            || !monitor_dips.0.is_finite()
            || !monitor_dips.1.is_finite()
            || monitor_dips.0 <= 0.0
            || monitor_dips.1 <= 0.0
        {
            return Err(Error::new(
                E_INVALIDARG,
                "背景缓存应在绘制帧之外创建，且显示器尺寸必须有效",
            ));
        }
        self.clear_live_video_backdrop();
        self.video_backdrop = None;
        let (width, height, pixels) = backdrop_pixels(image);
        let dim = dim.clamp(0.0, 1.0);
        unsafe {
            // Keep effect evaluation and render targets off every visible
            // canvas. Only the completed plain bitmap survives this method.
            let context = self
                .graphics
                .d2d
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            context.SetDpi(96.0, 96.0);
            let size = D2D_SIZE_U { width, height };
            let source = context.CreateBitmap(
                size,
                Some(pixels.as_ptr().cast()),
                width * 4,
                &bitmap_properties(),
            )?;
            let effect = context.CreateEffect(&CLSID_D2D1GaussianBlur)?;
            effect.SetInput(0, &source, true);
            let destination = image_destination(
                Rect::new(0.0, 0.0, monitor_dips.0, monitor_dips.1),
                image.original.0 as f32 * 96.0 / self.dpi,
                image.original.1 as f32 * 96.0 / self.dpi,
                scale_mode,
            );
            let deviation = (22.0 * width as f32 / destination.width().max(1.0)).clamp(0.5, 32.0);
            effect.SetValue(
                D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
                D2D1_PROPERTY_TYPE_FLOAT,
                &deviation.to_ne_bytes(),
            )?;
            effect.SetValue(
                D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32,
                D2D1_PROPERTY_TYPE_ENUM,
                &(D2D1_BORDER_MODE_HARD.0 as u32).to_ne_bytes(),
            )?;
            let mut properties = bitmap_properties();
            properties.bitmapOptions = D2D1_BITMAP_OPTIONS_TARGET;
            let target = context.CreateBitmap(size, None, 0, &properties)?;
            let output = effect.GetOutput()?;
            context.SetTarget(&target);
            context.BeginDraw();
            context.Clear(Some(&color([0.0; 4])));
            context.DrawImage(
                &output,
                None,
                None,
                D2D1_INTERPOLATION_MODE_LINEAR,
                D2D1_COMPOSITE_MODE_SOURCE_OVER,
            );
            let result = context.EndDraw(None, None);
            context.SetTarget(None);
            result?;
            let bitmap = context.CreateBitmap(size, None, 0, &bitmap_properties())?;
            bitmap.CopyFromBitmap(None, &target, None)?;
            *self.graphics.backdrop.borrow_mut() = Some(SharedBackdrop {
                bitmap,
                live: None,
                path: Some(image.path.clone()),
                source_size: image.original,
                monitor_dips,
                scale_mode: scale_mode.to_owned(),
                dim,
                luminance: image.luminance * (1.0 - dim).powf(2.2),
            });
        }
        Ok(())
    }

    pub fn clear_shared_backdrop(&mut self) {
        self.clear_live_video_backdrop();
        self.graphics.backdrop.borrow_mut().take();
        self.video_backdrop = None;
        self.backdrop_brush = None;
    }

    pub fn shared_backdrop_luminance(&self) -> f32 {
        self.graphics
            .backdrop
            .borrow()
            .as_ref()
            .map_or(0.25, |backdrop| backdrop.luminance)
    }

    fn detach_live_backdrop_layer(&mut self) -> Result<()> {
        if let Some(layer) = self.live_backdrop_layer.as_mut() {
            unsafe {
                if layer.attached {
                    self.root_visual.RemoveVisual(&layer.clip_visual)?;
                    layer.attached = false;
                }
                layer
                    .content_visual
                    .SetContent(None::<&windows::core::IUnknown>)?;
            }
            layer.bound_surface = 0;
        }
        Ok(())
    }

    fn update_live_backdrop_layer(
        &mut self,
        live: &LiveBackdropHandle,
        card: Rect,
        radius: f32,
        screen_origin_dips: (f32, f32),
    ) -> Result<()> {
        unsafe {
            if self.live_backdrop_layer.is_none() {
                let clip_visual = self.graphics.composition.CreateVisual()?;
                let clip = self.graphics.composition.CreateRectangleClip()?;
                let content_visual = self.graphics.composition.CreateVisual()?;
                clip_visual.SetBorderMode(DCOMPOSITION_BORDER_MODE_SOFT)?;
                content_visual.SetBorderMode(DCOMPOSITION_BORDER_MODE_SOFT)?;
                content_visual
                    .SetBitmapInterpolationMode(DCOMPOSITION_BITMAP_INTERPOLATION_MODE_LINEAR)?;
                clip_visual.SetClip(&clip)?;
                clip_visual.AddVisual(&content_visual, false, None::<&IDCompositionVisual>)?;
                self.live_backdrop_layer = Some(LiveBackdropLayer {
                    clip_visual,
                    clip,
                    content_visual,
                    attached: false,
                    bound_surface: 0,
                    last_clip: None,
                    last_transform: None,
                });
            }
            let layer = self
                .live_backdrop_layer
                .as_mut()
                .expect("live layer initialized");
            let geometry = live_backdrop_clip_pixels(card, radius, self.dpi);
            if layer.last_clip != Some(geometry) {
                let (rect, radius) = geometry;
                layer.clip.SetLeft2(rect.left)?;
                layer.clip.SetTop2(rect.top)?;
                layer.clip.SetRight2(rect.right)?;
                layer.clip.SetBottom2(rect.bottom)?;
                layer.clip.SetTopLeftRadiusX2(radius)?;
                layer.clip.SetTopLeftRadiusY2(radius)?;
                layer.clip.SetTopRightRadiusX2(radius)?;
                layer.clip.SetTopRightRadiusY2(radius)?;
                layer.clip.SetBottomLeftRadiusX2(radius)?;
                layer.clip.SetBottomLeftRadiusY2(radius)?;
                layer.clip.SetBottomRightRadiusX2(radius)?;
                layer.clip.SetBottomRightRadiusY2(radius)?;
                layer.last_clip = Some(geometry);
            }
            let transform = live_backdrop_visual_transform(
                live.monitor_dips,
                live.size,
                screen_origin_dips,
                self.dpi,
            );
            if layer.last_transform != Some(transform) {
                layer.content_visual.SetTransform2(&transform)?;
                layer.last_transform = Some(transform);
            }
            let identity = Interface::as_raw(&live.surface) as usize;
            if layer.bound_surface != identity {
                layer.content_visual.SetContent(&live.surface)?;
                layer.bound_surface = identity;
            }
            if !layer.attached {
                self.root_visual
                    .AddVisual(&layer.clip_visual, false, Some(&self.visual))?;
                layer.attached = true;
            }
        }
        Ok(())
    }

    /// Draws a card sampling the shared monitor wallpaper. screen_origin_dips
    /// locates this canvas's origin relative to that monitor's top-left corner.
    #[allow(clippy::too_many_arguments)]
    pub fn frosted_card(
        &mut self,
        card: Rect,
        screen_origin_dips: (f32, f32),
        radius: f32,
        tint: Color,
        border: Color,
        fallback_bg: Color,
        shadow_alpha: f32,
    ) {
        if card.width() == 0.0 || card.height() == 0.0 {
            return;
        }
        // Touch only the shadow perimeter, not the card's whole interior six
        // times on every dissolve step. Fully transparent shadows do no work.
        let shadow = shadow_alpha.clamp(0.0, 1.0);
        if shadow > 0.001 {
            for (offset, width, weight) in [
                (6.0, 2.4, 0.04),
                (4.2, 2.2, 0.08),
                (2.5, 2.0, 0.14),
                (1.0, 2.0, 0.22),
            ] {
                self.stroke_round_rect(
                    shadow_ring_rect(card, offset),
                    radius + offset,
                    width,
                    [0.0, 0.0, 0.0, shadow * weight],
                );
            }
        }
        // Clone only the COM handle, releasing the RefCell borrow before
        // issuing canvas operations or calling another drawing helper.
        let sample = self.graphics.backdrop.borrow().as_ref().map(|backdrop| {
            let monitor = Rect::new(0.0, 0.0, backdrop.monitor_dips.0, backdrop.monitor_dips.1);
            let destination = image_destination(
                monitor,
                backdrop.source_size.0 as f32 * 96.0 / self.dpi,
                backdrop.source_size.1 as f32 * 96.0 / self.dpi,
                &backdrop.scale_mode,
            );
            (
                backdrop.bitmap.clone(),
                destination,
                backdrop.dim,
                monitor,
                backdrop.path.is_none(),
                backdrop.live.clone(),
            )
        });
        if let Some((_, _, dim, _, _, Some(live))) = sample.as_ref()
            && tint[3] < 0.99
            && self
                .update_live_backdrop_layer(live, card, radius, screen_origin_dips)
                .is_ok()
        {
            let overlay = combine_frosted_overlay(*dim, tint);
            if overlay[3] > 0.0 {
                self.round_rect(card, radius, overlay);
            }
            self.stroke_round_rect(card.inset(0.5), (radius - 0.5).max(0.0), 1.0, border);
            return;
        }
        let _ = self.detach_live_backdrop_layer();
        let mut backdrop_dim = 0.0;
        if let Some((bitmap, destination, dim, monitor, is_video, _)) = sample {
            backdrop_dim = dim;
            let global_card = Rect::new(
                card.left + screen_origin_dips.0,
                card.top + screen_origin_dips.1,
                card.right + screen_origin_dips.0,
                card.bottom + screen_origin_dips.1,
            );
            let crop = intersect_rect(global_card, destination)
                .and_then(|crop| intersect_rect(crop, monitor));
            let full_opaque_backdrop =
                is_video && crop.is_some_and(|crop| !frosted_needs_crop(global_card, crop));
            if !full_opaque_backdrop {
                self.round_rect(card, radius, fallback_bg);
            }
            if let Some(crop) = crop {
                let size = unsafe { bitmap.GetSize() };
                let transform = frosted_brush_transform(
                    destination,
                    (size.width, size.height),
                    screen_origin_dips,
                );
                let local = Rect::new(
                    crop.left - screen_origin_dips.0,
                    crop.top - screen_origin_dips.1,
                    crop.right - screen_origin_dips.0,
                    crop.bottom - screen_origin_dips.1,
                );
                unsafe {
                    if self.backdrop_brush.is_none() {
                        self.backdrop_brush = self
                            .context
                            .CreateBitmapBrush(
                                &bitmap,
                                Some(&D2D1_BITMAP_BRUSH_PROPERTIES1 {
                                    extendModeX: D2D1_EXTEND_MODE_CLAMP,
                                    extendModeY: D2D1_EXTEND_MODE_CLAMP,
                                    interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                                }),
                                None,
                            )
                            .ok();
                    }
                    if let Some(brush) = self.backdrop_brush.as_ref() {
                        brush.SetBitmap(&bitmap);
                        brush.SetTransform(&transform);
                        let clipped = frosted_needs_crop(global_card, crop);
                        if clipped {
                            self.context.PushAxisAlignedClip(
                                &native_rect(local),
                                D2D1_ANTIALIAS_MODE_ALIASED,
                            );
                        }
                        self.context
                            .FillRoundedRectangle(&rounded_rect(card, radius), brush);
                        if clipped {
                            self.context.PopAxisAlignedClip();
                        }
                    }
                }
            }
        } else {
            self.round_rect(card, radius, fallback_bg);
        }
        let overlay = combine_frosted_overlay(backdrop_dim, tint);
        if overlay[3] > 0.0 {
            self.round_rect(card, radius, overlay);
        }
        self.stroke_round_rect(card.inset(0.5), (radius - 0.5).max(0.0), 1.0, border);
    }

    pub fn clear(&mut self, rgba: Color) {
        unsafe {
            self.context.Clear(Some(&color(rgba)));
        }
    }

    pub fn fill_rect(&mut self, rect: Rect, rgba: Color) {
        unsafe {
            self.brush.SetColor(&color(rgba));
            self.context.FillRectangle(&native_rect(rect), &self.brush);
        }
    }

    pub fn round_rect(&mut self, rect: Rect, radius: f32, rgba: Color) {
        unsafe {
            self.brush.SetColor(&color(rgba));
            self.context
                .FillRoundedRectangle(&rounded_rect(rect, radius), &self.brush);
        }
    }

    pub fn push_clip(&mut self, rect: Rect) {
        unsafe {
            self.context
                .PushAxisAlignedClip(&native_rect(rect), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
        self.clips.push(Clip::Rect);
    }

    pub fn pop_clip(&mut self) {
        if self.clips.last() == Some(&Clip::Rect) {
            self.pop_last_clip();
        }
    }

    pub fn push_rounded_clip(&mut self, rect: Rect, radius: f32) {
        let geometry = unsafe {
            self.context.GetFactory().and_then(|factory| {
                factory
                    .CreateRoundedRectangleGeometry(&rounded_rect(rect, radius))?
                    .cast::<ID2D1Geometry>()
            })
        };
        if let Ok(geometry) = geometry {
            let mut parameters = D2D1_LAYER_PARAMETERS1 {
                contentBounds: native_rect(rect),
                geometricMask: std::mem::ManuallyDrop::new(Some(geometry)),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
                opacity: 1.0,
                opacityBrush: std::mem::ManuallyDrop::new(None),
                layerOptions: D2D1_LAYER_OPTIONS1_NONE,
            };
            unsafe {
                self.context.PushLayer(&parameters, None);
                std::mem::ManuallyDrop::drop(&mut parameters.geometricMask);
            }
            self.clips.push(Clip::Rounded);
        } else {
            unsafe {
                self.context
                    .PushAxisAlignedClip(&native_rect(rect), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            }
            self.clips.push(Clip::RoundedFallback);
        }
    }

    pub fn pop_rounded_clip(&mut self) {
        if matches!(
            self.clips.last(),
            Some(Clip::Rounded | Clip::RoundedFallback)
        ) {
            self.pop_last_clip();
        }
    }

    fn pop_last_clip(&mut self) {
        if let Some(clip) = self.clips.pop() {
            unsafe {
                match clip {
                    Clip::Rounded => self.context.PopLayer(),
                    Clip::Rect | Clip::RoundedFallback => self.context.PopAxisAlignedClip(),
                }
            }
        }
    }

    pub fn stroke_round_rect(&mut self, rect: Rect, radius: f32, width: f32, rgba: Color) {
        unsafe {
            self.brush.SetColor(&color(rgba));
            self.context.DrawRoundedRectangle(
                &rounded_rect(rect, radius),
                &self.brush,
                width.max(0.0),
                None,
            );
        }
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, rgba: Color) {
        unsafe {
            self.brush.SetColor(&color(rgba));
            self.context
                .FillEllipse(&ellipse(cx, cy, radius), &self.brush);
        }
    }

    pub fn stroke_circle(&mut self, cx: f32, cy: f32, radius: f32, width: f32, rgba: Color) {
        unsafe {
            self.brush.SetColor(&color(rgba));
            self.context
                .DrawEllipse(&ellipse(cx, cy, radius), &self.brush, width.max(0.0), None);
        }
    }

    /// A compact hue ring used by the custom-color affordance.
    pub fn rainbow_circle(&mut self, cx: f32, cy: f32, radius: f32) {
        let radius = radius.max(0.0);
        let width = (radius * 0.3).max(1.0);
        let ring_radius = (radius - width / 2.0).max(0.0);
        for step in 0..96 {
            let angle = step as f32 / 96.0 * std::f32::consts::TAU;
            let next = (step + 1) as f32 / 96.0 * std::f32::consts::TAU;
            self.line(
                cx + angle.cos() * ring_radius,
                cy + angle.sin() * ring_radius,
                cx + next.cos() * ring_radius,
                cy + next.sin() * ring_radius,
                width,
                hue_color(step as f32 / 96.0),
            );
        }
    }

    pub fn stroke_rect(&mut self, rect: Rect, width: f32, rgba: Color) {
        unsafe {
            self.brush.SetColor(&color(rgba));
            self.context
                .DrawRectangle(&native_rect(rect), &self.brush, width, None);
        }
    }

    pub fn line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, rgba: Color) {
        unsafe {
            self.brush.SetColor(&color(rgba));
            self.context.DrawLine(
                Vector2 { X: x1, Y: y1 },
                Vector2 { X: x2, Y: y2 },
                &self.brush,
                width,
                None,
            );
        }
    }

    /// Measures single-line text in DIPs, using this canvas's font cache.
    pub fn measure_text_width(&self, text: &str, style: TextStyle) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let style = TextStyle {
            wrap: false,
            ..style
        };
        self.graphics
            .format(style)
            .and_then(|format| single_line_text_width(&self.graphics.write, &format, text))
            .unwrap_or_else(|_| fallback_text_width(text, style))
    }

    /// Measures the full wrapped text height in DIPs, using this canvas's font cache.
    /// Wrapping is enabled regardless of `style.wrap`; empty text reserves one line.
    pub fn measure_text_height(&self, text: &str, max_width: f32, style: TextStyle) -> f32 {
        let style = TextStyle {
            wrap: true,
            ..style
        };
        self.graphics
            .format(style)
            .and_then(|format| {
                wrapped_text_height(&self.graphics.write, &format, text, max_width, style)
            })
            .unwrap_or(style.size * 1.25)
    }

    pub fn text(&mut self, text: &str, rect: Rect, size: f32, rgba: Color) {
        self.text_styled(text, rect, TextStyle::new(size), rgba);
    }

    pub fn text_centered(&mut self, text: &str, rect: Rect, size: f32, rgba: Color) {
        self.text_styled(
            text,
            rect,
            TextStyle {
                align: TextAlign::Center,
                valign: VAlign::Center,
                ..TextStyle::new(size)
            },
            rgba,
        );
    }

    pub fn text_styled(&mut self, text: &str, rect: Rect, style: TextStyle, rgba: Color) {
        if text.is_empty() || rect.width() == 0.0 || rect.height() == 0.0 {
            return;
        }
        let Ok(format) = self.graphics.format(style) else {
            return;
        };
        let utf16: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let Ok(layout) =
                self.graphics
                    .write
                    .CreateTextLayout(&utf16, &format, rect.width(), rect.height())
            else {
                return;
            };
            let _ = layout.SetTextAlignment(match style.align {
                TextAlign::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                TextAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                TextAlign::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            let _ = layout.SetParagraphAlignment(match style.valign {
                VAlign::Top => DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                VAlign::Center => DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                VAlign::Bottom => DWRITE_PARAGRAPH_ALIGNMENT_FAR,
            });
            if style.strikethrough {
                let _ = layout.SetStrikethrough(
                    true,
                    DWRITE_TEXT_RANGE {
                        startPosition: 0,
                        length: utf16.len() as u32,
                    },
                );
            }
            self.brush.SetColor(&color(rgba));
            self.context.DrawTextLayout(
                Vector2 {
                    X: rect.left,
                    Y: rect.top,
                },
                &layout,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
            );
        }
    }

    /// Draws a vector icon with a stroke measured in DIPs.
    pub fn glyph(&mut self, glyph: Glyph, rect: Rect, rgba: Color, stroke: f32) {
        if rect.width() == 0.0 || rect.height() == 0.0 {
            return;
        }
        let side = rect.width().min(rect.height());
        let mut painter = GlyphPainter {
            canvas: self,
            left: rect.left + (rect.width() - side) / 2.0,
            top: rect.top + (rect.height() - side) / 2.0,
            scale: side / 24.0,
            rgba,
            stroke: stroke.max(0.25),
        };
        match glyph {
            Glyph::Folder => painter.path(
                &[
                    (3.0, 7.0),
                    (3.0, 5.0),
                    (9.0, 5.0),
                    (11.0, 8.0),
                    (21.0, 8.0),
                    (21.0, 19.0),
                    (3.0, 19.0),
                ],
                true,
                false,
            ),
            Glyph::Grid4 => {
                for x in [4.0, 14.0] {
                    for y in [4.0, 14.0] {
                        painter.rounded(Rect::new(x, y, x + 6.0, y + 6.0), 1.2, false);
                    }
                }
            }
            Glyph::Image | Glyph::ImagePlus => {
                painter.rounded(Rect::new(3.0, 4.0, 21.0, 20.0), 2.0, false);
                painter.circle(8.0, 9.0, 1.5, false);
                painter.path(
                    &[
                        (4.0, 18.0),
                        (10.0, 12.0),
                        (14.0, 16.0),
                        (17.0, 13.0),
                        (21.0, 17.0),
                    ],
                    false,
                    false,
                );
                if glyph == Glyph::ImagePlus {
                    painter.line(16.0, 3.0, 22.0, 3.0);
                    painter.line(19.0, 0.0, 19.0, 6.0);
                }
            }
            Glyph::Video => {
                painter.rounded(Rect::new(3.0, 5.0, 16.0, 19.0), 2.0, false);
                painter.path(
                    &[(16.0, 9.0), (22.0, 6.0), (22.0, 18.0), (16.0, 15.0)],
                    true,
                    false,
                );
            }
            Glyph::Play => painter.path(&[(7.0, 4.0), (20.0, 12.0), (7.0, 20.0)], true, true),
            Glyph::Pause => {
                painter.rounded(Rect::new(6.0, 4.0, 10.0, 20.0), 0.7, true);
                painter.rounded(Rect::new(14.0, 4.0, 18.0, 20.0), 0.7, true);
            }
            Glyph::Download => {
                painter.line(12.0, 3.0, 12.0, 15.0);
                painter.path(&[(7.0, 10.0), (12.0, 15.0), (17.0, 10.0)], false, false);
                painter.path(
                    &[(4.0, 15.0), (4.0, 21.0), (20.0, 21.0), (20.0, 15.0)],
                    false,
                    false,
                );
            }
            Glyph::Calendar => {
                painter.rounded(Rect::new(3.0, 5.0, 21.0, 21.0), 2.0, false);
                painter.line(3.0, 10.0, 21.0, 10.0);
                painter.line(8.0, 3.0, 8.0, 7.0);
                painter.line(16.0, 3.0, 16.0, 7.0);
                for x in [7.5, 12.0, 16.5] {
                    for y in [14.0, 17.5] {
                        painter.circle(x, y, 0.7, true);
                    }
                }
            }
            Glyph::Settings => {
                let points: Vec<_> = (0..32)
                    .map(|step| {
                        let angle = step as f32 / 32.0 * std::f32::consts::TAU;
                        let radius = if matches!(step % 4, 1 | 2) { 10.0 } else { 8.0 };
                        (12.0 + angle.cos() * radius, 12.0 + angle.sin() * radius)
                    })
                    .collect();
                painter.path(&points, true, false);
                painter.circle(12.0, 12.0, 3.5, false);
            }
            Glyph::Pencil => {
                painter.path(
                    &[
                        (4.0, 16.0),
                        (15.5, 4.5),
                        (19.5, 8.5),
                        (8.0, 20.0),
                        (3.0, 21.0),
                    ],
                    true,
                    false,
                );
                painter.line(13.0, 7.0, 17.0, 11.0);
            }
            Glyph::Trash => {
                painter.line(3.0, 6.0, 21.0, 6.0);
                painter.path(
                    &[(9.0, 5.0), (9.0, 3.0), (15.0, 3.0), (15.0, 5.0)],
                    false,
                    false,
                );
                painter.path(
                    &[(5.0, 7.0), (6.0, 21.0), (18.0, 21.0), (19.0, 7.0)],
                    false,
                    false,
                );
                painter.line(10.0, 10.0, 10.0, 17.0);
                painter.line(14.0, 10.0, 14.0, 17.0);
            }
            Glyph::Pin | Glyph::PinFilled => {
                painter.path(
                    &[
                        (9.0, 3.0),
                        (18.0, 3.0),
                        (16.0, 8.0),
                        (20.0, 13.0),
                        (14.0, 13.0),
                        (10.0, 17.0),
                        (7.0, 14.0),
                        (11.0, 10.0),
                        (11.0, 5.0),
                    ],
                    true,
                    glyph == Glyph::PinFilled,
                );
                painter.line(9.0, 16.0, 4.0, 21.0);
            }
            Glyph::Check => painter.path(&[(4.0, 12.0), (9.0, 17.0), (20.0, 6.0)], false, false),
            Glyph::ChevronLeft => {
                painter.path(&[(15.0, 5.0), (8.0, 12.0), (15.0, 19.0)], false, false)
            }
            Glyph::ChevronRight => {
                painter.path(&[(9.0, 5.0), (16.0, 12.0), (9.0, 19.0)], false, false)
            }
            Glyph::ChevronDown => {
                painter.path(&[(5.0, 9.0), (12.0, 16.0), (19.0, 9.0)], false, false)
            }
            Glyph::ChevronUp => {
                painter.path(&[(5.0, 15.0), (12.0, 8.0), (19.0, 15.0)], false, false)
            }
            Glyph::Close => {
                painter.line(6.0, 6.0, 18.0, 18.0);
                painter.line(18.0, 6.0, 6.0, 18.0);
            }
            Glyph::MoreDots => {
                for x in [5.0, 12.0, 19.0] {
                    painter.circle(x, 12.0, 1.5, true);
                }
            }
            Glyph::Plus => {
                painter.line(4.0, 12.0, 20.0, 12.0);
                painter.line(12.0, 4.0, 12.0, 20.0);
            }
            Glyph::Lock | Glyph::Unlock => {
                painter.rounded(Rect::new(4.0, 10.0, 20.0, 21.0), 2.0, false);
                let points: Vec<_> = (0..=16)
                    .map(|step| {
                        let angle =
                            std::f32::consts::PI + step as f32 / 16.0 * std::f32::consts::PI;
                        (12.0 + angle.cos() * 5.0, 8.0 + angle.sin() * 5.0)
                    })
                    .collect();
                painter.path(&points, false, false);
                painter.line(7.0, 8.0, 7.0, 10.0);
                if glyph == Glyph::Lock {
                    painter.line(17.0, 8.0, 17.0, 10.0);
                }
                painter.circle(12.0, 15.0, 1.1, true);
                painter.line(12.0, 15.0, 12.0, 17.5);
            }
            Glyph::Refresh => {
                let points: Vec<_> = (0..=28)
                    .map(|step| {
                        let angle = (45.0 + step as f32 / 28.0 * 285.0).to_radians();
                        (12.0 + angle.cos() * 8.0, 12.0 + angle.sin() * 8.0)
                    })
                    .collect();
                painter.path(&points, false, false);
                painter.path(&[(15.0, 7.0), (19.5, 8.5), (21.0, 4.0)], false, false);
            }
        }
    }

    /// Uploads a prepared image into a bounded per-canvas thumbnail cache.
    pub fn register_thumbnail(&mut self, key: &str, image: crate::PreparedImage) -> Result<()> {
        let bitmap = unsafe {
            self.context.CreateBitmap(
                D2D_SIZE_U {
                    width: image.width,
                    height: image.height,
                },
                Some(image.pixels.as_ptr().cast()),
                image.width * 4,
                &bitmap_properties(),
            )?
        };
        if !self.thumbnails.contains_key(key) {
            if self.thumbnails.len() >= MAX_THUMBNAIL_CACHE
                && let Some(old) = self.thumbnail_order.pop_front()
            {
                self.thumbnails.remove(&old);
            }
            self.thumbnail_order.push_back(key.to_owned());
        }
        self.thumbnails.insert(key.to_owned(), bitmap);
        Ok(())
    }

    /// Draws a centered Fill crop. Returns false when the key is not cached.
    pub fn draw_thumbnail(&mut self, key: &str, rect: Rect, radius: f32) -> bool {
        let Some(bitmap) = self.thumbnails.get(key).cloned() else {
            return false;
        };
        if rect.width() == 0.0 || rect.height() == 0.0 {
            return true;
        }
        let size = unsafe { bitmap.GetSize() };
        let destination = image_destination(rect, size.width, size.height, "fill");
        if radius > 0.0 {
            self.push_rounded_clip(rect, radius);
        } else {
            self.push_clip(rect);
        }
        unsafe {
            self.context.DrawBitmap(
                &bitmap,
                Some(&native_rect(destination)),
                1.0,
                D2D1_INTERPOLATION_MODE_LINEAR,
                None,
                None,
            );
        }
        if radius > 0.0 {
            self.pop_rounded_clip();
        } else {
            self.pop_clip();
        }
        true
    }

    pub fn clear_thumbnails(&mut self) {
        self.thumbnails.clear();
        self.thumbnail_order.clear();
    }

    /// Draws a borrowed HICON. Ownership remains with the caller. Clear this
    /// cache before destroying/replacing icon handles, since Windows reuses them.
    pub fn icon(&mut self, icon: HICON, rect: Rect) {
        let key = icon.0 as isize;
        if key == 0 {
            return;
        }
        if !self.icons.contains_key(&key) {
            let loaded = unsafe {
                self.graphics
                    .wic
                    .CreateBitmapFromHICON(icon)
                    .and_then(|wic| self.bitmap_from_wic(&wic.cast::<IWICBitmapSource>()?))
            };
            let Ok(bitmap) = loaded else {
                return;
            };
            if self.icons.len() >= MAX_ICON_CACHE
                && let Some(old) = self.icon_order.pop_front()
            {
                self.icons.remove(&old);
            }
            self.icons.insert(key, bitmap);
            self.icon_order.push_back(key);
        }
        if let Some(bitmap) = self.icons.get(&key) {
            unsafe {
                self.context.DrawBitmap(
                    bitmap,
                    Some(&native_rect(rect)),
                    1.0,
                    D2D1_INTERPOLATION_MODE_LINEAR,
                    None,
                    None,
                );
            }
        }
    }

    pub fn clear_icon_cache(&mut self) {
        self.icons.clear();
        self.icon_order.clear();
    }

    // Called only on a cache miss, so alpha scanning and normalization happen
    // once per HICON upload rather than once per frame.
    fn bitmap_from_wic(&self, source: &IWICBitmapSource) -> Result<ID2D1Bitmap1> {
        unsafe {
            let converter = self.graphics.wic.CreateFormatConverter()?;
            converter.Initialize(
                source,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )?;
            let mut width = 0;
            let mut height = 0;
            converter.GetSize(&mut width, &mut height)?;
            validate_image_dimensions(width, height)?;
            let mut pixels = vec![0; width as usize * height as usize * 4];
            converter.CopyPixels(std::ptr::null(), width * 4, &mut pixels)?;
            let (upload_width, upload_height) = if let Some((left, top, crop_width, crop_height)) =
                icon_crop_rect(&pixels, width, height)
            {
                let mut cropped = vec![0; crop_width as usize * crop_height as usize * 4];
                for row in 0..crop_height as usize {
                    let source = ((top as usize + row) * width as usize + left as usize) * 4;
                    let target = row * crop_width as usize * 4;
                    let row_bytes = crop_width as usize * 4;
                    cropped[target..target + row_bytes]
                        .copy_from_slice(&pixels[source..source + row_bytes]);
                }
                pixels = cropped;
                (crop_width, crop_height)
            } else {
                (width, height)
            };
            self.context.CreateBitmap(
                D2D_SIZE_U {
                    width: upload_width,
                    height: upload_height,
                },
                Some(pixels.as_ptr().cast()),
                upload_width * 4,
                &bitmap_properties(),
            )
        }
    }

    /// Decodes synchronously for startup/recovery. Interactive image selection
    /// should call prepare_background on a worker and upload its PreparedImage.
    pub fn set_background(&mut self, path: &Path) -> Result<()> {
        let prepared = crate::prepare_background(path, self.width, self.height)?;
        self.set_prepared_background(prepared)
    }
    /// Uploads worker-decoded data, consuming and releasing the temporary CPU
    /// buffer before returning. The current background survives upload failure.
    pub fn set_prepared_background(&mut self, image: crate::PreparedImage) -> Result<()> {
        let bitmap = unsafe {
            self.context.CreateBitmap(
                D2D_SIZE_U {
                    width: image.width,
                    height: image.height,
                },
                Some(image.pixels.as_ptr().cast()),
                image.width * 4,
                &bitmap_properties(),
            )?
        };
        self.clear_live_video_backdrop();
        self.release_active_shared_video()?;
        self.background = Some(bitmap);
        self.background_texture = None;
        self.video_background = false;
        self.video_frame_size = (0, 0);
        self.shared_video_textures.clear();
        self.video_backdrop = None;
        self.video_blur = None;
        self.video_blur_dirty = true;
        self.background_path = Some(image.path);
        self.background_dimensions = image.original;
        self.background_luminance = image.luminance;
        self.blur = None;
        Ok(())
    }

    /// Adapter identity used to create a decoder device on this Canvas's GPU.
    pub fn d3d_adapter_luid(&self) -> Result<LUID> {
        unsafe {
            let device: IDXGIDevice = self.graphics.d3d.cast()?;
            Ok(device.GetAdapter()?.GetDesc()?.AdapterLuid)
        }
    }

    fn ensure_video_background(&mut self, size: (u32, u32)) -> Result<()> {
        if self.video_background
            && self.background_texture.is_some()
            && self.background.as_ref().is_some_and(|bitmap| unsafe {
                let current = bitmap.GetPixelSize();
                (current.width, current.height) == size
            })
        {
            return Ok(());
        }
        unsafe {
            let mut texture = None;
            self.graphics.d3d.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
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
                    BindFlags: (D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET).0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut texture),
            )?;
            let texture =
                texture.ok_or_else(|| Error::new(E_FAIL, "Video texture was not created"))?;
            let surface: IDXGISurface = texture.cast()?;
            let bitmap = self
                .context
                .CreateBitmapFromDxgiSurface(&surface, Some(&bitmap_properties()))?;
            self.release_active_shared_video()?;
            self.background = Some(bitmap);
            self.background_texture = Some(texture);
        }
        self.video_background = true;
        self.background_path = None;
        Ok(())
    }

    fn invalidate_video_blur(&mut self) {
        self.video_blur_dirty = true;
        // Full-resolution Gaussian effects are reserved for static images.
        self.blur = None;
    }

    fn release_active_shared_video(&mut self) -> Result<()> {
        if self.active_shared_video.is_some() {
            // EndDraw normally submits D2D work. Static replacement may happen
            // inside a draw, so submit its references before returning key 0.
            if self.drawing {
                unsafe {
                    self.context.Flush(None, None)?;
                }
            }
            self.active_shared_video.take();
        }
        Ok(())
    }

    /// Updates tightly packed premultiplied BGRA pixels without recreating the
    /// GPU bitmap while dimensions stay constant. Call between drawing frames.
    pub fn update_video_frame_cpu(
        &mut self,
        pixels: &[u8],
        size: (u32, u32),
        original: (u32, u32),
    ) -> Result<()> {
        let (pitch, bytes) = video_frame_layout(size, original)?;
        if self.drawing || pixels.len() != bytes {
            return Err(Error::new(
                E_INVALIDARG,
                "Video frame buffer or drawing state is invalid",
            ));
        }
        self.ensure_video_background(size)?;
        unsafe {
            self.background
                .as_ref()
                .expect("video bitmap initialized")
                .CopyFromMemory(None, pixels.as_ptr().cast(), pitch)?;
        }
        self.background_dimensions = original;
        self.video_frame_size = size;
        self.background_luminance = video_frame_luminance(pixels);
        self.invalidate_video_blur();
        Ok(())
    }

    fn cached_shared_video_texture(&mut self, handle: HANDLE) -> Result<SharedVideoTexture> {
        let key = handle.0 as isize;
        if let Some(index) = self
            .shared_video_textures
            .iter()
            .position(|entry| entry.handle == key)
        {
            let entry = self
                .shared_video_textures
                .remove(index)
                .expect("cached entry");
            self.shared_video_textures.push_back(entry.clone());
            return Ok(entry);
        }
        let entry = unsafe {
            let mut texture: Option<ID3D11Texture2D> = None;
            self.graphics.d3d.OpenSharedResource(handle, &mut texture)?;
            let texture =
                texture.ok_or_else(|| Error::new(E_FAIL, "Shared texture was not opened"))?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            if desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM
                || desc.SampleDesc.Count != 1
                || desc.ArraySize != 1
                || desc.MipLevels != 1
            {
                return Err(Error::new(
                    E_INVALIDARG,
                    "Shared video texture must be a single BGRA surface",
                ));
            }
            let surface: IDXGISurface = texture.cast()?;
            let bitmap = self
                .context
                .CreateBitmapFromDxgiSurface(&surface, Some(&bitmap_properties()))?;
            SharedVideoTexture {
                handle: key,
                bitmap,
                mutex: texture.cast()?,
                texture,
                size: (desc.Width, desc.Height),
            }
        };
        if self.shared_video_textures.len() >= MAX_SHARED_VIDEO_TEXTURES {
            self.shared_video_textures.pop_front();
        }
        self.shared_video_textures.push_back(entry.clone());
        Ok(entry)
    }

    /// Displays a decoder-owned surface directly, retaining its frame and key 1
    /// until a later successful update. Busy surfaces return false without waiting
    /// or replacing the current picture. No texture copy or bitmap allocation is
    /// needed after the three shared decoder surfaces have been opened.
    pub fn update_video_frame_shared_owned(
        &mut self,
        frame: crate::video::SharedVideoFrame,
    ) -> Result<bool> {
        let size = frame.size;
        let original = frame.original;
        video_frame_layout(size, original)?;
        if self.drawing || frame.handle().is_invalid() {
            return Err(Error::new(
                E_INVALIDARG,
                "Shared video handle or drawing state is invalid",
            ));
        }
        let entry = self.cached_shared_video_texture(frame.handle())?;
        if size.0 > entry.size.0 || size.1 > entry.size.1 {
            return Err(Error::new(
                E_INVALIDARG,
                "Video frame exceeds its shared texture",
            ));
        }
        unsafe {
            let status = (Interface::vtable(&entry.mutex).AcquireSync)(entry.mutex.as_raw(), 1, 0);
            if status.0 != 0 {
                if status.is_err() && status != DXGI_ERROR_WAS_STILL_DRAWING {
                    return Err(Error::from_hresult(status));
                }
                return Ok(false);
            }
        }
        let active = ActiveSharedVideo {
            d3d_context: self.graphics.d3d_context.clone(),
            mutex: entry.mutex,
            _frame: frame,
        };
        self.release_active_shared_video()?;
        self.background = Some(entry.bitmap);
        self.background_texture = None;
        self.background_path = None;
        self.background_dimensions = original;
        self.video_frame_size = size;
        self.background_luminance = 0.25;
        self.video_background = true;
        self.active_shared_video = Some(active);
        self.invalidate_video_blur();
        Ok(true)
    }

    /// Copies one decoder-owned keyed shared texture entirely on the GPU.
    /// Key 1 must be available; a busy frame returns WAS_STILL_DRAWING without
    /// waiting. Every successfully acquired texture is released with key 0.
    pub fn update_video_frame_shared(
        &mut self,
        handle: HANDLE,
        size: (u32, u32),
        original: (u32, u32),
    ) -> Result<()> {
        video_frame_layout(size, original)?;
        if self.drawing || handle.is_invalid() {
            return Err(Error::new(
                E_INVALIDARG,
                "Shared video handle or drawing state is invalid",
            ));
        }
        let entry = self.cached_shared_video_texture(handle)?;
        if size.0 > entry.size.0 || size.1 > entry.size.1 {
            return Err(Error::new(
                E_INVALIDARG,
                "Video frame exceeds its shared texture",
            ));
        }
        let texture = entry.texture.clone();
        let mutex = entry.mutex.clone();
        unsafe {
            // WAIT_TIMEOUT/WAIT_ABANDONED are positive HRESULTs. Only S_OK
            // means that ownership was acquired; the generated Result API
            // would otherwise treat those wait results as success.
            let status = (Interface::vtable(&mutex).AcquireSync)(Interface::as_raw(&mutex), 1, 0);
            if status.0 != 0 {
                return Err(Error::from_hresult(if status.is_err() {
                    status
                } else {
                    DXGI_ERROR_WAS_STILL_DRAWING
                }));
            }
            let _acquired = AcquiredVideoTexture(&mutex);
            self.ensure_video_background(size)?;
            let source = D3D11_BOX {
                left: 0,
                top: 0,
                front: 0,
                right: size.0,
                bottom: size.1,
                back: 1,
            };
            self.graphics.d3d_context.CopySubresourceRegion(
                self.background_texture
                    .as_ref()
                    .expect("video texture initialized"),
                0,
                0,
                0,
                0,
                &texture,
                0,
                Some(&source),
            );
            // Submit the copy before handing the producer its key back. Flush
            // queues work without waiting for GPU completion.
            self.graphics.d3d_context.Flush();
            self.graphics.d3d.GetDeviceRemovedReason()?;
        }
        self.background_dimensions = original;
        // Shared GPU frames deliberately avoid CPU readback. Keep a stable
        // neutral estimate for text contrast until a CPU frame supplies one.
        self.background_luminance = 0.25;
        self.video_frame_size = size;
        self.invalidate_video_blur();
        Ok(())
    }

    /// Immediately updates the small shared card backdrop. No CPU readback.
    pub fn sync_shared_backdrop_from_background(
        &mut self,
        monitor_dips: (f32, f32),
        scale_mode: &str,
        dim: f32,
    ) -> Result<()> {
        if self.drawing || !valid_monitor_dips(monitor_dips) || !dim.is_finite() {
            return Err(Error::new(
                E_INVALIDARG,
                "Backdrop must be updated between frames with valid geometry",
            ));
        }
        self.clear_live_video_backdrop();
        let background = self
            .background
            .as_ref()
            .ok_or_else(|| Error::new(E_INVALIDARG, "No background is available"))?;
        let source_size = if self.video_background {
            self.video_frame_size
        } else {
            let pixels = unsafe { background.GetPixelSize() };
            (pixels.width, pixels.height)
        };
        let size =
            bounded_backdrop_dimensions(source_size.0, source_size.1, MAX_VIDEO_BACKDROP_EDGE);
        let same_resources = self
            .video_backdrop
            .as_ref()
            .is_some_and(|resources| resources.size == size);
        if !same_resources {
            self.video_backdrop = Some(VideoBackdrop::new(&self.graphics, size)?);
        }
        let dim = dim.clamp(0.0, 1.0);
        let resources = self
            .video_backdrop
            .as_mut()
            .expect("video backdrop initialized");
        let destination = image_destination(
            Rect::new(0.0, 0.0, monitor_dips.0, monitor_dips.1),
            self.background_dimensions.0 as f32 * 96.0 / self.dpi,
            self.background_dimensions.1 as f32 * 96.0 / self.dpi,
            scale_mode,
        );
        let deviation = (22.0 * size.0 as f32 / destination.width().max(1.0)).clamp(0.5, 32.0);
        resources.render(
            background,
            Rect::new(0.0, 0.0, source_size.0 as f32, source_size.1 as f32),
            deviation,
        )?;
        let luminance = self.background_luminance * (1.0 - dim).powf(2.2);
        let mut shared = self.graphics.backdrop.borrow_mut();
        if let Some(backdrop) = shared.as_mut() {
            backdrop.bitmap = resources.output.clone();
            backdrop.live = None;
            backdrop.path = self.background_path.clone();
            backdrop.source_size = self.background_dimensions;
            backdrop.monitor_dips = monitor_dips;
            if backdrop.scale_mode != scale_mode {
                backdrop.scale_mode.clear();
                backdrop.scale_mode.push_str(scale_mode);
            }
            backdrop.dim = dim;
            backdrop.luminance = luminance;
        } else {
            *shared = Some(SharedBackdrop {
                bitmap: resources.output.clone(),
                live: None,
                path: self.background_path.clone(),
                source_size: self.background_dimensions,
                monitor_dips,
                scale_mode: scale_mode.to_owned(),
                dim,
                luminance,
            });
        }
        Ok(())
    }

    /// Publishes one blurred monitor image per accepted video frame. Foreground
    /// visual trees keep the same composition surface bound; only activation needs repaint.
    pub fn sync_live_video_backdrop(
        &mut self,
        monitor_dips: (f32, f32),
        scale_mode: &str,
        dim: f32,
    ) -> Result<bool> {
        if self.drawing || !valid_monitor_dips(monitor_dips) || !dim.is_finite() {
            return Err(Error::new(
                E_INVALIDARG,
                "Invalid live backdrop geometry or drawing state",
            ));
        }
        let size = bounded_backdrop_dimensions(
            (monitor_dips.0 * self.dpi / 96.0).round().max(1.0) as u32,
            (monitor_dips.1 * self.dpi / 96.0).round().max(1.0) as u32,
            MAX_VIDEO_BACKDROP_EDGE,
        );
        let was_live = self
            .graphics
            .backdrop
            .borrow()
            .as_ref()
            .and_then(|backdrop| backdrop.live.as_ref())
            .is_some_and(|live| live.monitor_dips == monitor_dips);
        let created = self
            .live_video_backdrop
            .as_ref()
            .is_none_or(|live| live.size != size);
        // Keep one valid blurred bitmap for static/opaque/COM-fallback drawing.
        // It is not re-rendered during normal live updates.
        if created || !was_live {
            self.sync_shared_backdrop_from_background(monitor_dips, scale_mode, dim)?;
            self.live_video_backdrop = Some(LiveVideoBackdrop::new(&self.graphics, size)?);
        }
        let background = self
            .background
            .as_ref()
            .ok_or_else(|| Error::new(E_INVALIDARG, "No video background is available"))?;
        let pixels = unsafe { background.GetPixelSize() };
        let source_size = if self.video_background {
            self.video_frame_size
        } else {
            (pixels.width, pixels.height)
        };
        let destination = image_destination(
            Rect::new(0.0, 0.0, monitor_dips.0, monitor_dips.1),
            self.background_dimensions.0 as f32 * 96.0 / self.dpi,
            self.background_dimensions.1 as f32 * 96.0 / self.dpi,
            scale_mode,
        );
        let live = self
            .live_video_backdrop
            .as_mut()
            .expect("live backdrop initialized");
        live.render(
            background,
            Rect::new(0.0, 0.0, source_size.0 as f32, source_size.1 as f32),
            monitor_dips,
            destination,
            (22.0 * size.0 as f32 / monitor_dips.0.max(1.0)).clamp(0.5, 32.0),
        )?;
        if let Some(backdrop) = self.graphics.backdrop.borrow_mut().as_mut() {
            backdrop.live = Some(LiveBackdropHandle {
                surface: live.surface.clone(),
                size,
                monitor_dips,
            });
            backdrop.monitor_dips = monitor_dips;
            backdrop.source_size = self.background_dimensions;
            if backdrop.scale_mode != scale_mode {
                backdrop.scale_mode.clear();
                backdrop.scale_mode.push_str(scale_mode);
            }
            backdrop.dim = dim.clamp(0.0, 1.0);
            backdrop.luminance = self.background_luminance * (1.0 - backdrop.dim).powf(2.2);
        }
        Ok(created || !was_live)
    }

    pub fn clear_live_video_backdrop(&mut self) {
        self.live_video_backdrop = None;
        if let Some(backdrop) = self.graphics.backdrop.borrow_mut().as_mut() {
            backdrop.live = None;
        }
        let _ = self.detach_live_backdrop_layer();
    }

    pub fn background_luminance(&self) -> f32 {
        self.background_luminance
    }

    pub fn background(&mut self, viewport: Rect, mode: &str, dim: f32, blur: f32) {
        let Some(bitmap) = self.background.clone() else {
            return;
        };
        // Center means original physical pixel size, even if WIC downsampled
        // the uploaded bitmap; fill/fit preserve this same source aspect ratio.
        let destination = image_destination(
            viewport,
            self.background_dimensions.0 as f32 * 96.0 / self.dpi,
            self.background_dimensions.1 as f32 * 96.0 / self.dpi,
            mode,
        );
        if destination.width() == 0.0 || destination.height() == 0.0 {
            return;
        }
        let blur = blur.clamp(0.0, 48.0);
        unsafe {
            self.context
                .PushAxisAlignedClip(&native_rect(viewport), D2D1_ANTIALIAS_MODE_ALIASED);
            let blurred = (|| -> Result<bool> {
                if blur <= 0.0 {
                    return Ok(false);
                }
                if self.video_background {
                    let size = bounded_backdrop_dimensions(
                        self.video_frame_size.0,
                        self.video_frame_size.1,
                        MAX_VIDEO_BLUR_EDGE,
                    );
                    if !self
                        .video_blur
                        .as_ref()
                        .is_some_and(|resources| resources.size == size)
                    {
                        self.video_blur = Some(VideoBackdrop::new(&self.graphics, size)?);
                        self.video_blur_dirty = true;
                    }
                    let deviation =
                        (blur * size.0 as f32 / destination.width().max(1.0)).clamp(0.1, 64.0);
                    let resources = self.video_blur.as_mut().expect("video blur initialized");
                    if self.video_blur_dirty
                        || (self.video_blur_deviation - deviation).abs() >= 0.001
                    {
                        resources.render(
                            &bitmap,
                            Rect::new(
                                0.0,
                                0.0,
                                self.video_frame_size.0 as f32,
                                self.video_frame_size.1 as f32,
                            ),
                            deviation,
                        )?;
                        self.video_blur_dirty = false;
                        self.video_blur_deviation = deviation;
                    }
                    self.context.DrawBitmap(
                        &resources.output,
                        Some(&native_rect(destination)),
                        1.0,
                        D2D1_INTERPOLATION_MODE_LINEAR,
                        None,
                        None,
                    );
                    return Ok(true);
                }
                // Effect bounds depend on the context DPI. Bitmap::GetSize is
                // not the coordinate extent DrawImage will necessarily emit.
                let input = self.context.GetImageLocalBounds(&bitmap)?;
                let deviation = (blur * (input.right - input.left).max(1.0)
                    / destination.width().max(1.0))
                .clamp(0.1, 64.0);
                if self.blur.is_none() {
                    let effect = self.context.CreateEffect(&CLSID_D2D1GaussianBlur)?;
                    effect.SetInput(0, &bitmap, true);
                    effect.SetValue(
                        D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
                        D2D1_PROPERTY_TYPE_FLOAT,
                        &deviation.to_ne_bytes(),
                    )?;
                    effect.SetValue(
                        D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32,
                        D2D1_PROPERTY_TYPE_ENUM,
                        &(D2D1_BORDER_MODE_HARD.0 as u32).to_ne_bytes(),
                    )?;
                    // The effective radius also changes with destination/DPI.
                    let _ = effect.SetValue(
                        D2D1_PROPERTY_CACHED.0 as u32,
                        D2D1_PROPERTY_TYPE_BOOL,
                        &u32::from(!self.video_background).to_ne_bytes(),
                    );
                    self.blur = Some((deviation, effect));
                }
                let (amount, effect) = self.blur.as_mut().expect("blur effect initialized");
                if (*amount - deviation).abs() >= 0.001 {
                    effect.SetValue(
                        D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
                        D2D1_PROPERTY_TYPE_FLOAT,
                        &deviation.to_ne_bytes(),
                    )?;
                    *amount = deviation;
                }
                let output = effect.GetOutput()?;
                let bounds = self.context.GetImageLocalBounds(&output)?;
                if bounds.right <= bounds.left || bounds.bottom <= bounds.top {
                    return Ok(false);
                }
                let transform = blur_transform_for_bounds(
                    Rect::new(bounds.left, bounds.top, bounds.right, bounds.bottom),
                    destination,
                );
                self.context.SetTransform(&transform);
                self.context.DrawImage(
                    &output,
                    None,
                    None,
                    D2D1_INTERPOLATION_MODE_LINEAR,
                    D2D1_COMPOSITE_MODE_SOURCE_OVER,
                );
                self.context.SetTransform(&Matrix3x2::identity());
                Ok(true)
            })();
            if !matches!(blurred, Ok(true)) {
                self.context.DrawBitmap(
                    &bitmap,
                    Some(&native_rect(destination)),
                    1.0,
                    D2D1_INTERPOLATION_MODE_LINEAR,
                    self.video_background
                        .then(|| {
                            native_rect(Rect::new(
                                0.0,
                                0.0,
                                self.video_frame_size.0 as f32,
                                self.video_frame_size.1 as f32,
                            ))
                        })
                        .as_ref()
                        .map(|rect| rect as *const _),
                    None,
                );
            }
            self.context.PopAxisAlignedClip();
        }
        if dim > 0.0 {
            self.fill_rect(viewport, [0.0, 0.0, 0.0, dim.clamp(0.0, 1.0)]);
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        while !self.clips.is_empty() {
            self.pop_last_clip();
        }
        unsafe {
            if self.drawing {
                let _ = self.context.EndDraw(None, None);
                self.drawing = false;
            }
            self.active_shared_video.take();
            if let Some(target) = &self.target {
                let _ = target.SetRoot(None);
            }
            let _ = self.visual.SetContent(None);
            let _ = self.graphics.composition.Commit();
        }
    }
}

struct GlyphPainter<'a> {
    canvas: &'a mut Canvas,
    left: f32,
    top: f32,
    scale: f32,
    rgba: Color,
    stroke: f32,
}

impl GlyphPainter<'_> {
    fn point(&self, x: f32, y: f32) -> Vector2 {
        Vector2 {
            X: self.left + x * self.scale,
            Y: self.top + y * self.scale,
        }
    }

    fn rect(&self, rect: Rect) -> Rect {
        Rect::new(
            self.left + rect.left * self.scale,
            self.top + rect.top * self.scale,
            self.left + rect.right * self.scale,
            self.top + rect.bottom * self.scale,
        )
    }

    fn line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32) {
        let start = self.point(x1, y1);
        let end = self.point(x2, y2);
        self.canvas
            .line(start.X, start.Y, end.X, end.Y, self.stroke, self.rgba);
    }

    fn rounded(&mut self, rect: Rect, radius: f32, fill: bool) {
        if fill {
            self.canvas
                .round_rect(self.rect(rect), radius * self.scale, self.rgba);
        } else {
            self.canvas.stroke_round_rect(
                self.rect(rect),
                radius * self.scale,
                self.stroke,
                self.rgba,
            );
        }
    }

    fn circle(&mut self, x: f32, y: f32, radius: f32, fill: bool) {
        let center = self.point(x, y);
        if fill {
            self.canvas
                .fill_circle(center.X, center.Y, radius * self.scale, self.rgba);
        } else {
            self.canvas.stroke_circle(
                center.X,
                center.Y,
                radius * self.scale,
                self.stroke,
                self.rgba,
            );
        }
    }

    fn path(&mut self, points: &[(f32, f32)], closed: bool, fill: bool) {
        let Some(&(x, y)) = points.first() else {
            return;
        };
        let geometry = unsafe {
            self.canvas.context.GetFactory().and_then(|factory| {
                let geometry = factory.CreatePathGeometry()?;
                let sink = geometry.Open()?;
                sink.BeginFigure(
                    self.point(x, y),
                    if fill {
                        D2D1_FIGURE_BEGIN_FILLED
                    } else {
                        D2D1_FIGURE_BEGIN_HOLLOW
                    },
                );
                for &(x, y) in &points[1..] {
                    sink.AddLine(self.point(x, y));
                }
                sink.EndFigure(if closed {
                    D2D1_FIGURE_END_CLOSED
                } else {
                    D2D1_FIGURE_END_OPEN
                });
                sink.Close()?;
                Ok(geometry)
            })
        };
        if let Ok(geometry) = geometry {
            unsafe {
                self.canvas.brush.SetColor(&color(self.rgba));
                if fill {
                    self.canvas
                        .context
                        .FillGeometry(&geometry, &self.canvas.brush, None);
                } else {
                    self.canvas.context.DrawGeometry(
                        &geometry,
                        &self.canvas.brush,
                        self.stroke,
                        None,
                    );
                }
            }
        }
    }
}

/// Map the actual effect extent onto the same destination as DrawBitmap.
fn blur_transform_for_bounds(bounds: Rect, destination: Rect) -> Matrix3x2 {
    let sx = destination.width() / bounds.width().max(1.0);
    let sy = destination.height() / bounds.height().max(1.0);
    Matrix3x2 {
        M11: sx,
        M12: 0.0,
        M21: 0.0,
        M22: sy,
        M31: destination.left - bounds.left * sx,
        M32: destination.top - bounds.top * sy,
    }
}

fn intersect_rect(a: Rect, b: Rect) -> Option<Rect> {
    let rect = Rect::new(
        a.left.max(b.left),
        a.top.max(b.top),
        a.right.min(b.right),
        a.bottom.min(b.bottom),
    );
    (rect.width() > 0.0 && rect.height() > 0.0).then_some(rect)
}

fn rounded_rect(rect: Rect, radius: f32) -> D2D1_ROUNDED_RECT {
    let radius = radius
        .max(0.0)
        .min(rect.width() / 2.0)
        .min(rect.height() / 2.0);
    D2D1_ROUNDED_RECT {
        rect: native_rect(rect),
        radiusX: radius,
        radiusY: radius,
    }
}

fn ellipse(cx: f32, cy: f32, radius: f32) -> D2D1_ELLIPSE {
    D2D1_ELLIPSE {
        point: Vector2 { X: cx, Y: cy },
        radiusX: radius.max(0.0),
        radiusY: radius.max(0.0),
    }
}

fn hue_color(hue: f32) -> Color {
    let h = hue * 6.0;
    let x = 1.0 - (h % 2.0 - 1.0).abs();
    match h as u32 {
        0 => [1.0, x, 0.0, 1.0],
        1 => [x, 1.0, 0.0, 1.0],
        2 => [0.0, 1.0, x, 1.0],
        3 => [0.0, x, 1.0, 1.0],
        4 => [x, 0.0, 1.0, 1.0],
        _ => [1.0, 0.0, x, 1.0],
    }
}

fn valid_monitor_dips(size: (f32, f32)) -> bool {
    size.0.is_finite() && size.1.is_finite() && size.0 > 0.0 && size.1 > 0.0
}

fn validated_present_scale(sx: f32, sy: f32) -> Result<(f32, f32)> {
    if !sx.is_finite() || !sy.is_finite() || sx <= 0.0 || sy <= 0.0 {
        return Err(Error::new(
            E_INVALIDARG,
            "Presentation scale must be finite and positive",
        ));
    }
    Ok((sx.clamp(0.25, 1.0), sy.clamp(0.25, 1.0)))
}

fn video_frame_layout(size: (u32, u32), original: (u32, u32)) -> Result<(u32, usize)> {
    validate_image_dimensions(size.0, size.1)?;
    validate_image_dimensions(original.0, original.1)?;
    let pitch = size
        .0
        .checked_mul(4)
        .ok_or_else(|| Error::new(E_INVALIDARG, "Video stride overflow"))?;
    let bytes = usize::try_from(u64::from(pitch) * u64::from(size.1))
        .map_err(|_| Error::new(E_INVALIDARG, "Video buffer size overflow"))?;
    Ok((pitch, bytes))
}

fn video_frame_luminance(pixels: &[u8]) -> f32 {
    let stride = (pixels.len() / 4 / 1024).max(1);
    let mut sum = 0.0;
    let mut count = 0;
    for bgra in pixels.as_chunks::<4>().0.iter().step_by(stride) {
        sum += average_luminance(&[bgra[2], bgra[1], bgra[0], bgra[3]]);
        count += 1;
    }
    if count == 0 { 0.25 } else { sum / count as f32 }
}

fn backdrop_dimensions(width: u32, height: u32) -> (u32, u32) {
    bounded_backdrop_dimensions(width, height, MAX_BACKDROP_EDGE)
}

fn bounded_backdrop_dimensions(width: u32, height: u32, max_edge: u32) -> (u32, u32) {
    let scale = (max_edge as f64 / width.max(height).max(1) as f64).min(1.0);
    (
        (width as f64 * scale).round().max(1.0) as u32,
        (height as f64 * scale).round().max(1.0) as u32,
    )
}

fn backdrop_pixels(image: &crate::PreparedImage) -> (u32, u32, Vec<u8>) {
    let (width, height) = backdrop_dimensions(image.width, image.height);
    let mut pixels = vec![0; width as usize * height as usize * 4];
    // Bilinear sampling avoids holding another full-size CPU image. The GPU
    // Gaussian blur removes detail after this bounded downsampling pass.
    for y in 0..height {
        let sy = ((y as f32 + 0.5) * image.height as f32 / height as f32 - 0.5)
            .clamp(0.0, (image.height - 1) as f32);
        let y0 = sy.floor() as u32;
        let y1 = (y0 + 1).min(image.height - 1);
        let fy = sy - y0 as f32;
        for x in 0..width {
            let sx = ((x as f32 + 0.5) * image.width as f32 / width as f32 - 0.5)
                .clamp(0.0, (image.width - 1) as f32);
            let x0 = sx.floor() as u32;
            let x1 = (x0 + 1).min(image.width - 1);
            let fx = sx - x0 as f32;
            for channel in 0..4 {
                let sample = |x: u32, y: u32| {
                    image.pixels[((y * image.width + x) * 4) as usize + channel] as f32
                };
                let top = sample(x0, y0) * (1.0 - fx) + sample(x1, y0) * fx;
                let bottom = sample(x0, y1) * (1.0 - fx) + sample(x1, y1) * fx;
                pixels[((y * width + x) * 4) as usize + channel] =
                    (top * (1.0 - fy) + bottom * fy).round() as u8;
            }
        }
    }
    (width, height, pixels)
}

/// Detects a small icon stored inside a jumbo Shell image-list canvas. Include
/// every visible pixel, including a shortcut overlay, in the same crop. Normal
/// artwork and small native icons retain their original transparent margins.
fn icon_crop_rect(pixels: &[u8], width: u32, height: u32) -> Option<(u32, u32, u32, u32)> {
    if width < 128 || height < 128 {
        return None;
    }
    let required = u64::from(width)
        .checked_mul(u64::from(height))?
        .checked_mul(4)?;
    if required > pixels.len() as u64 {
        return None;
    }
    let mut left = width;
    let mut top = height;
    let mut right = 0;
    let mut bottom = 0;
    for y in 0..height {
        for x in 0..width {
            if pixels[((y * width + x) * 4 + 3) as usize] > 8 {
                left = left.min(x);
                top = top.min(y);
                right = right.max(x + 1);
                bottom = bottom.max(y + 1);
            }
        }
    }
    if left >= right || top >= bottom {
        return None;
    }
    let content_width = right - left;
    let content_height = bottom - top;
    let content_edge = content_width.max(content_height);
    // Only normalize obvious transparent padding: the visible content must
    // occupy at most half of the source's shorter edge.
    if content_edge > width.min(height) / 2 {
        return None;
    }
    let padding = (content_edge as f32 * 0.04).ceil() as u32;
    let edge = (content_edge + padding * 2).min(width.min(height));
    let left = left
        .saturating_sub((edge - content_width) / 2)
        .min(width - edge);
    let top = top
        .saturating_sub((edge - content_height) / 2)
        .min(height - edge);
    Some((left, top, edge, edge))
}

fn native_rect(rect: Rect) -> D2D_RECT_F {
    D2D_RECT_F {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    }
}

fn color(value: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: value[0],
        g: value[1],
        b: value[2],
        a: value[3],
    }
}

fn bitmap_properties() -> D2D1_BITMAP_PROPERTIES1 {
    D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
        ..Default::default()
    }
}

pub(crate) fn validate_image_dimensions(width: u32, height: u32) -> Result<()> {
    if width == 0
        || height == 0
        || width > MAX_IMAGE_EDGE
        || height > MAX_IMAGE_EDGE
        || width as u64 * height as u64 > MAX_IMAGE_PIXELS
    {
        Err(Error::new(E_INVALIDARG, "图片尺寸无效或超过安全解码限制"))
    } else {
        Ok(())
    }
}

pub(crate) fn average_luminance(rgba: &[u8]) -> f32 {
    let mut sum = 0.0;
    let mut count = 0;
    // Sampling bounds work for both the 24x24 WIC sample and WebP fallback.
    let stride = (rgba.len() / 4 / 1024).max(1);
    for p in rgba.as_chunks::<4>().0.iter().step_by(stride) {
        let linear = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        sum += linear(p[0]) * 0.2126 + linear(p[1]) * 0.7152 + linear(p[2]) * 0.0722;
        count += 1;
    }
    if count == 0 { 0.25 } else { sum / count as f32 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapped_text_measurement_grows_for_narrow_rows() {
        let text = "这是需要完整显示的日历任务，自动换行后应当增加行高。";
        let style = TextStyle::new(14.0);
        let wide = measure_wrapped_text_height(text, 2_000.0, style);
        let narrow = measure_wrapped_text_height(text, 90.0, style);
        assert!(wide >= style.size * 1.25);
        assert!(narrow > wide * 2.0, "wide={wide}, narrow={narrow}");
        assert_eq!(
            narrow,
            measure_wrapped_text_height(
                text,
                90.0,
                TextStyle {
                    wrap: true,
                    ..style
                }
            )
        );
    }

    #[test]
    fn empty_wrapped_text_reserves_one_measured_line() {
        let style = TextStyle::new(18.0);
        let empty = measure_wrapped_text_height("", 200.0, style);
        assert_eq!(empty, measure_wrapped_text_height("国", 200.0, style));
        assert!(empty >= style.size * 1.25);
        assert!(empty.is_finite());
    }

    fn icon_pixels(width: u32, height: u32, bounds: (u32, u32, u32, u32)) -> Vec<u8> {
        let mut pixels = vec![0; width as usize * height as usize * 4];
        for y in bounds.1..bounds.3 {
            for x in bounds.0..bounds.2 {
                pixels[((y * width + x) * 4 + 3) as usize] = 255;
            }
        }
        pixels
    }

    #[test]
    fn normal_jumbo_icon_retains_its_canvas_and_margins() {
        let pixels = icon_pixels(256, 256, (16, 16, 240, 240));
        assert_eq!(icon_crop_rect(&pixels, 256, 256), None);
        let native = icon_pixels(64, 64, (8, 8, 56, 56));
        assert_eq!(icon_crop_rect(&native, 64, 64), None);
    }

    #[test]
    fn top_left_small_icon_gets_a_padded_square_crop() {
        let pixels = icon_pixels(256, 256, (0, 0, 48, 48));
        assert_eq!(icon_crop_rect(&pixels, 256, 256), Some((0, 0, 52, 52)));
    }

    #[test]
    fn centered_small_icon_gets_a_padded_square_crop() {
        let pixels = icon_pixels(256, 256, (104, 104, 152, 152));
        assert_eq!(icon_crop_rect(&pixels, 256, 256), Some((102, 102, 52, 52)));
    }

    #[test]
    fn transparent_jumbo_icon_is_not_cropped() {
        let mut pixels = vec![0; 256 * 256 * 4];
        assert_eq!(icon_crop_rect(&pixels, 256, 256), None);
        pixels[3] = 8;
        assert_eq!(icon_crop_rect(&pixels, 256, 256), None);
    }

    #[test]
    fn blur_bounds_map_to_the_same_wallpaper_destination_at_each_dpi_and_mode() {
        let viewport = Rect::new(0.0, 0.0, 2560.0, 1600.0);
        for dpi in [96.0, 144.0, 192.0] {
            let screen = Rect::new(
                0.0,
                0.0,
                viewport.width() * 96.0 / dpi,
                viewport.height() * 96.0 / dpi,
            );
            for mode in ["fill", "fit", "center"] {
                let destination =
                    image_destination(screen, 1920.0 * 96.0 / dpi, 1080.0 * 96.0 / dpi, mode);
                // Exercise both an unscaled input extent and a DPI-adjusted,
                // nonzero-origin effect extent, independent of D2D's choice.
                for bounds in [
                    Rect::new(0.0, 0.0, 1920.0, 1080.0),
                    Rect::new(
                        -8.0,
                        -5.0,
                        -8.0 + 1920.0 * 96.0 / dpi,
                        -5.0 + 1080.0 * 96.0 / dpi,
                    ),
                ] {
                    let transform = blur_transform_for_bounds(bounds, destination);
                    for (x, y, expected_x, expected_y) in [
                        (bounds.left, bounds.top, destination.left, destination.top),
                        (
                            bounds.right,
                            bounds.bottom,
                            destination.right,
                            destination.bottom,
                        ),
                    ] {
                        assert!((x * transform.M11 + transform.M31 - expected_x).abs() < 0.001);
                        assert!((y * transform.M22 + transform.M32 - expected_y).abs() < 0.001);
                    }
                }
            }
        }
    }

    #[test]
    #[ignore = "requires Direct2D GPU/WARP"]
    fn blurred_background_fills_entire_144_dpi_target() -> Result<()> {
        use windows::Win32::System::Com::{
            COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
        };
        struct Com;
        impl Drop for Com {
            fn drop(&mut self) {
                unsafe {
                    CoUninitialize();
                }
            }
        }
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        }
        let _com = Com;
        let graphics = Graphics::new()?;
        unsafe {
            let context = graphics
                .d2d
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            context.SetUnitMode(D2D1_UNIT_MODE_DIPS);
            context.SetDpi(144.0, 144.0);
            let dimensions = D2D_SIZE_U {
                width: 320,
                height: 240,
            };
            let mut properties = bitmap_properties();
            properties.dpiX = 144.0;
            properties.dpiY = 144.0;
            properties.bitmapOptions = D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW;
            let target = context.CreateBitmap(dimensions, None, 0, &properties)?;
            properties.bitmapOptions =
                D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW;
            let staging = context.CreateBitmap(dimensions, None, 0, &properties)?;
            let red_pixels = [0u8, 0, 255, 255].repeat(320 * 240);
            let source = context.CreateBitmap(
                dimensions,
                Some(red_pixels.as_ptr().cast()),
                320 * 4,
                &bitmap_properties(),
            )?;
            let viewport = Rect::new(0.0, 0.0, 320.0 * 96.0 / 144.0, 240.0 * 96.0 / 144.0);
            let destination =
                image_destination(viewport, viewport.width(), viewport.height(), "fill");
            let input = context.GetImageLocalBounds(&source)?;
            let deviation =
                (12.0 * (input.right - input.left) / destination.width()).clamp(0.1, 64.0);
            let effect = context.CreateEffect(&CLSID_D2D1GaussianBlur)?;
            effect.SetInput(0, &source, true);
            effect.SetValue(
                D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
                D2D1_PROPERTY_TYPE_FLOAT,
                &deviation.to_ne_bytes(),
            )?;
            effect.SetValue(
                D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32,
                D2D1_PROPERTY_TYPE_ENUM,
                &(D2D1_BORDER_MODE_HARD.0 as u32).to_ne_bytes(),
            )?;
            let output = effect.GetOutput()?;
            let bounds = context.GetImageLocalBounds(&output)?;
            let transform = blur_transform_for_bounds(
                Rect::new(bounds.left, bounds.top, bounds.right, bounds.bottom),
                destination,
            );
            eprintln!("input_bounds={input:?} output_bounds={bounds:?} transform={transform:?}");
            context.SetTarget(&target);
            context.BeginDraw();
            context.Clear(Some(&color([0.0, 0.0, 0.0, 1.0])));
            context.PushAxisAlignedClip(&native_rect(viewport), D2D1_ANTIALIAS_MODE_ALIASED);
            context.SetTransform(&transform);
            context.DrawImage(
                &output,
                None,
                None,
                D2D1_INTERPOLATION_MODE_LINEAR,
                D2D1_COMPOSITE_MODE_SOURCE_OVER,
            );
            context.SetTransform(&Matrix3x2::identity());
            context.PopAxisAlignedClip();
            context.EndDraw(None, None)?;
            context.SetTarget(None);
            staging.CopyFromBitmap(None, &target, None)?;
            let mapped = staging.Map(D2D1_MAP_OPTIONS_READ)?;
            let mut samples = Vec::new();
            for (x, y) in [
                (0, 0),
                (319, 0),
                (0, 239),
                (319, 239),
                (1, 1),
                (160, 120),
                (318, 238),
            ] {
                let pointer = mapped.bits.add(y * mapped.pitch as usize + x * 4);
                let pixel = [*pointer, *pointer.add(1), *pointer.add(2), *pointer.add(3)];
                samples.push(((x, y), pixel));
            }
            staging.Unmap()?;
            eprintln!("sample_pixels_bgra={samples:?}");
            for ((x, y), pixel) in samples {
                assert!(
                    pixel[2] > 200 && pixel[0] < 20,
                    "blur did not cover ({x},{y}): {pixel:?}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn backdrop_texture_stays_bounded_and_keeps_aspect_ratio() {
        assert_eq!(backdrop_dimensions(7680, 4320), (640, 360));
        assert_eq!(backdrop_dimensions(4320, 7680), (360, 640));
        assert_eq!(backdrop_dimensions(600, 400), (600, 400));
    }

    #[test]
    #[ignore = "requires an interactive Windows desktop and GPU/WARP"]
    fn video_frames_reuse_gpu_resources_and_refresh_backdrop_pixels() -> Result<()> {
        use windows::Win32::{
            System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
            UI::WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, WS_EX_NOREDIRECTIONBITMAP, WS_OVERLAPPEDWINDOW,
            },
        };
        struct Com;
        impl Drop for Com {
            fn drop(&mut self) {
                unsafe {
                    CoUninitialize();
                }
            }
        }
        struct Window(HWND);
        impl Drop for Window {
            fn drop(&mut self) {
                unsafe {
                    let _ = DestroyWindow(self.0);
                }
            }
        }
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        }
        let _com = Com;
        let window = Window(unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP,
                w!("STATIC"),
                w!("Video pixel test"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                640,
                480,
                None,
                None,
                None,
                None,
            )?
        });
        let mut canvas = Canvas::new_opaque(window.0)?;
        canvas.resize(320, 240)?;
        canvas.set_dpi(144.0);
        canvas.set_present_scale(0.5, 0.5)?;
        let desc = unsafe { canvas.swapchain.GetDesc1()? };
        assert_eq!((desc.Width, desc.Height), (320, 240));
        assert_eq!(desc.AlphaMode, DXGI_ALPHA_MODE_IGNORE);
        let mut context_dpi = (0.0, 0.0);
        unsafe {
            canvas
                .context
                .GetDpi(&mut context_dpi.0, &mut context_dpi.1);
        }
        assert_eq!(context_dpi, (72.0, 72.0));
        let mut properties = bitmap_properties();
        properties.bitmapOptions = D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW;
        let staging = unsafe {
            canvas.context.CreateBitmap(
                D2D_SIZE_U {
                    width: 256,
                    height: 144,
                },
                None,
                0,
                &properties,
            )?
        };
        let mut resource_identity = None;
        for expected in [
            [0, 0, 255, 255],
            [255, 0, 0, 255],
            [255, 255, 255, 255],
            [0, 0, 0, 255],
        ] {
            canvas.update_video_frame_cpu(&expected.repeat(640 * 360), (640, 360), (3840, 2160))?;
            canvas.sync_shared_backdrop_from_background((640.0, 480.0), "fill", 0.0)?;
            canvas.begin();
            canvas.background(Rect::new(0.0, 0.0, 640.0, 480.0), "fill", 0.0, 12.0);
            canvas.end()?;
            let resources = canvas.video_backdrop.as_ref().unwrap();
            assert!(
                canvas.blur.is_none(),
                "video must not create a full-resolution blur effect"
            );
            assert_eq!(canvas.video_blur.as_ref().unwrap().size, (480, 270));
            let identities = [
                Interface::as_raw(canvas.background.as_ref().unwrap()) as usize,
                Interface::as_raw(canvas.background_texture.as_ref().unwrap()) as usize,
                Interface::as_raw(&resources.downsample) as usize,
                Interface::as_raw(&resources.output) as usize,
                Interface::as_raw(&resources.blur) as usize,
                Interface::as_raw(&canvas.video_blur.as_ref().unwrap().blur) as usize,
                Interface::as_raw(&canvas.video_blur.as_ref().unwrap().downsample) as usize,
                Interface::as_raw(&canvas.video_blur.as_ref().unwrap().output) as usize,
            ];
            if let Some(previous) = resource_identity {
                assert_eq!(previous, identities);
            }
            resource_identity = Some(identities);
            let backdrop = canvas
                .graphics
                .backdrop
                .borrow()
                .as_ref()
                .unwrap()
                .bitmap
                .clone();
            unsafe {
                staging.CopyFromBitmap(None, &backdrop, None)?;
                let mapped = staging.Map(D2D1_MAP_OPTIONS_READ)?;
                let pixel = mapped.bits.add(72 * mapped.pitch as usize + 128 * 4);
                let actual = [*pixel, *pixel.add(1), *pixel.add(2), *pixel.add(3)];
                staging.Unmap()?;
                for channel in 0..4 {
                    assert!(
                        actual[channel].abs_diff(expected[channel]) <= 2,
                        "stale backdrop: expected {expected:?}, got {actual:?}"
                    );
                }
            }
            unsafe {
                let blur = &canvas.video_blur.as_ref().unwrap().output;
                staging.CopyFromBitmap(
                    None,
                    blur,
                    Some(&D2D_RECT_U {
                        left: 0,
                        top: 0,
                        right: 256,
                        bottom: 144,
                    }),
                )?;
                let mapped = staging.Map(D2D1_MAP_OPTIONS_READ)?;
                let pixel = mapped.bits.add(72 * mapped.pitch as usize + 128 * 4);
                let actual = [*pixel, *pixel.add(1), *pixel.add(2), *pixel.add(3)];
                staging.Unmap()?;
                for channel in 0..4 {
                    assert!(
                        actual[channel].abs_diff(expected[channel]) <= 2,
                        "stale bounded video blur: expected {expected:?}, got {actual:?}"
                    );
                }
            }
        }
        // Inspect the opaque BGRA history before it is published to DComp.
        // The probe exists only in unit-test builds; production has no readback.
        assert!(canvas.sync_live_video_backdrop((640.0, 400.0), "fill", 0.0)?);
        let live_staging = unsafe {
            canvas.context.CreateBitmap(
                D2D_SIZE_U {
                    width: 256,
                    height: 160,
                },
                None,
                0,
                &properties,
            )?
        };
        canvas.live_video_backdrop.as_mut().unwrap().pixel_probe = Some(live_staging.clone());
        let peer_window = Window(unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP,
                w!("STATIC"),
                w!("Live backdrop peer"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                320,
                240,
                None,
                None,
                None,
                None,
            )?
        });
        let mut peer = Canvas::new(peer_window.0)?;
        let second_window = Window(unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP,
                w!("STATIC"),
                w!("Second live backdrop peer"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                320,
                240,
                None,
                None,
                None,
                None,
            )?
        });
        let mut second_peer = Canvas::new(second_window.0)?;
        let card = Rect::new(10.0, 10.0, 200.0, 180.0);
        let handle = canvas
            .graphics
            .backdrop
            .borrow()
            .as_ref()
            .unwrap()
            .live
            .clone()
            .unwrap();
        peer.update_live_backdrop_layer(&handle, card, 16.0, (30.0, 20.0))?;
        second_peer.update_live_backdrop_layer(&handle, card, 0.0, (230.0, 20.0))?;
        second_peer.begin();
        second_peer.clear([0.0; 4]);
        second_peer.frosted_card(card, (230.0, 20.0), 0.0, [0.0; 4], [0.0; 4], [0.0; 4], 0.0);
        second_peer.end()?;
        let second_present_count = unsafe { second_peer.swapchain.GetLastPresentCount()? };
        peer.begin();
        peer.clear([0.0; 4]);
        peer.frosted_card(
            card,
            (30.0, 20.0),
            16.0,
            [0.0; 4],
            [0.0; 4],
            [0.0, 0.0, 0.0, 1.0],
            0.0,
        );
        peer.end()?;
        let peer_present_count = unsafe { peer.swapchain.GetLastPresentCount()? };
        // Start this independent cut sequence without the unrelated setup's
        // black history. Red<->blue/green and white<->black then exceed the
        // explicit cut threshold even at the smallest temporal base weight.
        canvas.live_video_backdrop.as_mut().unwrap().history_valid = false;
        let mut live_identity = None;
        for expected in [
            [0u8, 0, 255, 255],
            [255, 0, 0, 255],
            [0, 255, 0, 255],
            [255; 4],
            [0, 0, 0, 255],
        ] {
            canvas.update_video_frame_cpu(&expected.repeat(640 * 360), (640, 360), (3840, 2160))?;
            assert!(!canvas.sync_live_video_backdrop((640.0, 400.0), "fill", 0.0)?);
            canvas.begin();
            canvas.background(Rect::new(0.0, 0.0, 640.0, 400.0), "fill", 0.0, 0.0);
            canvas.end()?;
            let live = canvas.live_video_backdrop.as_ref().unwrap();
            let identities = [
                Interface::as_raw(&live.surface) as usize,
                Interface::as_raw(&live.history[0].0) as usize,
                Interface::as_raw(&live.history[1].0) as usize,
                Interface::as_raw(&live.blurred) as usize,
                Interface::as_raw(&live.downsample) as usize,
                Interface::as_raw(&live.blur) as usize,
                Interface::as_raw(&live.pyramid.stages[0].1) as usize,
            ];
            if let Some(previous) = live_identity {
                assert_eq!(previous, identities);
            }
            live_identity = Some(identities);
            unsafe {
                let mapped = live_staging.Map(D2D1_MAP_OPTIONS_READ)?;
                let pixel = mapped.bits.add(80 * mapped.pitch as usize + 128 * 4);
                let actual = [*pixel, *pixel.add(1), *pixel.add(2), *pixel.add(3)];
                live_staging.Unmap()?;
                for channel in 0..3 {
                    assert!(
                        actual[channel].abs_diff(expected[channel]) <= 2,
                        "scene cut should publish the current frame: expected {expected:?}, got {actual:?}"
                    );
                }
                assert_eq!(
                    peer.swapchain.GetLastPresentCount()?,
                    peer_present_count,
                    "live backdrop updates must not repaint peer foregrounds"
                );
                assert_eq!(
                    second_peer.swapchain.GetLastPresentCount()?,
                    second_present_count
                );
            }
            for pane in [&peer, &second_peer] {
                let layer = pane.live_backdrop_layer.as_ref().unwrap();
                assert!(layer.attached);
                assert_eq!(layer.bound_surface, identities[0]);
            }
        }
        // Use deterministic frame times to exercise the production effect graph
        // at every quality's cadence, rather than depending on test execution speed.
        let clock = Instant::now();
        for fps in [10u32, 20, 30, 60] {
            let mut live = LiveVideoBackdrop::new(&canvas.graphics, (256, 160))?;
            for (index, (gray, mode, source_pixel)) in [
                (100u8, "fill", 100u8),
                (112, "fill", 100),
                (120, "fit", 120),
            ]
            .into_iter()
            .enumerate()
            {
                canvas.update_video_frame_cpu(
                    &[gray, gray, gray, 255].repeat(640 * 360),
                    (640, 360),
                    (3840, 2160),
                )?;
                let destination =
                    image_destination(Rect::new(0.0, 0.0, 640.0, 400.0), 640.0, 360.0, mode);
                live.render_at(
                    canvas.background.as_ref().unwrap(),
                    Rect::new(0.0, 0.0, 640.0, 360.0),
                    (640.0, 400.0),
                    destination,
                    8.8,
                    clock + std::time::Duration::from_secs_f64(index as f64 / fps as f64),
                )?;
                unsafe {
                    live_staging.CopyFromBitmap(None, &live.history[live.history_index].1, None)?;
                    let mapped = live_staging.Map(D2D1_MAP_OPTIONS_READ)?;
                    let pixel = *mapped.bits.add(80 * mapped.pitch as usize + 128 * 4);
                    live_staging.Unmap()?;
                    let expected = if index == 1 {
                        let weight = (temporal_alpha_min(1.0 / fps as f32)
                            + TEMPORAL_AVG_SLOPE * 12.0 / 255.0)
                            .min(1.0);
                        100.0 + 12.0 * weight
                    } else {
                        source_pixel as f32
                    };
                    assert!(
                        (pixel as f32 - expected).abs() <= 2.0,
                        "{fps}Hz {mode}: gray input {gray}, expected {expected}, got {pixel}"
                    );
                    canvas.graphics.composition.Commit()?;
                }
            }
            // A visible 64/255 highlight change must no longer bypass smoothing.
            live.history_valid = false;
            for (index, gray) in [100u8, 164].into_iter().enumerate() {
                canvas.update_video_frame_cpu(
                    &[gray, gray, gray, 255].repeat(640 * 360),
                    (640, 360),
                    (3840, 2160),
                )?;
                live.render_at(
                    canvas.background.as_ref().unwrap(),
                    Rect::new(0.0, 0.0, 640.0, 360.0),
                    (640.0, 400.0),
                    Rect::new(0.0, 0.0, 640.0, 400.0),
                    8.8,
                    clock + std::time::Duration::from_secs_f64(1.0 + index as f64 / fps as f64),
                )?;
                unsafe {
                    live_staging.CopyFromBitmap(None, &live.history[live.history_index].1, None)?;
                    let mapped = live_staging.Map(D2D1_MAP_OPTIONS_READ)?;
                    let pixel = *mapped.bits.add(80 * mapped.pitch as usize + 128 * 4);
                    live_staging.Unmap()?;
                    if index == 1 {
                        let expected = 100.0
                            + 64.0
                                * (temporal_alpha_min(1.0 / fps as f32)
                                    + TEMPORAL_AVG_SLOPE * 64.0 / 255.0);
                        eprintln!(
                            "temporal {fps}Hz: gray 100->164, actual={pixel}, expected={expected:.2}"
                        );
                        assert!((pixel as f32 - expected).abs() <= 2.0);
                        assert!(
                            pixel < 152,
                            "{fps}Hz highlight smoothing was bypassed: {pixel}"
                        );
                    }
                    canvas.graphics.composition.Commit()?;
                }
            }
        }
        // Opaque panels detach the live composition child immediately.
        peer.begin();
        peer.clear([0.0; 4]);
        peer.frosted_card(
            card,
            (30.0, 20.0),
            16.0,
            [0.1, 0.1, 0.1, 1.0],
            [0.0; 4],
            [0.0; 4],
            0.0,
        );
        peer.end()?;
        assert!(!peer.live_backdrop_layer.as_ref().unwrap().attached);
        peer.update_live_backdrop_layer(&handle, card, 16.0, (30.0, 20.0))?;
        canvas.clear_live_video_backdrop();
        peer.begin();
        peer.clear([0.0; 4]);
        peer.frosted_card(card, (30.0, 20.0), 16.0, [0.0; 4], [0.0; 4], [0.0; 4], 0.0);
        peer.end()?;
        assert!(!peer.live_backdrop_layer.as_ref().unwrap().attached);
        assert!(
            peer.backdrop_brush.is_some(),
            "static fallback uses the bitmap brush"
        );
        // Test a clearly visible light, not a 1-LSB peak that could disappear
        // undetected. The source moves across fractional final-sample phases.
        canvas.clear_live_video_backdrop();
        canvas.set_dpi(96.0);
        let frame_size = (1920, 1080);
        let monitor = (1920.0, 1080.0);
        let mut pixels = [0u8, 0, 0, 255].repeat(frame_size.0 as usize * frame_size.1 as usize);
        for fps in [10u32, 20, 30, 60] {
            let mut live = LiveVideoBackdrop::new(&canvas.graphics, (256, 144))?;
            let mut peaks = [0u8; 12];
            for (step, peak) in peaks.iter_mut().enumerate() {
                for y in 528..552 {
                    let row = (y * frame_size.0 as usize + 948) * 4;
                    for pixel in pixels[row..row + 48 * 4].as_chunks_mut::<4>().0 {
                        pixel[..3].fill(0);
                    }
                    for x in step * 2..step * 2 + 24 {
                        pixels[row + x * 4..row + x * 4 + 3].fill(255);
                    }
                }
                canvas.update_video_frame_cpu(&pixels, frame_size, frame_size)?;
                live.render_at(
                    canvas.background.as_ref().unwrap(),
                    Rect::new(0.0, 0.0, 1920.0, 1080.0),
                    monitor,
                    Rect::new(0.0, 0.0, monitor.0, monitor.1),
                    22.0 * 256.0 / 1920.0,
                    clock + std::time::Duration::from_secs_f64(step as f64 / fps as f64),
                )?;
                unsafe {
                    staging.CopyFromBitmap(None, &live.history[live.history_index].1, None)?;
                    let mapped = staging.Map(D2D1_MAP_OPTIONS_READ)?;
                    for y in 60..84 {
                        for x in 116..140 {
                            *peak =
                                (*peak).max(*mapped.bits.add(y * mapped.pitch as usize + x * 4));
                        }
                    }
                    staging.Unmap()?;
                    canvas.graphics.composition.Commit()?;
                }
            }
            let darkest = *peaks.iter().min().unwrap();
            let brightest = *peaks.iter().max().unwrap();
            eprintln!("moving 24x24 highlight {fps}Hz: {peaks:?}");
            assert!(
                darkest >= 25 && brightest - darkest <= 3,
                "unstable moving highlight {fps}Hz: {peaks:?}"
            );
        }
        // Exercise odd pyramid levels and the prefilter's fit/fill clip and
        // translation on nonuniform content, not just uniformly colored frames.
        let odd_size = (919u32, 721u32);
        let mut odd_pixels = vec![0u8; odd_size.0 as usize * odd_size.1 as usize * 4];
        for row in odd_pixels.chunks_exact_mut(odd_size.0 as usize * 4) {
            for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                *pixel = if x < odd_size.0 as usize / 2 {
                    [0, 0, 255, 255]
                } else {
                    [255, 0, 0, 255]
                };
            }
        }
        canvas.update_video_frame_cpu(&odd_pixels, odd_size, odd_size)?;
        for mode in ["fill", "fit"] {
            let mut live = LiveVideoBackdrop::new(&canvas.graphics, (256, 144))?;
            let destination = image_destination(
                Rect::new(0.0, 0.0, monitor.0, monitor.1),
                odd_size.0 as f32,
                odd_size.1 as f32,
                mode,
            );
            live.render_at(
                canvas.background.as_ref().unwrap(),
                Rect::new(0.0, 0.0, odd_size.0 as f32, odd_size.1 as f32),
                monitor,
                destination,
                22.0 * 256.0 / monitor.0,
                clock,
            )?;
            assert!(!live.pyramid.stages.is_empty());
            unsafe {
                staging.CopyFromBitmap(None, &live.history[live.history_index].1, None)?;
                let mapped = staging.Map(D2D1_MAP_OPTIONS_READ)?;
                let samples = [16usize, 64, 192, 240].map(|x| {
                    let pixel = mapped.bits.add(72 * mapped.pitch as usize + x * 4);
                    [*pixel, *pixel.add(1), *pixel.add(2), *pixel.add(3)]
                });
                staging.Unmap()?;
                let expected = if mode == "fit" {
                    [
                        [0, 0, 0, 255],
                        [0, 0, 255, 255],
                        [255, 0, 0, 255],
                        [0, 0, 0, 255],
                    ]
                } else {
                    [
                        [0, 0, 255, 255],
                        [0, 0, 255, 255],
                        [255, 0, 0, 255],
                        [255, 0, 0, 255],
                    ]
                };
                for (actual, expected) in samples.into_iter().zip(expected) {
                    for channel in 0..4 {
                        assert!(
                            actual[channel].abs_diff(expected[channel]) <= 2,
                            "odd-sized {mode} prefilter mapping: expected {expected:?}, got {actual:?}"
                        );
                    }
                }
                canvas.graphics.composition.Commit()?;
            }
        }
        canvas.clear_live_video_backdrop();
        canvas.set_dpi(144.0);

        // Separate producer devices exercise the actual shared-handle path,
        // key handoff, nonblocking rejection and the three-entry opened cache.
        let producer = Graphics::new()?;
        let mut producer_textures = Vec::new();
        for expected in [
            [0, 0, 255, 255],
            [255, 0, 0, 255],
            [0, 255, 0, 255],
            [255, 255, 255, 255],
        ] {
            unsafe {
                let mut texture = None;
                producer.d3d.CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: 640,
                        Height: 360,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_DEFAULT,
                        BindFlags: (D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET).0 as u32,
                        MiscFlags: D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(&mut texture),
                )?;
                let texture = texture.unwrap();
                let resource: IDXGIResource = texture.cast()?;
                let handle = resource.GetSharedHandle()?;
                let mutex: IDXGIKeyedMutex = texture.cast()?;
                assert_eq!(
                    canvas
                        .update_video_frame_shared(handle, (640, 360), (3840, 2160))
                        .unwrap_err()
                        .code(),
                    DXGI_ERROR_WAS_STILL_DRAWING,
                );
                let status =
                    (Interface::vtable(&mutex).AcquireSync)(Interface::as_raw(&mutex), 0, 0);
                assert_eq!(status.0, 0);
                let pixels = expected.repeat(640 * 360);
                producer.d3d_context.UpdateSubresource(
                    &texture,
                    0,
                    None,
                    pixels.as_ptr().cast(),
                    640 * 4,
                    0,
                );
                producer.d3d_context.Flush();
                mutex.ReleaseSync(1)?;
                canvas.update_video_frame_shared(handle, (640, 360), (3840, 2160))?;
                // The consumer must release key 0 before returning.
                let status =
                    (Interface::vtable(&mutex).AcquireSync)(Interface::as_raw(&mutex), 0, 0);
                assert_eq!(status.0, 0);
                mutex.ReleaseSync(0)?;
                canvas.sync_shared_backdrop_from_background((640.0, 480.0), "fill", 0.0)?;
                let backdrop = canvas
                    .graphics
                    .backdrop
                    .borrow()
                    .as_ref()
                    .unwrap()
                    .bitmap
                    .clone();
                staging.CopyFromBitmap(None, &backdrop, None)?;
                let mapped = staging.Map(D2D1_MAP_OPTIONS_READ)?;
                let pixel = mapped.bits.add(72 * mapped.pitch as usize + 128 * 4);
                let actual = [*pixel, *pixel.add(1), *pixel.add(2), *pixel.add(3)];
                staging.Unmap()?;
                for channel in 0..4 {
                    assert!(
                        actual[channel].abs_diff(expected[channel]) <= 2,
                        "stale shared frame: expected {expected:?}, got {actual:?}"
                    );
                }
                assert!(canvas.shared_video_textures.len() <= MAX_SHARED_VIDEO_TEXTURES);
                producer_textures.push(texture);
            }
        }
        assert_eq!(
            canvas.shared_video_textures.len(),
            MAX_SHARED_VIDEO_TEXTURES
        );
        canvas.recover()?;
        let desc = unsafe { canvas.swapchain.GetDesc1()? };
        assert_eq!((desc.Width, desc.Height), (320, 240));
        assert_eq!(desc.AlphaMode, DXGI_ALPHA_MODE_IGNORE);
        assert_eq!(canvas.present_scale, (0.5, 0.5));
        assert_eq!(canvas.dpi(), 144.0);
        unsafe {
            canvas
                .context
                .GetDpi(&mut context_dpi.0, &mut context_dpi.1);
        }
        assert_eq!(context_dpi, (72.0, 72.0));
        Ok(())
    }

    #[test]
    fn live_clip_keeps_physical_edges_and_radii_at_each_dpi() {
        let card = Rect::new(8.0, 12.0, 308.0, 212.0);
        for dpi in [96.0, 144.0, 192.0] {
            let scale = dpi / 96.0;
            for radius in [0.0, 12.0] {
                let (pixels, physical_radius) = live_backdrop_clip_pixels(card, radius, dpi);
                assert_eq!(
                    pixels,
                    Rect::new(8.0 * scale, 12.0 * scale, 308.0 * scale, 212.0 * scale)
                );
                assert_eq!(physical_radius, radius * scale);
            }
        }
    }

    #[test]
    fn live_transform_maps_the_shared_monitor_to_each_window() {
        for dpi in [96.0, 144.0, 192.0] {
            let scale = dpi / 96.0;
            let matrix =
                live_backdrop_visual_transform((1280.0, 800.0), (192, 120), (140.0, 60.0), dpi);
            assert_eq!((matrix.M31, matrix.M32), (-140.0 * scale, -60.0 * scale));
            assert!((192.0 * matrix.M11 + matrix.M31 - (1280.0 - 140.0) * scale).abs() < 0.001);
            assert!((120.0 * matrix.M22 + matrix.M32 - (800.0 - 60.0) * scale).abs() < 0.001);
            assert_eq!((matrix.M12, matrix.M21), (0.0, 0.0));
        }
    }

    #[test]
    fn outer_shadow_inner_edges_stay_outside_the_card() {
        let card = Rect::new(20.0, 30.0, 400.0, 300.0);
        for (offset, width) in [(6.0, 2.4), (4.2, 2.2), (2.5, 2.0), (1.0, 2.0)] {
            let ring = shadow_ring_rect(card, offset);
            assert!(ring.left + width / 2.0 <= card.left);
            assert!(ring.top + width / 2.0 <= card.top);
            assert!(ring.right - width / 2.0 >= card.right);
            assert!(ring.bottom - width / 2.0 >= card.bottom);
        }
    }

    #[test]
    fn frosted_brush_maps_texture_to_monitor_relative_card() {
        let transform = frosted_brush_transform(
            Rect::new(-100.0, 25.0, 1820.0, 1105.0),
            (192.0, 108.0),
            (240.0, 80.0),
        );
        assert_eq!((transform.M11, transform.M22), (10.0, 10.0));
        assert_eq!((transform.M12, transform.M21), (0.0, 0.0));
        assert_eq!((transform.M31, transform.M32), (-340.0, -55.0));
        assert_eq!(192.0 * transform.M11 + transform.M31, 1820.0 - 240.0);
        assert_eq!(108.0 * transform.M22 + transform.M32, 1105.0 - 80.0);
    }

    #[test]
    fn combined_frosted_overlay_matches_dim_then_tint() {
        for background in [0.0, 0.5, 1.0] {
            for dim in [0.0, 0.2, 0.8, 1.0] {
                for alpha in [0.0, 0.3, 0.9, 1.0] {
                    let tint = [0.1, 0.4, 0.8, alpha];
                    let combined = combine_frosted_overlay(dim, tint);
                    for channel in 0..3 {
                        let sequential =
                            background * (1.0 - dim) * (1.0 - alpha) + tint[channel] * alpha;
                        let merged =
                            background * (1.0 - combined[3]) + combined[channel] * combined[3];
                        assert!((merged - sequential).abs() < 1e-5);
                    }
                }
            }
        }
        assert_eq!(combine_frosted_overlay(0.0, [0.0; 4]), [0.0; 4]);
    }

    #[test]
    fn frosted_crop_only_clips_monitor_or_letterbox_boundaries() {
        let card = Rect::new(10.0, 20.0, 210.0, 180.0);
        assert!(!frosted_needs_crop(card, card));
        assert!(!frosted_needs_crop(
            card,
            Rect::new(10.1, 20.1, 209.9, 179.9)
        ));
        for crop in [
            Rect::new(11.0, 20.0, 210.0, 180.0),
            Rect::new(10.0, 21.0, 210.0, 180.0),
            Rect::new(10.0, 20.0, 209.0, 180.0),
            Rect::new(10.0, 20.0, 210.0, 179.0),
        ] {
            assert!(frosted_needs_crop(card, crop));
        }
    }

    #[test]
    fn video_backdrop_is_at_most_256_pixels_without_upscaling() {
        assert_eq!(
            bounded_backdrop_dimensions(3840, 2160, MAX_VIDEO_BACKDROP_EDGE),
            (256, 144)
        );
        assert_eq!(
            bounded_backdrop_dimensions(2160, 3840, MAX_VIDEO_BACKDROP_EDGE),
            (144, 256)
        );
        assert_eq!(
            bounded_backdrop_dimensions(160, 90, MAX_VIDEO_BACKDROP_EDGE),
            (160, 90)
        );
    }

    #[test]
    fn downsample_pyramid_keeps_every_step_within_2x_without_upscaling() {
        for (source, target) in [
            ((3840u32, 2160u32), (256, 144)),
            ((1920, 1080), (256, 144)),
            ((1280, 720), (480, 270)),
            ((2160, 3840), (144, 256)),
            ((1999, 1543), (253, 193)),
            ((3001, 17), (256, 16)),
            ((160, 90), (160, 90)),
        ] {
            let mut previous = source;
            for next in downsample_pyramid_sizes(source, target)
                .into_iter()
                .chain([target])
            {
                assert!(next.0 <= previous.0 && next.1 <= previous.1);
                assert!(previous.0 <= 2 * next.0 && previous.1 <= 2 * next.1);
                previous = next;
            }
        }
        assert_eq!(
            downsample_pyramid_sizes((1920, 1080), (256, 144)),
            [(960, 540), (480, 270)]
        );
        assert!(downsample_pyramid_sizes((160, 90), (256, 144)).is_empty());
    }

    #[test]
    fn prefilter_sigmas_conserve_total_blur_and_skip_near_identity_scales() {
        for (source, dest) in [
            ((256.0, 144.0), (256.0, 144.0)),
            ((260.0, 146.0), (256.0, 144.0)),
        ] {
            assert_eq!(prefilter_sigmas(source, dest, 2.93), (0.0, 2.93));
        }
        for (source, dest, deviation) in [
            ((480.0, 270.0), (256.0, 144.0), 2.93),
            ((480.0, 270.0), (256.0, 160.0), 8.8),
            ((960.0, 541.0), (480.0, 270.0), 12.0),
        ] {
            let (sigma_pre, sigma_main) = prefilter_sigmas(source, dest, deviation);
            let ratio = (source.0 / dest.0).max(source.1 / dest.1);
            assert!((sigma_pre - 0.50 * ratio).abs() < 0.001);
            let combined = ((sigma_pre / ratio).powi(2) + sigma_main.powi(2)).sqrt();
            assert!((combined - deviation).abs() < 0.001);
        }
    }

    #[test]
    fn temporal_smoothing_weight_softens_small_deltas_and_snaps_on_cuts() {
        let alpha = |fps: f32, delta: [f32; 3]| {
            let matrix = temporal_weight_matrix(temporal_alpha_min(1.0 / fps));
            (matrix[19]
                + matrix[3] * delta[0].abs()
                + matrix[7] * delta[1].abs()
                + matrix[11] * delta[2].abs())
            .clamp(0.0, 1.0)
        };
        let a60 = temporal_alpha_min(1.0 / 60.0);
        let a30 = temporal_alpha_min(1.0 / 30.0);
        let a20 = temporal_alpha_min(1.0 / 20.0);
        let a10 = temporal_alpha_min(1.0 / 10.0);
        assert_eq!(a60, TEMPORAL_ALPHA_FLOOR);
        assert_eq!(a30, TEMPORAL_ALPHA_FLOOR);
        assert!(a20 > a30 && a10 > a20 && a10 < TEMPORAL_ALPHA_CEIL);
        for fps in [10.0, 20.0, 30.0, 60.0] {
            assert!(alpha(fps, [0.10; 3]) < 0.60);
            assert!(alpha(fps, [0.25; 3]) < 0.80);
            assert_eq!(alpha(fps, [1.0, 0.0, 1.0]), 1.0);
            assert_eq!(alpha(fps, [1.0, 1.0, 1.0]), 1.0);
        }
        assert!(alpha(30.0, [0.25; 3]) < 0.55);
        for dt in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1.0, 0.0, 10.0] {
            assert!((TEMPORAL_ALPHA_FLOOR..=TEMPORAL_ALPHA_CEIL).contains(&temporal_alpha_min(dt)));
        }
    }

    #[test]
    fn video_blur_is_at_most_480_pixels_without_upscaling() {
        assert_eq!(
            bounded_backdrop_dimensions(3840, 2160, MAX_VIDEO_BLUR_EDGE),
            (480, 270)
        );
        assert_eq!(
            bounded_backdrop_dimensions(2160, 3840, MAX_VIDEO_BLUR_EDGE),
            (270, 480)
        );
        assert_eq!(
            bounded_backdrop_dimensions(320, 180, MAX_VIDEO_BLUR_EDGE),
            (320, 180)
        );
    }

    #[test]
    fn present_scale_clamps_each_axis_and_rejects_nonfinite_or_nonpositive_values() {
        assert_eq!(validated_present_scale(0.5, 0.75).unwrap(), (0.5, 0.75));
        assert_eq!(validated_present_scale(0.1, 2.0).unwrap(), (0.25, 1.0));
        for value in [0.0, -1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(validated_present_scale(value, 1.0).is_err());
            assert!(validated_present_scale(1.0, value).is_err());
        }
    }

    #[test]
    fn video_frame_layout_rejects_invalid_sizes_before_upload() {
        assert_eq!(
            video_frame_layout((640, 360), (3840, 2160)).unwrap(),
            (2560, 921_600)
        );
        assert!(video_frame_layout((0, 360), (3840, 2160)).is_err());
        assert!(video_frame_layout((640, 360), (0, 2160)).is_err());
        assert!(video_frame_layout((u32::MAX, 2), (3840, 2160)).is_err());
        assert!(video_frame_layout((16_000, 16_000), (16_000, 16_000)).is_err());
    }

    #[test]
    fn video_luminance_reads_bgra_and_monitor_geometry_rejects_nonfinite_values() {
        assert!((video_frame_luminance(&[0, 0, 255, 255]) - 0.2126).abs() < 0.0001);
        assert!((video_frame_luminance(&[255, 0, 0, 255]) - 0.0722).abs() < 0.0001);
        assert!(valid_monitor_dips((1920.0, 1080.0)));
        for size in [
            (0.0, 1.0),
            (1.0, -1.0),
            (f32::NAN, 1.0),
            (1.0, f32::INFINITY),
        ] {
            assert!(!valid_monitor_dips(size));
        }
    }

    #[test]
    fn rejects_image_bombs_before_wic_expansion() {
        assert!(validate_image_dimensions(3840, 2160).is_ok());
        assert!(validate_image_dimensions(0, 100).is_err());
        assert!(validate_image_dimensions(200_000, 100).is_err());
        assert!(validate_image_dimensions(16_000, 16_000).is_err());
    }

    #[test]
    fn luminance_is_linear_and_handles_empty_samples() {
        assert_eq!(average_luminance(&[0, 0, 0, 255]), 0.0);
        assert!((average_luminance(&[255, 255, 255, 255]) - 1.0).abs() < 0.0001);
        assert!((average_luminance(&[128, 128, 128, 255]) - 0.21586).abs() < 0.001);
        assert_eq!(average_luminance(&[]), 0.25);
    }
}
