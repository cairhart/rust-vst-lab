use ab_glyph::{Font, FontRef, PxScale, ScaleFont};

pub const JOST_LIGHT_TTF: &[u8] = include_bytes!("../assets/fonts/Jost-Light.ttf");
pub const JOST_REGULAR_TTF: &[u8] = include_bytes!("../assets/fonts/Jost-Regular.ttf");
pub const JOST_MEDIUM_TTF: &[u8] = include_bytes!("../assets/fonts/Jost-Medium.ttf");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeodeWeight {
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

pub struct GeodeTypeface {
    light: FontRef<'static>,
    regular: FontRef<'static>,
    medium: FontRef<'static>,
}

impl Default for GeodeTypeface {
    fn default() -> Self {
        Self::new()
    }
}

impl GeodeTypeface {
    pub fn new() -> Self {
        Self {
            light: FontRef::try_from_slice(JOST_LIGHT_TTF).expect("valid Jost-Light.ttf"),
            regular: FontRef::try_from_slice(JOST_REGULAR_TTF).expect("valid Jost-Regular.ttf"),
            medium: FontRef::try_from_slice(JOST_MEDIUM_TTF).expect("valid Jost-Medium.ttf"),
        }
    }

    fn font(&self, weight: GeodeWeight) -> &FontRef<'static> {
        match weight {
            GeodeWeight::Light => &self.light,
            GeodeWeight::Regular => &self.regular,
            GeodeWeight::Medium => &self.medium,
        }
    }

    pub fn measure_width(
        &self,
        weight: GeodeWeight,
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

    #[allow(clippy::too_many_arguments)]
    pub fn draw_text<F>(
        &self,
        weight: GeodeWeight,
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
