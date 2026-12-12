use image::RgbImage;

pub const DARK_BACKGROUND: u8 = 24;
pub const DARK_FOREGROUND: u8 = 232;

const SCAN_GRID: u32 = 16;
const BRIGHT_PAPER_MIN: u8 = 180;
const NEUTRAL_CHROMA_MAX: u8 = 30;
const COLORFUL_CHROMA_MIN: u8 = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleFormat {
    Gray { stride: usize, components: u8 },
    Rgb { stride: usize, components: u8 },
    Cmyk { stride: usize, components: u8 },
}

pub fn invert_pixel([r, g, b]: [u8; 3]) -> [u8; 3] {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let lift = 255 - max;
    [
        remap(lift + (r - min)),
        remap(lift + (g - min)),
        remap(lift + (b - min)),
    ]
}

fn remap(channel: u8) -> u8 {
    let span = u16::from(DARK_FOREGROUND - DARK_BACKGROUND);
    let scaled = (u16::from(channel) * span + 127) / 255;
    DARK_BACKGROUND + u8::try_from(scaled).unwrap_or(0)
}

fn blend(inverted: [u8; 3], original: [u8; 3], keep: u8) -> [u8; 3] {
    match keep {
        0 => inverted,
        255 => original,
        keep => {
            let keep = u16::from(keep);
            let inv = 255 - keep;
            let mix = |a, b| {
                u8::try_from((u16::from(a) * inv + u16::from(b) * keep + 127) / 255).unwrap_or(b)
            };
            [
                mix(inverted[0], original[0]),
                mix(inverted[1], original[1]),
                mix(inverted[2], original[2]),
            ]
        }
    }
}

pub fn invert(image: &mut RgbImage, keep_mask: Option<&[u8]>) {
    match keep_mask {
        None => {
            for pixel in image.pixels_mut() {
                pixel.0 = invert_pixel(pixel.0);
            }
        }
        Some(mask) => {
            for (pixel, &keep) in image.pixels_mut().zip(mask.iter()) {
                if keep < 255 {
                    pixel.0 = blend(invert_pixel(pixel.0), pixel.0, keep);
                }
            }
        }
    }
}

fn sample_rgb(samples: &[u8], x: u32, y: u32, format: SampleFormat) -> Option<[u8; 3]> {
    let (stride, components) = match format {
        SampleFormat::Gray { stride, components }
        | SampleFormat::Rgb { stride, components }
        | SampleFormat::Cmyk { stride, components } => (stride, usize::from(components)),
    };
    let row = usize::try_from(y).ok()?.checked_mul(stride)?;
    let offset = row.checked_add(usize::try_from(x).ok()?.checked_mul(components)?)?;
    match format {
        SampleFormat::Gray { .. } => {
            let gray = *samples.get(offset)?;
            Some([gray, gray, gray])
        }
        SampleFormat::Rgb { .. } => {
            let slice = samples.get(offset..offset + 3)?;
            Some([slice[0], slice[1], slice[2]])
        }
        SampleFormat::Cmyk { .. } => {
            let slice = samples.get(offset..offset + 4)?;
            let black = 255 - u16::from(slice[3]);
            let channel =
                |ink| u8::try_from(((255 - u16::from(ink)) * black + 127) / 255).unwrap_or(0);
            Some([channel(slice[0]), channel(slice[1]), channel(slice[2])])
        }
    }
}

