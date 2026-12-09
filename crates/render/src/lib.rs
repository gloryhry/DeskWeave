//! Small, event-driven native renderer. All coordinates and font sizes are DIPs.
//!
//! A `Canvas` belongs to the UI thread that created it. COM must already be
//! initialized on that thread (the app's OLE STA satisfies this requirement).
//! Canvases share one graphics device, WIC factory and text-format cache per
//! thread. No render loop or timer is created by this crate.

pub type Color = [f32; 4];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum FontWeight {
    #[default]
    Regular,
    Medium,
    SemiBold,
    Bold,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum VAlign {
    #[default]
    Top,
    Center,
    Bottom,
}

/// Text layout options. Alignment and decoration belong to each layout, so
/// changing them never mutates a format shared with another canvas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextStyle {
    pub size: f32,
    pub weight: FontWeight,
    pub align: TextAlign,
    pub valign: VAlign,
    pub wrap: bool,
    pub strikethrough: bool,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self::new(14.0)
    }
}

impl TextStyle {
    pub const fn new(size: f32) -> Self {
        Self {
            size,
            weight: FontWeight::Regular,
            align: TextAlign::Left,
            valign: VAlign::Top,
            wrap: false,
            strikethrough: false,
        }
    }
}

/// Native vector icons, independent of installed symbol fonts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    Folder,
    Grid4,
    Image,
    ImagePlus,
    Video,
    Play,
    Pause,
    Download,
    Calendar,
    Settings,
    Pencil,
    Trash,
    Pin,
    PinFilled,
    Check,
    ChevronLeft,
    ChevronRight,
    ChevronDown,
    ChevronUp,
    Close,
    MoreDots,
    Plus,
    Lock,
    Unlock,
    Refresh,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Rect {
    pub const fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn width(self) -> f32 {
        (self.right - self.left).max(0.0)
    }
    pub fn height(self) -> f32 {
        (self.bottom - self.top).max(0.0)
    }
    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    pub fn inset(self, amount: f32) -> Self {
        let x = amount.min(self.width() / 2.0);
        let y = amount.min(self.height() / 2.0);
        Self::new(self.left + x, self.top + y, self.right - x, self.bottom - y)
    }
}

/// The centered destination of an image. Fill extends beyond the viewport and
/// is clipped by Canvas; fit letterboxes without changing the aspect ratio.
pub fn image_destination(viewport: Rect, width: f32, height: f32, mode: &str) -> Rect {
    if width <= 0.0 || height <= 0.0 || viewport.width() <= 0.0 || viewport.height() <= 0.0 {
        return Rect::new(viewport.left, viewport.top, viewport.left, viewport.top);
    }
    let scale = if mode.eq_ignore_ascii_case("center") {
        1.0
    } else if mode.eq_ignore_ascii_case("fit") {
        (viewport.width() / width).min(viewport.height() / height)
    } else {
        (viewport.width() / width).max(viewport.height() / height)
    };
    let w = width * scale;
    let h = height * scale;
    let x = viewport.left + (viewport.width() - w) / 2.0;
    let y = viewport.top + (viewport.height() - h) / 2.0;
    Rect::new(x, y, x + w, y + h)
}

#[cfg(windows)]
mod canvas;
#[cfg(windows)]
pub use canvas::{Canvas, measure_text_width, measure_wrapped_text_height};
#[cfg(windows)]
mod prepared;
#[cfg(windows)]
pub use prepared::{PreparedImage, prepare_background};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wallpaper_modes_preserve_aspect_ratio_and_centering() {
        let viewport = Rect::new(20.0, 30.0, 220.0, 130.0);
        assert_eq!(
            image_destination(viewport, 100.0, 100.0, "fill"),
            Rect::new(20.0, -20.0, 220.0, 180.0)
        );
        assert_eq!(
            image_destination(viewport, 100.0, 100.0, "fit"),
            Rect::new(70.0, 30.0, 170.0, 130.0)
        );
        assert_eq!(
            image_destination(viewport, 50.0, 50.0, "center"),
            Rect::new(95.0, 55.0, 145.0, 105.0)
        );
    }

    #[test]
    fn invalid_image_or_empty_viewport_does_not_divide_by_zero() {
        let viewport = Rect::new(10.0, 20.0, 110.0, 120.0);
        assert_eq!(
            image_destination(viewport, 0.0, 10.0, "fill"),
            Rect::new(10.0, 20.0, 10.0, 20.0)
        );
        assert_eq!(
            image_destination(Rect::default(), 10.0, 10.0, "fit"),
            Rect::default()
        );
    }

    #[test]
    fn adjacent_hit_regions_do_not_share_an_edge() {
        let a = Rect::new(0.0, 0.0, 30.0, 30.0);
        let b = Rect::new(30.0, 0.0, 60.0, 30.0);
        assert!(!a.contains(30.0, 15.0));
        assert!(b.contains(30.0, 15.0));
        assert_eq!(a.inset(100.0), Rect::new(15.0, 15.0, 15.0, 15.0));
    }
}

#[cfg(windows)]
pub mod video;
