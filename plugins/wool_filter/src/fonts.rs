use ab_glyph::{Font, FontRef, PxScale, ScaleFont};

pub const JOST_LIGHT_TTF: &[u8] = include_bytes!("../assets/fonts/Jost-Light.ttf");
pub const JOST_REGULAR_TTF: &[u8] = include_bytes!("../assets/fonts/Jost-Regular.ttf");
pub const JOST_MEDIUM_TTF: &[u8] = include_bytes!("../assets/fonts/Jost-Medium.ttf");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WoolWeight {
    Light,
    Regular,
    Medium,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

/// Shared TrueType geometric sans-serif family (SIL OFL Jost) for crisp software rasterization
/// in both the Wooly preview generator and the 1080x1920 vertical Reel stinger.
pub struct WoolTypeface {
    light: FontRef<'static>,
    regular: FontRef<'static>,
    medium: FontRef<'static>,
}

impl Default for WoolTypeface {
    fn default() -> Self {
        Self::new()
    }
}

impl WoolTypeface {
    pub fn new() -> Self {
        Self {
            light: FontRef::try_from_slice(JOST_LIGHT_TTF).expect("valid Jost-Light.ttf"),
            regular: FontRef::try_from_slice(JOST_REGULAR_TTF).expect("valid Jost-Regular.ttf"),
            medium: FontRef::try_from_slice(JOST_MEDIUM_TTF).expect("valid Jost-Medium.ttf"),
        }
    }

    fn font(&self, weight: WoolWeight) -> &FontRef<'static> {
        match weight {
            WoolWeight::Light => &self.light,
            WoolWeight::Regular => &self.regular,
            WoolWeight::Medium => &self.medium,
        }
    }

    /// Measure total horizontal advance of `text` at `px_size` with extra `tracking_px` between characters.
    pub fn measure_width(
        &self,
        weight: WoolWeight,
        text: &str,
        px_size: f32,
        tracking_px: f32,
    ) -> f32 {
        let font = self.font(weight);
        let scaled = font.as_scaled(PxScale::from(px_size));
        let mut width = 0.0f32;
        let mut prev: Option<ab_glyph::GlyphId> = None;
        for ch in text.chars() {
            let gid = font.glyph_id(ch);
            if let Some(p) = prev {
                width += scaled.kern(p, gid) + tracking_px;
            }
            width += scaled.h_advance(gid);
            prev = Some(gid);
        }
        width
    }

    /// Rasterize antialiased TrueType text centered vertically around `y_center` (cap-height optical center),
    /// invoking `blend(px, py, coverage)` for each covered pixel.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text<F>(
        &self,
        weight: WoolWeight,
        text: &str,
        x: f32,
        y_center: f32,
        px_size: f32,
        tracking_px: f32,
        align: TextAlign,
        mut blend: F,
    ) where
        F: FnMut(i32, i32, f32),
    {
        let font = self.font(weight);
        let scale = PxScale::from(px_size);
        let scaled = font.as_scaled(scale);

        let total_w = self.measure_width(weight, text, px_size, tracking_px);
        let mut pen_x = match align {
            TextAlign::Left => x,
            TextAlign::Center => x - total_w * 0.5,
            TextAlign::Right => x - total_w,
        };

        // Optically center uppercase/digit cap height around y_center (~0.70 * ascent above baseline)
        let cap_h = scaled.ascent() * 0.70;
        let baseline_y = y_center + cap_h * 0.5;

        let mut prev: Option<ab_glyph::GlyphId> = None;
        for ch in text.chars() {
            let gid = font.glyph_id(ch);
            if let Some(p) = prev {
                pen_x += scaled.kern(p, gid) + tracking_px;
            }
            let glyph = gid.with_scale_and_position(scale, ab_glyph::point(pen_x, baseline_y));
            if let Some(outlined) = font.outline_glyph(glyph) {
                let bounds = outlined.px_bounds();
                let ox = bounds.min.x as i32;
                let oy = bounds.min.y as i32;
                outlined.draw(|gx, gy, cov| {
                    if cov > 0.004 {
                        blend(ox + gx as i32, oy + gy as i32, cov.clamp(0.0, 1.0));
                    }
                });
            }
            pen_x += scaled.h_advance(gid);
            prev = Some(gid);
        }
    }
}
