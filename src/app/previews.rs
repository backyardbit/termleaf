use super::*;
use crate::layout::{Layout, fit_page};
use crate::pdf::PixelRegion;

pub(super) struct Preview {
    pub(super) key: RenderKey,
    pub(super) area: Rect,
    pub(super) slot: Rect,
}

impl App {
    pub(super) fn previews(&self) -> Vec<Preview> {
        let pages = self.workspace.pages();
        if pages.x <= 1 {
            return Vec::new();
        }
        let layout = &self.viewer.view().layout;
        let cell = layout.cell();
        let size = layout.size(0);
        let scale = fit_page(
            &[size],
            cell,
            Pane {
                columns: u32::from(pages.x - 2),
                rows: 6,
            },
        );
        let height = Layout::new(vec![size], scale, cell).page_cells(0).1;
        let rows = pages
            .height
            .min(u16::try_from(height).unwrap_or(6).clamp(2, 6) + 2);
        let slots = pages.height / rows;
        let count = self.viewer.page_count();
        let first = self
            .workspace
            .first
            .unwrap_or_else(|| self.viewer.page().saturating_sub(usize::from(slots / 2)))
            .min(count.saturating_sub(usize::from(slots)));
        (0..slots)
            .zip(first..count)
            .map(|(i, page)| {
                let slot = Rect::new(0, pages.y + rows * i, pages.x, rows);
                let pane = Pane {
                    columns: u32::from(slot.width - 2),
                    rows: u32::from(rows - 2),
                };
                let size = layout.size(page);
                let scale = fit_page(&[size], cell, pane);
                let mini = Layout::new(vec![size], scale, cell);
                let pixels = mini.page_pixels(0);
                let width = pixels.width.min(pane.columns * cell.width);
                let height = pixels.height.min(pane.rows * cell.height);
                let key = RenderKey {
                    generation: self.generation,
                    page,
                    scale,
                    region: PixelRegion {
                        x: 0,
                        y: 0,
                        width,
                        height,
                    },
                    density: Density::Full,
                };
                let w = u16::try_from(width.div_ceil(cell.width)).unwrap_or(1);
                let h = u16::try_from(height.div_ceil(cell.height)).unwrap_or(1);
                let area = Rect::new(
                    (slot.width - w) / 2,
                    slot.y + (rows - 1 - h).div_ceil(2),
                    w,
                    h,
                );
                Preview { key, area, slot }
            })
            .collect()
    }

    pub(super) fn draw_previews(&self, frame: &mut Frame) {
        for preview in self.previews() {
            if let Some(id) = self.cached(preview.key) {
                frame.render_widget(
                    Placeholders {
                        id,
                        placement: Placement::Tile,
                        first_column: 0,
                        first_row: 0,
                    },
                    preview.area,
                );
            }
        }
    }

    pub(super) fn preview_input(&mut self, input: MouseInput) {
        let previews = self.previews();
        let Some(first) = previews.first() else {
            return;
        };
        match input {
            MouseInput::Wheel { direction, .. } => {
                self.workspace.first = Some(match direction {
                    Wheel::Up | Wheel::Left => first.key.page.saturating_sub(1),
                    Wheel::Down | Wheel::Right => (first.key.page + 1)
                        .min(self.viewer.page_count().saturating_sub(previews.len())),
                });
            }
            MouseInput::Press(at) => {
                if let Some(preview) = previews
                    .iter()
                    .find(|p| (p.slot.y..p.slot.bottom()).contains(&at.row))
                {
                    self.apply(Command::GoTo(preview.key.page + 1));
                    self.workspace.first = Some(first.key.page);
                }
            }
            _ => {}
        }
    }
}
