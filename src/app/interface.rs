mod paint;
mod theme;
mod typeface;

use super::*;
use crate::kitty::EncodedImage;
use crate::{controls, files};
use image::RgbaImage;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Thumbnail {
    pub top: u16,
    pub height: u32,
    pub bottom: u16,
    pub page: usize,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TabHover {
    Idle,
    Title,
    Close,
}

pub(super) const CLOSE_COLUMNS: u16 = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Body {
    Movie(crate::video::Picture),
    Playback {
        position: Duration,
        duration: Duration,
        paused: bool,
    },
    Toolbar(Vec<controls::Button>),
    Tab(String, bool, TabHover),
    Track(u32, u32),
    Status(String),
    Document {
        file: String,
        zoom: String,
        page: String,
        notice: String,
        unreadable: bool,
    },
    Side(Vec<Thumbnail>),
    Picker(files::Listing),
    Contents(Vec<(usize, String, Option<usize>, bool)>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Panel {
    area: Rect,
    body: Body,
    cell: CellSize,
}

impl Panel {
    pub(super) fn new(area: Rect, body: Body, cell: CellSize) -> Self {
        Self { area, body, cell }
    }
    fn bytes(&self) -> usize {
        if let Body::Movie(picture) = &self.body {
            return picture.0.as_raw().len();
        }
        let pixels = u64::from(self.area.area())
            .saturating_mul(u64::from(self.cell.width))
            .saturating_mul(u64::from(self.cell.height));
        usize::try_from(pixels.saturating_mul(4)).unwrap_or(usize::MAX)
    }
    fn matches(&self, other: &Self) -> bool {
        self.cell == other.cell
            && self.area == other.area
            && std::mem::discriminant(&self.body) == std::mem::discriminant(&other.body)
    }
}

struct Held {
    panel: Panel,
    pieces: Vec<(Rect, ImageId)>,
}
pub(super) struct Painted {
    panel: Panel,
    pieces: Vec<(Rect, EncodedImage)>,
}

fn encode(panel: Panel, image: &RgbaImage, payload: Payload) -> Painted {
    let mut pieces = Vec::new();
    let area = panel.area;
    let px = |col: u16| u32::from(col) * image.width() / u32::from(area.width);
    let py = |row: u16| u32::from(row) * image.height() / u32::from(area.height);
    for top in (0..area.height).step_by(96) {
        for left in (0..area.width).step_by(192) {
            let columns = (area.width - left).min(192);
            let rows = (area.height - top).min(96);
            let grid = CellGrid { columns, rows };
            let part = Rect::new(area.x + left, area.y + top, columns, rows);
            let encoded = if columns == area.width && rows == area.height {
                kitty::encode(image, grid, payload)
            } else {
                let slice = image::imageops::crop_imm(
                    image,
                    px(left),
                    py(top),
                    (px(left + columns) - px(left)).max(1),
                    (py(top + rows) - py(top)).max(1),
                );
                kitty::encode(&slice.to_image(), grid, payload)
            };
            pieces.push((part, encoded));
        }
    }
    Painted { panel, pieces }
}

pub(super) struct Interface {
    theme: theme::Theme,
    pub(super) text: bool,
    jobs: Option<Sender<Vec<Panel>>>,
    painting: bool,
    pub(super) finished: Vec<Painted>,
    held: Vec<Held>,
    retired: String,
}

impl Interface {
    pub(super) fn new(text: bool, colors: graphics::Colors) -> Self {
        Self {
            text,
            theme: theme::Theme::new(colors),
            jobs: None,
            painting: false,
            finished: Vec::new(),
            held: Vec::new(),
            retired: String::new(),
        }
    }
    pub(super) fn bytes(&self) -> usize {
        self.held.iter().map(|h| h.panel.bytes()).sum()
    }
    pub(super) fn busy(&self) -> bool {
        self.painting
    }
    pub(super) fn discard(&mut self, outgoing: &mut String) {
        self.retain(outgoing, |_| false);
    }
    fn retain(&mut self, outgoing: &mut String, keep: impl Fn(&Panel) -> bool) {
        self.held.retain(|item| {
            if keep(&item.panel) {
                return true;
            }
            for (_, id) in &item.pieces {
                outgoing.push_str(&kitty::delete(*id));
            }
            false
        });
    }

    fn replace(&mut self, panel: &Panel, outgoing: &mut String) {
        if matches!(panel.body, Body::Movie(_) | Body::Playback { .. }) {
            let mut retired = std::mem::take(&mut self.retired);
            self.retain(&mut retired, |old| !old.matches(panel));
            self.retired = retired;
        } else {
            self.retain(outgoing, |old| !old.matches(panel));
        }
    }
    pub(super) fn retire(&mut self, outgoing: &mut String) {
        outgoing.push_str(&self.retired);
        self.retired.clear();
    }
    fn submit(&mut self, panels: Vec<Panel>, encoders: &Encoders) {
        if self.painting || panels.is_empty() {
            return;
        }
        let sender = self.jobs.get_or_insert_with(|| {
            let (tx, rx) = mpsc::channel::<Vec<Panel>>();
            let events = encoders.events.clone();
            let payload = encoders.payload;
            let theme = self.theme;
            thread::spawn(move || {
                let mut fonts = typeface::Fonts::new();
                while let Ok(panels) = rx.recv() {
                    let ready = panels
                        .into_iter()
                        .filter_map(|panel| {
                            if let Body::Movie(picture) = &panel.body {
                                let image = picture.0.clone();
                                return Some(encode(panel, &image, Payload::Raw));
                            }
                            let image = paint::render(&panel, &mut fonts, theme)?;
                            Some(encode(panel, &image, payload))
                        })
                        .collect();
                    if events.send(Event::Painted(ready)).is_err() {
                        break;
                    }
                }
            });
            tx
        });
        self.painting = sender.send(panels).is_ok();
    }

    pub(super) fn draw(&self, frame: &mut Frame, overlay: bool) {
        for item in &self.held {
            if matches!(item.panel.body, Body::Picker(_)) != overlay {
                continue;
            }
            for &(area, id) in &item.pieces {
                frame.render_widget(
                    Placeholders {
                        id,
                        placement: Placement::Tile,
                        first_column: 0,
                        first_row: 0,
                    },
                    area.intersection(frame.area()),
                );
            }
        }
    }
}

fn fit_panels(panels: &mut Vec<Panel>) {
    let mut remaining = TILE_BYTE_BUDGET / 4;
    panels.retain_mut(|panel| {
        if panel.area.is_empty() {
            return false;
        }
        let cap = remaining.min(TILE_BYTE_BUDGET / 8);
        if matches!(panel.body, Body::Movie(_)) && panel.bytes() > cap {
            return false;
        }
        while panel.bytes() > cap {
            let cell = &mut panel.cell;
            if cell.width <= 1 && cell.height <= 1 {
                return false;
            }
            cell.width = cell.width.div_ceil(2);
            cell.height = cell.height.div_ceil(2);
            if let Body::Side(slots) = &mut panel.body {
                for slot in slots {
                    slot.height = slot.height.div_ceil(2);
                }
            }
            if let Body::Track(top, len) = &mut panel.body {
                *top /= 2;
                *len = len.div_ceil(2);
            }
        }
        remaining -= panel.bytes();
        true
    });
}

impl App {
    pub(super) fn prepare_ui(&mut self) {
        let mut panels = self.panels();
        fit_panels(&mut panels);
        self.ui.retain(&mut self.outgoing, |old| {
            panels.iter().any(|p| p.matches(old))
        });
        for ready in std::mem::take(&mut self.ui.finished) {
            if !panels.contains(&ready.panel) {
                continue;
            }
            self.ui.replace(&ready.panel, &mut self.outgoing);
            self.evict(ready.panel.bytes());
            let mut pieces = Vec::new();
            for (area, image) in ready.pieces {
                let id = self.next_id;
                self.next_id = id.next();
                kitty::transmit(id, &image, &mut self.outgoing);
                pieces.push((area, id));
            }
            self.ui.held.push(Held {
                panel: ready.panel,
                pieces,
            });
        }
        panels.retain(|p| !self.ui.held.iter().any(|h| h.panel == *p));
        self.ui.submit(panels, &self.encoders);
    }

    pub(super) fn painted(&mut self, ready: Vec<Painted>) {
        self.ui.painting = false;
        self.ui.finished = ready;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_frames_stay_placed_until_the_replacement_has_drawn() {
        let (mut app, _) = super::super::tests::headless_app(Pane {
            columns: 80,
            rows: 24,
        });
        let area = Rect::new(0, 0, 80, 1);
        let cell = app.viewer.view().layout.cell();
        let id = ImageId::first();
        let panel = Panel::new(
            area,
            Body::Playback {
                position: Duration::ZERO,
                duration: Duration::from_secs(2),
                paused: false,
            },
            cell,
        );
        app.ui.held.push(Held {
            panel: panel.clone(),
            pieces: vec![(area, id)],
        });
        app.ui.replace(&panel, &mut app.outgoing);
        assert!(!app.outgoing.contains(&kitty::delete(id)));
        app.retire_replaced_tiles();
        assert!(app.outgoing.ends_with(&kitty::delete(id)));
    }

    #[test]
    fn a_large_outline_stays_visible_within_the_graphics_budget() {
        let area = Rect::new(220, 0, 240, 90);
        let mut panels = vec![Panel::new(
            area,
            Body::Contents(Vec::new()),
            CellSize {
                width: 20,
                height: 40,
            },
        )];
        fit_panels(&mut panels);
        assert_eq!(panels.len(), 1);
        assert_eq!(panels[0].area, area);
        assert!(panels[0].bytes() <= TILE_BYTE_BUDGET / 4);
    }

    #[test]
    fn selected_thumbnail_marks_the_edge_beside_the_page() {
        let cell = CellSize {
            width: 14,
            height: 28,
        };
        let theme = theme::Theme::new(graphics::Colors::default());
        let side = Body::Side(vec![Thumbnail {
            top: 1,
            height: 59,
            bottom: 5,
            page: 2,
            selected: true,
        }]);
        let panel = Panel::new(Rect::new(0, 0, 9, 5), side, cell);
        let image = paint::render(&panel, &mut typeface::Fonts::new(), theme).unwrap();
        assert_eq!(image.get_pixel(1, 50).0[..3], theme.accent);
        assert_eq!(image.get_pixel(1, 110).0[..3], theme.base);
    }

    #[test]
    fn toolbar_hover_changes_the_image_without_moving_the_button() {
        let cell = CellSize {
            width: 12,
            height: 24,
        };
        let mut button = controls::Button {
            label: "Files".to_owned(),
            action: Some(controls::Action::Files),
            start: 0,
            width: 9,
            active: false,
            hot: false,
        };
        let mut fonts = typeface::Fonts::new();
        let mut paint_button = |b| {
            paint::render(
                &Panel::new(Rect::new(0, 0, 9, 2), Body::Toolbar(vec![b]), cell),
                &mut fonts,
                theme::Theme::new(graphics::Colors::default()),
            )
            .unwrap()
        };
        let idle = paint_button(button.clone());
        button.hot = true;
        let hover = paint_button(button);
        assert_eq!(idle.dimensions(), hover.dimensions());
        assert_ne!(idle, hover);
    }
}
