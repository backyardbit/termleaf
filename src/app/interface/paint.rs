use super::{Body, CLOSE_COLUMNS, Panel, TabHover, typeface::Fonts};
use crate::controls::{Action, Button};
use crate::keys::Command;
use image::RgbaImage;
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Stroke, Transform,
};

use super::theme::{Ink, Theme};
fn rgb([r, g, b]: Ink) -> Color {
    Color::from_rgba8(r, g, b, 255)
}
fn units(value: u32) -> f32 {
    f32::from(u16::try_from(value).unwrap_or(u16::MAX))
}

pub(super) fn render(panel: &Panel, fonts: &mut Fonts, theme: Theme) -> Option<RgbaImage> {
    let w = u32::from(panel.area.width) * panel.cell.width;
    let h = u32::from(panel.area.height) * panel.cell.height;
    let mut image = Pixmap::new(w, h)?;
    image.fill(rgb(theme.base));
    let mut c = Canvas {
        theme,
        image,
        fonts,
        w: units(w),
        h: units(h),
        cw: units(panel.cell.width),
        ch: units(panel.cell.height),
    };
    match &panel.body {
        Body::Movie(_) => return None,
        Body::Playback {
            position,
            duration,
            paused,
        } => c.playback(*position, *duration, *paused),
        Body::Toolbar(buttons) => c.toolbar(buttons),
        Body::Track(top, len) => {
            c.image.fill(rgb(theme.base));
            let width = (c.w * 0.38).max(2.);
            if *len < h {
                c.round(
                    [(c.w - width) * 0.5, units(*top), width, units(*len)],
                    width * 0.5,
                    theme.rule,
                );
            }
        }
        Body::Status(text) => c.status(text),
        Body::Document {
            file,
            zoom,
            page,
            notice,
            unreadable,
        } => c.footer(file, zoom, page, notice, *unreadable),
        Body::Tab(name, active, hover) => c.tab(name, *active, hover),
        Body::Side(slots) => {
            c.image.fill(rgb(theme.base));
            c.round([c.w - 1., 0., 1., c.h], 0., theme.rule);
            for slot in slots {
                let y = (f32::from(slot.bottom) - 0.49) * c.ch;
                if slot.selected {
                    let top = f32::from(slot.top) * c.ch;
                    let stroke = (c.cw * 0.25).max(2.);
                    c.round(
                        [0., top, stroke, units(slot.height)],
                        stroke * 0.5,
                        theme.accent,
                    );
                    let w = (c.cw * 2.6).min(c.w);
                    c.round(
                        [(c.w - w) * 0.5, y - 0.43 * c.ch, w, 0.86 * c.ch],
                        c.ch * 0.2,
                        theme.selected,
                    );
                }
                c.text(
                    &slot.page.to_string(),
                    [0., y, c.w],
                    0.54,
                    if slot.selected {
                        theme.accent
                    } else {
                        theme.muted
                    },
                    slot.selected,
                    true,
                );
            }
        }
        Body::Contents(entries) => {
            for (i, (depth, title, page, active)) in entries.iter().enumerate() {
                let top = units(u32::try_from(i).ok()?) * c.ch;
                let left = c.cw * (2. + units(u32::try_from(*depth).unwrap_or(0)) * 2.);
                if *active {
                    c.round(
                        [c.cw, top, c.w - 2. * c.cw, c.ch],
                        c.ch * 0.21,
                        theme.selected,
                    );
                }
                let color = if *active { theme.accent } else { theme.ink };
                c.text(
                    title,
                    [left, top + c.ch * 0.5, c.w - left - c.cw * 7.],
                    0.58,
                    color,
                    *depth == 0,
                    false,
                );
                if let Some(n) = page {
                    c.text(
                        &n.to_string(),
                        [c.w - 6. * c.cw, top + c.ch * 0.5, 5. * c.cw],
                        0.53,
                        theme.muted,
                        false,
                        true,
                    );
                }
            }
        }
        Body::Picker(list) => c.picker(list),
    }
    RgbaImage::from_raw(w, h, c.image.take())
}

