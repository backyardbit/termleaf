use crate::keys::Command;
use crate::viewer::{Viewer, Zoom};
#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Apply(Command),
    Thumbnails,
    Files,
    Search,
    Hide,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Button {
    pub label: String,
    pub action: Option<Action>,
    pub start: u16,
    pub width: u16,
    pub active: bool,
    pub hot: bool,
}

pub fn buttons(width: u16, viewer: &Viewer, thumbnails: bool, hover: Option<u16>) -> Vec<Button> {
    use Action::{Apply, Files, Hide, Search, Thumbnails};
    let count = viewer.page_count();
    let counter = format!("{} / {count}", viewer.page() + 1);
    let digits = u16::try_from(count.to_string().len()).unwrap_or(1);
    let zoom = |steps| {
        Apply(Command::Zoom {
            steps,
            anchor: None,
        })
    };
    let percent = viewer.zoom_percent();
    let wide = width >= 72;
    let size = match width {
        0..=26 => 1,
        27..=43 => 2,
        44..=59 => 3,
        _ => 4,
    };
    let edge = if wide { 8 } else { size };
    let remaining = width.saturating_sub(8 * size + 2 * edge);
    let count_width = if remaining >= 2 * digits + 4 {
        2 * digits + 4
    } else {
        0
    };
    let zoom_width = if remaining >= count_width + 6 { 6 } else { 0 };
    let specs = [
        (Some(Files), "Files", edge, false),
        (
            Some(Thumbnails),
            if wide { "Thumbnails" } else { "Pages" },
            size,
            thumbnails,
        ),
        (Some(Apply(Command::Previous(1))), "", size, false),
        (None, counter.as_str(), count_width, false),
        (Some(Apply(Command::Next(1))), "", size, false),
        (Some(zoom(-1)), "", size, false),
        (None, percent.as_str(), zoom_width, false),
        (Some(zoom(1)), "", size, false),
        (
            Some(Apply(Command::FitWidth)),
            "Fit width",
            size,
            viewer.zoom() == Zoom::FitWidth,
        ),
        (
            Some(Apply(Command::FitPage)),
            "Fit page",
            size,
            viewer.zoom() == Zoom::FitPage,
        ),
        (Some(Search), "Search", edge, false),
        (Some(Hide), "F2", size, false),
    ];
    let room = remaining - count_width - zoom_width;
    let divider = (room / 4).min(2);
    let margin = ((room - 2 * divider) / 4).min(1);
    let gap = room - 2 * (margin + divider);
    let mut x = margin;
    let mut result = Vec::new();
    for (i, (action, label, w, active)) in specs.into_iter().enumerate() {
        x += match i {
            2 => gap / 2,
            5 | 8 => divider,
            10 => gap - gap / 2,
            _ => 0,
        };
        let end = x.saturating_add(w).min(width);
        if end > x {
            result.push(Button {
                action,
                label: label.to_owned(),
                width: end - x,
                start: x,
                active,
                hot: hover.is_some_and(|column| (x..end).contains(&column)),
            });
        }
        x = end;
    }
    result
}

pub fn toolbar(width: u16, column: u16, viewer: &Viewer) -> Option<Action> {
    buttons(width, viewer, false, None)
        .into_iter()
        .find(|b| (b.start..b.start + b.width).contains(&column))
        .and_then(|b| b.action)
}

pub fn thumb(viewer: &Viewer, pixels: u32) -> (u32, u32) {
    let view = viewer.view();
    let extent = view.layout.height().max(view.pane.rows);
    let length = proportion(view.pane.rows, extent, pixels).clamp(pixels.min(8), pixels);
    let start = proportion(view.top, view.max_top(), pixels - length);
    (start, length)
}
struct Track {
    length: u32,
    travel: u32,
    limit: u32,
}

fn proportion(value: u32, range: u32, extent: u32) -> u32 {
    if range == 0 {
        return 0;
    }
    let product = u64::from(value) * u64::from(extent);
    u32::try_from((product + u64::from(range / 2)) / u64::from(range)).unwrap_or(extent)
}

impl Track {
    fn new(viewer: &Viewer) -> Self {
        let view = viewer.view();
        let rows = view.pane.rows;
        let limit = view.max_top();
        let travel = proportion(limit, view.layout.height(), rows)
            .max(u32::from(limit > 0))
            .min(rows.saturating_sub(1));
        Self {
            length: rows - travel,
            travel,
            limit,
        }
    }
}

pub fn scroll(viewer: &Viewer, row: u16) -> Command {
    let track = Track::new(viewer);
    let position = u32::from(row)
        .saturating_sub(track.length / 2)
        .min(track.travel);
    let target = proportion(position, track.travel, track.limit);
    let delta = i64::from(target) - i64::from(viewer.view().top);
    let rows = if track.travel == 0 {
        0
    } else {
        i32::try_from(delta).unwrap_or(if delta < 0 { i32::MIN } else { i32::MAX })
    };
    Command::Scroll { columns: 0, rows }
}
