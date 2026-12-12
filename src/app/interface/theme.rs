use crate::graphics::Colors;

pub(super) type Ink = [u8; 3];

#[derive(Clone, Copy)]
pub(super) struct Theme {
    pub base: Ink,
    pub surface: Ink,
    pub ink: Ink,
    pub muted: Ink,
    pub rule: Ink,
    pub hover: Ink,
    pub accent: Ink,
    pub selected: Ink,
    pub warning: Ink,
}

fn blend(base: Ink, ink: Ink, percent: u16) -> Ink {
    std::array::from_fn(|i| {
        u8::try_from(
            (u16::from(base[i]) * (100 - percent) + u16::from(ink[i]) * percent + 50) / 100,
        )
        .unwrap_or(255)
    })
}

fn luminance(ink: Ink) -> f32 {
    let [r, g, b] = ink.map(|byte| {
        let v = f32::from(byte) / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    r * 0.2126 + g * 0.7152 + b * 0.0722
}

pub(super) fn contrast(a: Ink, b: Ink) -> f32 {
    let a = luminance(a) + 0.05;
    let b = luminance(b) + 0.05;
    a.max(b) / a.min(b)
}

impl Theme {
    pub(super) fn new(colors: Colors) -> Self {
        let base = colors.background.unwrap_or([26, 27, 38]);
        let dark = luminance(base) < 0.18;
        let opposite = if dark { [255; 3] } else { [0; 3] };
        let ink = colors
            .foreground
            .filter(|&c| contrast(base, c) >= 4.)
            .unwrap_or_else(|| blend(base, opposite, 94));
        let blue = if dark { [122, 162, 247] } else { [35, 92, 190] };
        let accent = colors
            .accent
            .filter(|&c| contrast(base, c) >= 3.)
            .unwrap_or_else(|| {
                if contrast(base, blue) >= 3. {
                    blue
                } else {
                    ink
                }
            });
        let muted = blend(base, ink, 76);
        Self {
            base,
            ink,
            accent,
            surface: blend(base, ink, 5),
            muted: if contrast(base, muted) >= 3. {
                muted
            } else {
                ink
            },
            rule: blend(base, ink, 19),
            hover: blend(base, ink, 11),
            selected: blend(base, accent, 17),
            warning: if dark { [255, 128, 119] } else { [175, 35, 29] },
        }
    }
}