struct Canvas<'a> {
    theme: Theme,
    image: Pixmap,
    fonts: &'a mut Fonts,
    w: f32,
    h: f32,
    cw: f32,
    ch: f32,
}

impl Canvas<'_> {
    fn text(&mut self, s: &str, rect: [f32; 3], scale: f32, color: Ink, bold: bool, center: bool) {
        let size = (self.ch * scale).min(self.cw * 1.55);
        self.fonts
            .text(&mut self.image, s, rect, size, (color, bold, center));
    }
    fn path(&mut self, path: Option<Path>, ink: Ink, weight: f32) {
        let Some(path) = path else {
            return;
        };
        let mut paint = Paint::default();
        paint.set_color(rgb(ink));
        if weight == 0. {
            self.image.fill_path(
                &path,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        } else {
            let stroke = Stroke {
                width: weight,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            };
            self.image
                .stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
    }
    fn round(&mut self, [x, y, w, h]: [f32; 4], radius: f32, ink: Ink) {
        if w <= 0. || h <= 0. {
            return;
        }
        let r = radius.min(w * 0.5).min(h * 0.5);
        let mut p = PathBuilder::new();
        p.move_to(x + r, y);
        p.line_to(x + w - r, y);
        p.quad_to(x + w, y, x + w, y + r);
        p.line_to(x + w, y + h - r);
        p.quad_to(x + w, y + h, x + w - r, y + h);
        p.line_to(x + r, y + h);
        p.quad_to(x, y + h, x, y + h - r);
        p.line_to(x, y + r);
        p.quad_to(x, y, x + r, y);
        p.close();
        self.path(p.finish(), ink, 0.);
    }
    fn tab(&mut self, name: &str, active: bool, hover: &TabHover) {
        let theme = self.theme;
        let y = self.h * 0.5;
        let cw = self.cw;
        let target = (f32::from(CLOSE_COLUMNS) * cw).min(self.w);
        let x = self.w - target * 0.5;
        let color = if active { theme.ink } else { theme.muted };
        self.image.fill(rgb(if *hover == TabHover::Title {
            theme.hover
        } else if active {
            theme.surface
        } else {
            theme.base
        }));
        self.round([self.w - 1., y * 0.35, 1., y * 1.3], 0., theme.rule);
        if active {
            self.round([0., self.h - 2., self.w, 2.], 0., theme.accent);
        }
        if self.w >= 10. * cw {
            let pdf = name
                .rsplit_once('.')
                .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("pdf"));
            self.icon(
                Action::Apply(Command::FitPage),
                1.5 * cw,
                y,
                self.ch * 0.66,
                if pdf { theme.warning } else { theme.accent },
            );
            self.text(
                name,
                [2.8 * cw, y, self.w - target - 3. * cw],
                0.56,
                color,
                active,
                false,
            );
        } else {
            self.text(
                name,
                [cw * 0.5, y, self.w - target - cw],
                0.54,
                color,
                active,
                false,
            );
        }
        let size = (self.h * 0.8).min(target * 0.9);
        let hot = *hover == TabHover::Close;
        if hot {
            self.round(
                [x - size * 0.5, y - size * 0.5, size, size],
                size * 0.26,
                theme.rule,
            );
        }
        let d = size * 0.22;
        let mut p = PathBuilder::new();
        p.move_to(x - d, y - d);
        p.line_to(x + d, y + d);
        p.move_to(x - d, y + d);
        p.line_to(x + d, y - d);
        self.path(
            p.finish(),
            if hot { theme.ink } else { theme.muted },
            (size * 0.085).max(1.2),
        );
    }

    fn icon(&mut self, action: Action, x: f32, y: f32, size: f32, ink: Ink) {
        let mut p = PathBuilder::new();
        let u = size / 24.;
        let mut line = |pts: &[(i16, i16)]| {
            for (i, &(a, b)) in pts.iter().enumerate() {
                if i == 0 {
                    p.move_to(f32::from(a), f32::from(b));
                } else {
                    p.line_to(f32::from(a), f32::from(b));
                }
            }
        };
        match action {
            Action::Files => {
                p.move_to(2., 9.);
                p.line_to(2., 6.);
                p.quad_to(2., 3.5, 4.5, 3.5);
                p.line_to(8., 3.5);
                p.cubic_to(10., 3.5, 10., 6.5, 12., 6.5);
                p.line_to(19.5, 6.5);
                p.quad_to(22., 6.5, 22., 9.);
                p.line_to(22., 17.5);
                p.quad_to(22., 20.5, 19., 20.5);
                p.line_to(5., 20.5);
                p.quad_to(2., 20.5, 2., 17.5);
                p.close();
                p.move_to(2., 10.);
                p.line_to(22., 10.);
            }
            Action::Thumbnails => {
                line(&[(9, 3), (9, 21)]);
                p.move_to(6., 3.);
                p.line_to(18., 3.);
                p.quad_to(22., 3., 22., 7.);
                p.line_to(22., 17.);
                p.quad_to(22., 21., 18., 21.);
                p.line_to(6., 21.);
                p.quad_to(2., 21., 2., 17.);
                p.line_to(2., 7.);
                p.quad_to(2., 3., 6., 3.);
                p.close();
                self.round([x - 9. * u, y - 8. * u, 5. * u, 16. * u], 2. * u, ink);
            }
            Action::Search => {
                line(&[(16, 16), (21, 21)]);
                p.push_circle(10.5, 10.5, 7.5);
            }
            Action::Hide => {
                for (a, b) in [(-1., -1.), (1., -1.), (-1., 1.), (1., 1.)] {
                    p.move_to(12. + 4. * a, 12. + 9. * b);
                    p.line_to(12. + 6. * a, 12. + 9. * b);
                    p.quad_to(12. + 9. * a, 12. + 9. * b, 12. + 9. * a, 12. + 6. * b);
                    p.line_to(12. + 9. * a, 12. + 4. * b);
                }
            }
            Action::Apply(Command::Next(_)) => line(&[(6, 9), (12, 15), (18, 9)]),
            Action::Apply(Command::Previous(_)) => line(&[(6, 15), (12, 9), (18, 15)]),
            Action::Apply(Command::Zoom { steps, .. }) => {
                line(&[(5, 12), (19, 12)]);
                if steps > 0 {
                    line(&[(12, 5), (12, 19)]);
                }
            }
            Action::Apply(Command::FitWidth) => {
                line(&[(2, 5), (2, 19)]);
                line(&[(22, 5), (22, 19)]);
                line(&[(9, 9), (6, 12), (9, 15)]);
                line(&[(6, 12), (18, 12)]);
                line(&[(15, 9), (18, 12), (15, 15)]);
            }
            Action::Apply(Command::FitPage) => {
                p.move_to(7., 2.);
                p.line_to(13., 2.);
                p.quad_to(14., 2., 15., 3.);
                p.line_to(19., 7.);
                p.quad_to(20., 8., 20., 9.);
                p.line_to(20., 19.);
                p.quad_to(20., 22., 17., 22.);
                p.line_to(7., 22.);
                p.quad_to(4., 22., 4., 19.);
                p.line_to(4., 5.);
                p.quad_to(4., 2., 7., 2.);
                p.close();
                p.move_to(13., 2.);
                p.line_to(13., 6.);
                p.quad_to(13., 9., 16., 9.);
                p.line_to(20., 9.);
            }
            _ => return,
        }
        let transform = Transform::from_row(u, 0., 0., u, x - size * 0.5, y - size * 0.5);
        self.path(
            p.finish().and_then(|path| path.transform(transform)),
            ink,
            (u * 1.85).max(1.2),
        );
    }
    fn playback(
        &mut self,
        position: std::time::Duration,
        duration: std::time::Duration,
        paused: bool,
    ) {
        use crate::video::{EDGE, clock};
        let cw = self.cw;
        let y = self.h * 0.5;
        let ink = self.theme.ink;
        let size = (self.ch * 0.83).min(y * 1.4);
        self.icon(Action::Files, 2. * cw, y, size, ink);
        self.icon(Action::Hide, self.w - 2. * cw, y, size, ink);
        let x = (6. * cw).min(self.w * 0.5);
        let d = size * 0.32;
        if paused {
            let mut p = PathBuilder::new();
            p.move_to(x - d * 0.7, y - d);
            p.line_to(x + d, y);
            p.line_to(x - d * 0.7, y + d);
            p.close();
            self.path(p.finish(), ink, 0.);
        } else {
            for a in [-0.7, 0.28] {
                self.round([x + a * d, y - d, 0.42 * d, 2. * d], 0.15 * d, ink);
            }
        }
        let edge = f32::from(EDGE) * cw;
        let width = self.w - 2. * edge;
        if width > 0. {
            let progress = width * (position.as_secs_f32() / duration.as_secs_f32()).clamp(0., 1.);
            self.round([edge, y - 2., width, 4.], 2., self.theme.rule);
            self.round([edge, y - 2., progress, 4.], 2., self.theme.accent);
            self.path(
                PathBuilder::from_circle(edge + progress, y, size * 0.23),
                self.theme.accent,
                0.,
            );
            self.text(
                &clock(position),
                [7.5 * cw, y, 6. * cw],
                0.54,
                ink,
                false,
                true,
            );
            self.text(
                &clock(duration),
                [self.w - edge + cw, y, 8. * cw],
                0.54,
                ink,
                false,
                true,
            );
        }
        self.round([0., self.h - 1., self.w, 1.], 0., self.theme.rule);
    }

    fn toolbar(&mut self, buttons: &[Button]) {
        let middle = self.h * 0.5;
        let h = (self.h * 0.84).min(self.ch * 1.34);
        let cw = self.cw;
        let theme = self.theme;
        self.round([0., self.h - 1., self.w, 1.], 0., theme.rule);
        let mut end = 0.;
        for item in buttons {
            let x = f32::from(item.start) * cw;
            let width = f32::from(item.width) * cw;
            if x > end
                && matches!(
                    item.action,
                    Some(Action::Apply(
                        Command::Zoom { steps: -1, .. } | Command::FitWidth
                    ))
                )
            {
                self.round(
                    [((x + end) * 0.5).floor(), middle - h * 0.3, 1., h * 0.6],
                    0.,
                    theme.rule,
                );
            }
            end = x + width;
            let Some(action) = item.action else {
                if let Some((page, total)) = item.label.split_once(" / ") {
                    let field = width * 0.5;
                    let fh = h.min(self.ch * 1.06);
                    self.round([x, middle - fh * 0.5, field, fh], fh * 0.16, theme.rule);
                    self.round(
                        [x + 1., middle - fh * 0.5 + 1., field - 2., fh - 2.],
                        fh * 0.14,
                        theme.surface,
                    );
                    self.text(page, [x, middle, field], 0.59, theme.ink, true, true);
                    self.text(
                        &format!("/  {total}"),
                        [x + field, middle, width - field],
                        0.56,
                        theme.muted,
                        false,
                        true,
                    );
                } else {
                    self.text(
                        &item.label,
                        [x, middle, width],
                        0.59,
                        theme.ink,
                        false,
                        true,
                    );
                }
                continue;
            };
            let labeled = item.width >= 6;
            let center = x + width * 0.5;
            if item.active || item.hot {
                let w = if labeled { width } else { width.min(h * 1.17) };
                self.round(
                    [center - w * 0.5, middle - h * 0.5, w, h],
                    h * 0.19,
                    if item.active {
                        theme.selected
                    } else {
                        theme.hover
                    },
                );
            }
            let ink = if item.active { theme.accent } else { theme.ink };
            let size = (self.ch * 0.83).min(h * 0.84).min(width * 0.8);
            self.icon(
                action,
                if labeled { x + cw * 1.48 } else { center },
                middle,
                size,
                ink,
            );
            if labeled {
                self.text(
                    &item.label,
                    [x + cw * 2.8, middle, width - 3. * cw],
                    0.58,
                    ink,
                    false,
                    false,
                );
            }
        }
    }
    fn footer(&mut self, file: &str, zoom: &str, page: &str, notice: &str, unreadable: bool) {
        self.image.fill(rgb(self.theme.base));
        let y = self.h * 0.5;
        let cw = self.cw;
        let expanded = self.w >= 40. * cw;
        let page_width = if self.w >= 24. * cw { 10. * cw } else { 0. };
        let zoom_width = if expanded { 10. * cw } else { 0. };
        let space = self.w - page_width - zoom_width;
        let mark = if unreadable {
            self.theme.warning
        } else {
            self.theme.accent
        };
        self.round([0., 0., self.w, 1.], 0., self.theme.rule);
        let pdf = file
            .rsplit_once('.')
            .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("pdf"));
        if pdf {
            self.round(
                [cw * 0.72, y - self.ch * 0.32, cw * 2.46, self.ch * 0.64],
                self.ch * 0.1,
                [196, 45, 49],
            );
            self.text("PDF", [cw * 0.72, y, cw * 2.46], 0.39, [255; 3], true, true);
        } else {
            self.icon(
                Action::Apply(Command::FitPage),
                1.95 * cw,
                y,
                self.ch * 0.74,
                mark,
            );
        }
        let note = if unreadable { "Unreadable" } else { notice };
        let name_width = if note.is_empty() {
            space - 4. * cw
        } else {
            (space * 0.4).min(28. * cw)
        };
        self.text(
            file,
            [cw * 3.9, y, name_width],
            0.58,
            self.theme.ink,
            true,
            false,
        );
        self.text(
            note,
            [name_width + 5. * cw, y, space - name_width - 5.5 * cw],
            0.53,
            if unreadable { mark } else { self.theme.muted },
            false,
            false,
        );
        self.text(
            zoom,
            [space, y, zoom_width],
            0.54,
            self.theme.muted,
            false,
            true,
        );
        if page_width > 0. {
            self.round(
                [self.w - page_width, self.ch * 0.2, 1., self.ch * 0.6],
                0.,
                self.theme.rule,
            );
            self.text(
                page,
                [self.w - page_width, y, page_width],
                0.55,
                self.theme.ink,
                true,
                true,
            );
        }
    }
    fn status(&mut self, s: &str) {
        self.image.fill(rgb(self.theme.base));
        let y = self.h * 0.5;
        let mark = if s.starts_with("Cannot ") {
            self.theme.warning
        } else {
            self.theme.accent
        };
        self.path(
            PathBuilder::from_circle(self.cw * 1.45, y, self.ch * 0.135),
            mark,
            0.,
        );
        self.text(
            s,
            [self.cw * 2.6, y, self.w - 3.6 * self.cw],
            0.58,
            self.theme.ink,
            false,
            false,
        );
    }
    fn picker(&mut self, list: &crate::files::Listing) {
        let p = &list.panel;
        let cw = self.cw;
        let ch = self.ch;
        let half = self.w * 0.5;
        self.image.fill(rgb(self.theme.base));
        self.round(
            [2., 2., self.w - 4., self.h - 4.],
            ch * 0.7,
            self.theme.rule,
        );
        self.round(
            [3., 3., self.w - 6., self.h - 6.],
            ch * 0.7,
            self.theme.base,
        );
        if p.rows.y > p.bounds.y {
            for (x, active, name) in [
                (0., list.browsing, "Browse files".to_owned()),
                (
                    half,
                    !list.browsing,
                    format!("Open tabs  ·  {}", list.count),
                ),
            ] {
                if active {
                    self.round(
                        [x + cw, 2.55 * ch, half - 2. * cw, 2.],
                        1.,
                        self.theme.accent,
                    );
                }
                self.text(
                    &name,
                    [x + cw, 1.58 * ch, half - 2. * cw],
                    0.65,
                    if active {
                        self.theme.accent
                    } else {
                        self.theme.muted
                    },
                    true,
                    true,
                );
            }
            let path = if list.browsing {
                format!("↑    {}", list.directory)
            } else {
                "Open documents".to_owned()
            };
            self.text(
                &path,
                [2. * cw, 3.66 * ch, self.w - 4. * cw],
                0.55,
                self.theme.muted,
                false,
                false,
            );
            self.round([cw, 4.7 * ch, self.w - 2. * cw, 1.], 0., self.theme.rule);
            self.text(
                "Enter   Open      Space   Preview      Tab   Switch      Esc   Close",
                [cw, self.h - ch, self.w - 2. * cw],
                0.5,
                self.theme.muted,
                false,
                true,
            );
        }
        let y = f32::from(p.rows.y - p.bounds.y) * ch;
        let step = f32::from(p.step) * ch;
        if list.entries.is_empty() {
            self.text(
                &list.message,
                [cw, y + step * 0.5, self.w - 2. * cw],
                0.58,
                self.theme.muted,
                false,
                true,
            );
        }
        for (i, row) in list.entries.iter().enumerate() {
            let mid = y + (units(u32::try_from(i).unwrap_or_default()) + 0.5) * step;
            if row.selected {
                self.round(
                    [cw, mid - step * 0.46, self.w - 2. * cw, step * 0.92],
                    ch * 0.21,
                    self.theme.selected,
                );
            }
            let color = match row.detail.as_str() {
                "PDF" => self.theme.warning,
                _ => self.theme.accent,
            };
            self.icon(
                if row.directory {
                    Action::Files
                } else {
                    Action::Apply(Command::FitPage)
                },
                cw * 2.8,
                mid,
                step.min(ch) * 0.86,
                color,
            );
            let info = if row.current {
                "Current"
            } else if row.directory {
                "Folder"
            } else {
                &row.detail
            };
            let tail = if list.browsing {
                8. * cw
            } else {
                self.w * 0.40
            };
            self.text(
                &row.name,
                [4.6 * cw, mid, self.w - 7. * cw - tail],
                0.64,
                self.theme.ink,
                row.selected,
                false,
            );
            self.text(
                info,
                [self.w - tail - 2. * cw, mid, tail],
                0.5,
                if row.current {
                    self.theme.accent
                } else {
                    self.theme.muted
                },
                true,
                true,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::theme::contrast;
    use super::*;
    use crate::graphics::Colors;

    #[test]
    fn the_terminal_sets_the_toolbar_and_selection_colors_in_both_appearances() {
        for (background, foreground, accent) in [
            ([26, 27, 38], [192, 202, 245], [122, 162, 247]),
            ([225, 226, 231], [55, 96, 191], [46, 89, 179]),
        ] {
            let theme = Theme::new(Colors {
                background: Some(background),
                foreground: Some(foreground),
                accent: Some(accent),
            });
            assert_eq!(theme.base, background);
            assert_eq!(theme.ink, foreground);
            assert_eq!(theme.accent, accent);
        }
    }

    #[test]
    fn unreadable_palette_entries_get_a_contrasting_replacement() {
        let gray = [244, 244, 244];
        let theme = Theme::new(Colors {
            background: Some(gray),
            foreground: Some(gray),
            accent: Some(gray),
        });
        assert!(contrast(theme.base, theme.ink) > 4.5);
        assert!(contrast(theme.base, theme.accent) > 3.);
    }
}
