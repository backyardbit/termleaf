use std::fmt::Write;

use super::ImageId;
use crate::layout::{CellSize, Stretched};
use crate::pdf::PixelRegion;
use ratatui::layout::Rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slice {
    id: ImageId,
    area: Rect,
    source: PixelRegion,
}

fn crop(pixels: u32, cell: u32, span: u16, first: u16, count: u16) -> (u32, u32) {
    let padded = u64::from(pixels.div_ceil(cell)) * u64::from(cell);
    let edge = |at: u16| {
        let span = u64::from(span);
        u32::try_from((u64::from(at) * padded + span / 2) / span).unwrap_or(u32::MAX)
    };
    let start = edge(first);
    (start, edge(first + count).saturating_sub(start))
}

impl Slice {
    pub fn new(
        id: ImageId,
        region: PixelRegion,
        cell: CellSize,
        placed: Stretched,
        pane: Rect,
    ) -> Option<Self> {
        let area = Rect {
            x: pane.x.saturating_add(placed.area.x),
            y: pane.y.saturating_add(placed.area.y),
            ..placed.area
        }
        .intersection(pane);
        if area.is_empty() {
            return None;
        }
        let (x, width) = crop(
            region.width,
            cell.width,
            placed.grid.columns,
            placed.first_column,
            area.width,
        );
        let (y, height) = crop(
            region.height,
            cell.height,
            placed.grid.rows,
            placed.first_row,
            area.height,
        );
        Some(Self {
            id,
            area,
            source: PixelRegion {
                x,
                y,
                width,
                height,
            },
        })
    }

    fn place(self, output: &mut String) {
        let source = self.source;
        let area = self.area;
        let _ = write!(
            output,
            "\x1b[{};{}H\x1b_Gq=2,a=p,i={},p=3,C=1,x={},y={},w={},h={},c={},r={}\x1b\\",
            area.y + 1,
            area.x + 1,
            self.id.0,
            source.x,
            source.y,
            source.width,
            source.height,
            area.width,
            area.height
        );
    }
}

#[derive(Default)]
pub struct Surface(Vec<Slice>);

impl Surface {
    pub fn shows(&self, id: ImageId) -> bool {
        self.0.iter().any(|tile| tile.id == id)
    }

    pub fn present(&mut self, next: Vec<Slice>, output: &mut String) {
        if next == self.0 {
            return;
        }
        output.push_str("\x1b[?2026h\x1b7");
        for old in &self.0 {
            if !next.iter().any(|tile| tile.id == old.id) {
                let _ = write!(output, "\x1b_Gq=2,a=d,d=i,i={},p=3\x1b\\", old.id.0);
            }
        }
        for tile in &next {
            if !self.0.contains(tile) {
                tile.place(output);
            }
        }
        output.push_str("\x1b8\x1b[?2026l");
        self.0 = next;
    }
}
