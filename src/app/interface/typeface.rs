use crate::pdf::nearest_whole;
use font_kit::{
    canvas::{Canvas, Format, RasterizationOptions},
    family_name::FamilyName,
    font::Font,
    hinting::HintingOptions,
    properties::{Properties, Weight},
    source::SystemSource,
};
use pathfinder_geometry::transform2d::Transform2F;
use std::collections::HashMap;
use tiny_skia::Pixmap;

struct Glyph {
    advance: f32,
    left: i32,
    top: i32,
    mask: Canvas,
}

fn raster(font: &Font, ch: char, size: f32) -> Option<Glyph> {
    let id = font.glyph_for_char(ch)?;
    let hint = HintingOptions::None;
    let aa = RasterizationOptions::GrayscaleAa;
    let bounds = font
        .raster_bounds(id, size, Transform2F::default(), hint, aa)
        .ok()?;
    let mut mask = Canvas::new(bounds.size(), Format::A8);
    if bounds.width() > 0 && bounds.height() > 0 {
        let transform = Transform2F::from_translation(-bounds.origin().to_f32());
        font.rasterize_glyph(&mut mask, id, size, transform, hint, aa)
            .ok()?;
    }
    let advance = font.advance(id).ok()?.x() * size
        / f32::from(u16::try_from(font.metrics().units_per_em).ok()?.max(1));
    Some(Glyph {
        advance,
        left: bounds.origin_x(),
        top: bounds.origin_y(),
        mask,
    })
}

impl Glyph {
    fn draw(&self, image: &mut Pixmap, x: i32, y: i32, color: [u8; 3]) {
        let stride = usize::try_from(image.width()).unwrap_or_default() * 4;
        let left = x + self.left;
        let top = y + self.top;
        for (row, mask) in self.mask.pixels.chunks(self.mask.stride.max(1)).enumerate() {
            let Ok(y) = usize::try_from(top + i32::try_from(row).unwrap_or_default()) else {
                continue;
            };
            let Some(line) = image.data_mut().get_mut(y * stride..(y + 1) * stride) else {
                continue;
            };
            for (i, &a) in mask.iter().enumerate() {
                if a == 0 {
                    continue;
                }
                let Ok(x) = usize::try_from(left + i32::try_from(i).unwrap_or_default()) else {
                    continue;
                };
                if let Some(pixel) = line.get_mut(x * 4..x * 4 + 4) {
                    let a = u16::from(a);
                    for (channel, ink) in pixel.iter_mut().zip(color) {
                        let blended =
                            (u16::from(ink) * a + u16::from(*channel) * (255 - a) + 127) / 255;
                        *channel = u8::try_from(blended).unwrap_or(255);
                    }
                }
            }
        }
    }
}

pub(super) struct Fonts {
    faces: Vec<Font>,
    glyphs: HashMap<(char, u16, bool), Glyph>,
}

impl Fonts {
    pub(super) fn new() -> Self {
        let source = SystemSource::new();
        let families = [
            FamilyName::Title("Helvetica Neue".into()),
            FamilyName::Title("DejaVu Sans".into()),
            FamilyName::SansSerif,
        ];
        let mut faces = Vec::new();
        for weight in [Weight::NORMAL, Weight::SEMIBOLD] {
            if let Ok(handle) =
                source.select_best_match(&families, Properties::new().weight(weight))
                && let Ok(font) = handle.load()
            {
                faces.push(font);
            }
        }
        for name in [
            "PingFang SC",
            "Noto Sans CJK SC",
            "Apple Symbols",
            "Noto Sans Symbols 2",
        ] {
            if let Ok(handle) =
                source.select_best_match(&[FamilyName::Title(name.into())], &Properties::new())
                && let Ok(font) = handle.load()
            {
                faces.push(font);
            }
        }
        Self {
            faces,
            glyphs: HashMap::new(),
        }
    }
    fn glyph(&mut self, ch: char, size: u16, bold: bool) -> Option<&Glyph> {
        let key = (ch, size, bold);
        if self.glyphs.len() >= 4096 {
            self.glyphs.clear();
        }
        if let std::collections::hash_map::Entry::Vacant(slot) = self.glyphs.entry(key) {
            let px = f32::from(size);
            let font = self
                .faces
                .get(usize::from(bold))
                .or_else(|| self.faces.first())?;
            let glyph = raster(font, ch, px)
                .or_else(|| self.faces.iter().skip(2).find_map(|f| raster(f, ch, px)))
                .or_else(|| raster(font, '?', px))?;
            slot.insert(glyph);
        }
        self.glyphs.get(&key)
    }
    pub(super) fn text(
        &mut self,
        image: &mut Pixmap,
        text: &str,
        rect: [f32; 3],
        size: f32,
        style: ([u8; 3], bool, bool),
    ) {
        let [left, y, width] = rect;
        let (color, bold, center) = style;
        if width <= 0. {
            return;
        }
        let size = u16::try_from(nearest_whole(f64::from(size)))
            .unwrap_or(16)
            .clamp(5, 144);
        let mut line = Vec::new();
        let mut length = 0.;
        for c in text.chars().take(2048) {
            let Some(glyph) = self.glyph(c, size, bold) else {
                continue;
            };
            if length + glyph.advance > width {
                if let Some(dots) = self.glyph('…', size, bold) {
                    while length + dots.advance > width {
                        let Some((_, advance)) = line.pop() else {
                            return;
                        };
                        length -= advance;
                    }
                    line.push(('…', dots.advance));
                    length += dots.advance;
                }
                break;
            }
            line.push((c, glyph.advance));
            length += glyph.advance;
        }
        let mut x = left + if center { (width - length) * 0.5 } else { 0. };
        let pixel = |v: f32| i32::try_from(nearest_whole(f64::from(v))).unwrap_or_default();
        let baseline = pixel(y + f32::from(size) * 0.35);
        for (c, advance) in line {
            if let Some(glyph) = self.glyph(c, size, bold) {
                glyph.draw(image, pixel(x), baseline, color);
            }
            x += advance;
        }
    }
}