pub fn is_scanned_page(samples: &[u8], width: u32, height: u32, format: SampleFormat) -> bool {
    if width == 0 || height == 0 {
        return false;
    }
    let columns = width.min(SCAN_GRID);
    let rows = height.min(SCAN_GRID);
    let mut total = 0usize;
    let mut bright_neutral = 0usize;
    let mut colorful = 0usize;
    for row in 0..rows {
        let y = u32::try_from((u64::from(row) * 2 + 1) * u64::from(height) / (u64::from(rows) * 2))
            .unwrap_or(0)
            .min(height - 1);
        for column in 0..columns {
            let x = u32::try_from(
                (u64::from(column) * 2 + 1) * u64::from(width) / (u64::from(columns) * 2),
            )
            .unwrap_or(0)
            .min(width - 1);
            let Some([r, g, b]) = sample_rgb(samples, x, y, format) else {
                continue;
            };
            total += 1;
            let max = r.max(g).max(b);
            let min = r.min(g).min(b);
            let chroma = max - min;
            if min >= BRIGHT_PAPER_MIN && chroma <= NEUTRAL_CHROMA_MAX {
                bright_neutral += 1;
            }
            if chroma > COLORFUL_CHROMA_MIN {
                colorful += 1;
            }
        }
    }
    total > 0 && bright_neutral * 10 >= total * 6 && colorful * 10 < total
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    #[test]
    fn paper_becomes_dark_and_ink_becomes_light() {
        assert_eq!(invert_pixel([255, 255, 255]), [DARK_BACKGROUND; 3]);
        assert_eq!(invert_pixel([0, 0, 0]), [DARK_FOREGROUND; 3]);
    }

    #[test]
    fn colored_ink_flips_lightness_while_keeping_its_hue() {
        let link = invert_pixel([0, 0, 153]);
        assert!(link[2] > link[0] && link[2] > link[1], "{link:?}");
        assert_eq!(link[0], link[1]);
        assert!(link[2] >= 220, "{link:?}");

        let warning = invert_pixel([153, 0, 0]);
        assert!(
            warning[0] > warning[1] && warning[0] > warning[2],
            "{warning:?}"
        );
        assert_eq!(warning[1], warning[2]);
        assert!(warning[0] >= 220, "{warning:?}");

        let citation = invert_pixel([0, 128, 0]);
        assert!(
            citation[1] > citation[0] && citation[1] > citation[2],
            "{citation:?}"
        );
        assert_eq!(citation[0], citation[2]);
        assert!(citation[1] >= 220, "{citation:?}");
    }

    #[test]
    fn gray_ramp_inverts_monotonically_without_inversions() {
        let mut previous = u8::MAX;
        for level in 0..=255u8 {
            let [r, g, b] = invert_pixel([level, level, level]);
            assert_eq!((r, g, b), (r, r, r));
            assert!(r <= previous, "level {level}: {r} > {previous}");
            previous = r;
        }
    }

    #[test]
    fn keep_mask_preserves_image_pixels_inverts_page_and_blends_edges() {
        let mut image = RgbImage::from_fn(3, 1, |x, _| match x {
            0 => Rgb([255, 255, 255]),
            1 => Rgb([255, 255, 255]),
            _ => Rgb([40, 200, 60]),
        });
        let mask = [0, 128, 255];
        invert(&mut image, Some(&mask));
        assert_eq!(image.get_pixel(0, 0).0, [DARK_BACKGROUND; 3]);
        assert_eq!(image.get_pixel(2, 0).0, [40, 200, 60]);
        let edge = image.get_pixel(1, 0).0[0];
        assert!(edge > DARK_BACKGROUND + 80 && edge < 200, "{edge}");
    }

    #[test]
    fn white_paper_scans_are_recognized_while_photos_are_kept() {
        let white_paper = vec![245u8; 32 * 32];
        assert!(is_scanned_page(
            &white_paper,
            32,
            32,
            SampleFormat::Gray {
                stride: 32,
                components: 1,
            }
        ));

        let mut aged_scan = Vec::with_capacity(32 * 32 * 3);
        for index in 0..(32 * 32) {
            if index % 7 == 0 {
                aged_scan.extend_from_slice(&[20, 20, 20]);
            } else {
                aged_scan.extend_from_slice(&[240, 236, 226]);
            }
        }
        assert!(is_scanned_page(
            &aged_scan,
            32,
            32,
            SampleFormat::Rgb {
                stride: 32 * 3,
                components: 3,
            }
        ));

        let mut photo = Vec::with_capacity(32 * 32 * 3);
        for index in 0..(32 * 32) {
            if index % 2 == 0 {
                photo.extend_from_slice(&[30, 140, 220]);
            } else {
                photo.extend_from_slice(&[210, 130, 40]);
            }
        }
        assert!(!is_scanned_page(
            &photo,
            32,
            32,
            SampleFormat::Rgb {
                stride: 32 * 3,
                components: 3,
            }
        ));

        let dark_grayscale_photo = vec![80u8; 32 * 32];
        assert!(!is_scanned_page(
            &dark_grayscale_photo,
            32,
            32,
            SampleFormat::Gray {
                stride: 32,
                components: 1,
            }
        ));

        let white_cmyk_scan = vec![0u8; 32 * 32 * 4];
        assert!(is_scanned_page(
            &white_cmyk_scan,
            32,
            32,
            SampleFormat::Cmyk {
                stride: 32 * 4,
                components: 4,
            }
        ));
    }
}
