//! Photo textures that stay smooth when shown smaller than their pixels.
//!
//! egui's GPU renderer ignores mipmaps, so a photo drawn at, say, 40% of its
//! size samples only a few of its pixels: thin lines turn jagged or dotted.
//! A `Tex` keeps the photo plus copies halved again and again (each averaged
//! from the one before), and drawing uses the smallest copy that still has at
//! least as many pixels as the screen shows.
use eframe::egui::{self, TextureHandle, TextureId, TextureOptions, Vec2};
use image::{DynamicImage, RgbaImage};

/// Copies stop once their longest side would drop below this.
const MIN_SIDE: u32 = 128;

const OPTIONS: TextureOptions = TextureOptions {
    magnification: egui::TextureFilter::Linear,
    minification: egui::TextureFilter::Linear,
    wrap_mode: egui::TextureWrapMode::ClampToEdge,
    mipmap_mode: None,
};

#[derive(Clone)]
pub struct Tex {
    ctx: egui::Context,
    name: String,
    /// The photo first, then each copy half the size of the one before.
    levels: Vec<TextureHandle>,
}

impl Tex {
    pub fn new(ctx: &egui::Context, name: &str, img: &RgbaImage) -> Self {
        let levels = pyramid(img)
            .iter()
            .map(|l| ctx.load_texture(name, color_image(l), OPTIONS))
            .collect();
        Self {
            ctx: ctx.clone(),
            name: name.to_string(),
            levels,
        }
    }

    /// Show `img` instead (any size).
    pub fn set(&mut self, img: &RgbaImage) {
        let imgs = pyramid(img);
        // Reuse the textures there are; drop or add the rest.
        self.levels.truncate(imgs.len());
        for (i, l) in imgs.iter().enumerate() {
            match self.levels.get_mut(i) {
                Some(t) => t.set(color_image(l), OPTIONS),
                None => {
                    let t = self.ctx.load_texture(&self.name, color_image(l), OPTIONS);
                    self.levels.push(t);
                }
            }
        }
    }

    /// Size of the full photo texture.
    pub fn size_vec2(&self) -> Vec2 {
        self.levels[0].size_vec2()
    }

    /// The texture to draw when one pixel of the full texture covers `scale`
    /// screen pixels (physical pixels, not points).
    pub fn id_for(&self, scale: f32) -> TextureId {
        let w0 = self.levels[0].size()[0] as f32;
        self.levels
            .iter()
            .rev()
            .find(|t| t.size()[0] as f32 >= w0 * scale * 0.999)
            .unwrap_or(&self.levels[0])
            .id()
    }
}

fn color_image(img: &RgbaImage) -> egui::ColorImage {
    egui::ColorImage::from_rgba_unmultiplied(
        [img.width() as usize, img.height() as usize],
        img.as_raw(),
    )
}

/// `img` and its successive halvings, down to `MIN_SIDE`.
fn pyramid(img: &RgbaImage) -> Vec<RgbaImage> {
    let mut out = vec![img.clone()];
    loop {
        let last = out.last().unwrap();
        let side = last.width().max(last.height()) / 2;
        if side < MIN_SIDE {
            return out;
        }
        let half = crate::files::shrink(DynamicImage::ImageRgba8(last.clone()), side).into_rgba8();
        out.push(half);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_down_to_min_side() {
        let p = pyramid(&RgbaImage::new(1000, 600));
        let sizes: Vec<_> = p.iter().map(|i| i.dimensions()).collect();
        assert_eq!(sizes, [(1000, 600), (500, 300), (250, 150)]);
    }

    #[test]
    fn thin_line_survives_halving() {
        // A 1-pixel black line on white must stay visible (grey), not vanish.
        let mut img = RgbaImage::from_pixel(512, 512, image::Rgba([255; 4]));
        for y in 0..512 {
            img.put_pixel(101, y, image::Rgba([0, 0, 0, 255]));
        }
        let p = pyramid(&img);
        let q = &p[2]; // quarter size
        let darkest = (0..q.width()).map(|x| q.get_pixel(x, 50)[0]).min().unwrap();
        assert!(darkest < 230, "line kept as grey, got {darkest}");
    }
}
