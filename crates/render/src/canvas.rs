use crate::{Color, FontWeight, Glyph, Rect, TextAlign, TextStyle, VAlign, image_destination};
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    rc::{Rc, Weak},
};
use windows::{
    Win32::{
        Foundation::{E_FAIL, E_INVALIDARG, HMODULE, HWND, RECT},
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
const MAX_THUMBNAIL_CACHE: usize = 20;
const MAX_FORMAT_CACHE: usize = 96;
const MAX_BACKDROP_EDGE: u32 = 640;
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

struct SharedBackdrop {
    bitmap: ID2D1Bitmap1,
    path: PathBuf,
    // Original physical pixels, rather than the reduced texture dimensions.
    source_size: (u32, u32),
    monitor_dips: (f32, f32),
    scale_mode: String,
    dim: f32,
    luminance: f32,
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

/// A GPU-backed transparent composition surface for one native HWND.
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
    brush: ID2D1SolidColorBrush,
    dpi: f32,
    width: u32,
    height: u32,
    drawing: bool,
    background: Option<ID2D1Bitmap1>,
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
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                ..Default::default()
            };
            let swapchain = factory.CreateSwapChainForComposition(&graphics.d3d, &desc, None)?;
            // Render behind native EDIT/BUTTON child controls in memo/settings
            // windows. A topmost composition target would cover those HWNDs.
            let target = graphics.composition.CreateTargetForHwnd(hwnd, false)?;
            let visual = graphics.composition.CreateVisual()?;
            visual.SetContent(&swapchain)?;
            target.SetRoot(&visual)?;
            let brush = context.CreateSolidColorBrush(&color([1.0; 4]), None)?;
            let mut canvas = Self {
                hwnd,
                graphics,
                context,
                swapchain,
                target: Some(target),
                visual,
                brush,
                dpi,
                width,
                height,
                drawing: false,
                background: None,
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
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: self.dpi,
                    dpiY: self.dpi,
                    bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                    ..Default::default()
                }),
            )?;
            self.context.SetTarget(&bitmap);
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
            self.context.SetDpi(self.dpi, self.dpi);
        }
    }

    pub fn dpi(&self) -> f32 {
        self.dpi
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
        SHARED.with(|cell| *cell.borrow_mut() = Weak::new());
        let mut replacement = Self::new(self.hwnd)?;
        replacement.set_dpi(dpi);
        if let Some(path) = path {
            replacement.set_background(&path)?;
        }
        if let Some((path, monitor_dips, scale_mode, dim)) = backdrop {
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
                path: image.path.clone(),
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
        self.graphics.backdrop.borrow_mut().take();
    }

    pub fn shared_backdrop_luminance(&self) -> f32 {
        self.graphics
            .backdrop
            .borrow()
            .as_ref()
            .map_or(0.25, |backdrop| backdrop.luminance)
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
        // Overlapping low-opacity rounded silhouettes form a feathered shadow
        // without allocating or evaluating a per-frame effect.
        for step in (1..=6).rev() {
            let spread = step as f32 * 1.25;
            self.round_rect(
                Rect::new(
                    card.left - spread,
                    card.top - spread + 3.0,
                    card.right + spread,
                    card.bottom + spread + 3.0,
                ),
                radius + spread,
                [0.0, 0.0, 0.0, shadow_alpha.clamp(0.0, 1.0) / 12.0],
            );
        }
        self.push_rounded_clip(card, radius);
        self.fill_rect(card, fallback_bg);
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
            (backdrop.bitmap.clone(), destination, backdrop.dim, monitor)
        });
        if let Some((bitmap, destination, dim, monitor)) = sample {
            let global_card = Rect::new(
                card.left + screen_origin_dips.0,
                card.top + screen_origin_dips.1,
                card.right + screen_origin_dips.0,
                card.bottom + screen_origin_dips.1,
            );
            if let Some(crop) = intersect_rect(global_card, destination)
                .and_then(|crop| intersect_rect(crop, monitor))
            {
                let size = unsafe { bitmap.GetSize() };
                let source = Rect::new(
                    (crop.left - destination.left) / destination.width() * size.width,
                    (crop.top - destination.top) / destination.height() * size.height,
                    (crop.right - destination.left) / destination.width() * size.width,
                    (crop.bottom - destination.top) / destination.height() * size.height,
                );
                let local = Rect::new(
                    crop.left - screen_origin_dips.0,
                    crop.top - screen_origin_dips.1,
                    crop.right - screen_origin_dips.0,
                    crop.bottom - screen_origin_dips.1,
                );
                unsafe {
                    self.context.DrawBitmap(
                        &bitmap,
                        Some(&native_rect(local)),
                        1.0,
                        D2D1_INTERPOLATION_MODE_LINEAR,
                        Some(&native_rect(source)),
                        None,
                    );
                }
            }
            self.fill_rect(card, [0.0, 0.0, 0.0, dim]);
        }
        self.fill_rect(card, tint);
        self.pop_rounded_clip();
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
        self.background = Some(bitmap);
        self.background_path = Some(image.path);
        self.background_dimensions = image.original;
        self.background_luminance = image.luminance;
        self.blur = None;
        Ok(())
    }

    pub fn background_luminance(&self) -> f32 {
        self.background_luminance
    }

    pub fn background(&mut self, viewport: Rect, mode: &str, dim: f32, blur: f32) {
        let Some(bitmap) = self.background.as_ref() else {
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
                // Effect bounds depend on the context DPI. Bitmap::GetSize is
                // not the coordinate extent DrawImage will necessarily emit.
                let input = self.context.GetImageLocalBounds(bitmap)?;
                let deviation = (blur * (input.right - input.left).max(1.0)
                    / destination.width().max(1.0))
                .clamp(0.1, 64.0);
                if !self
                    .blur
                    .as_ref()
                    .is_some_and(|(amount, _)| (*amount - deviation).abs() < 0.001)
                {
                    let effect = self.context.CreateEffect(&CLSID_D2D1GaussianBlur)?;
                    effect.SetInput(0, bitmap, true);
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
                        &1u32.to_ne_bytes(),
                    );
                    self.blur = Some((deviation, effect));
                }
                let effect = &self.blur.as_ref().expect("blur effect initialized").1;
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
                    bitmap,
                    Some(&native_rect(destination)),
                    1.0,
                    D2D1_INTERPOLATION_MODE_LINEAR,
                    None,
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
            }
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

fn backdrop_dimensions(width: u32, height: u32) -> (u32, u32) {
    let scale = (MAX_BACKDROP_EDGE as f64 / width.max(height) as f64).min(1.0);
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
