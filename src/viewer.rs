use crate::browser::WebAddress;
use crate::keys::{Command, ScreenCell};
use crate::layout::{CellSize, DocumentPoint, Layout, Pane, Position, View, fit_page, fit_width};
use crate::pdf::{Destination, Link, LinkTarget, PageInfo, PageSize, Scale, nearest_whole};

const ZOOM_STEP: f64 = 1.1;
const MIN_PIXELS_PER_POINT: f64 = 0.1;
const MAX_PIXELS_PER_POINT: f64 = 12.0;
const JUMP_HISTORY: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileState {
    Fresh,
    Unreadable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zoom {
    FitWidth,
    FitPage,
    Free(Scale),
}

#[derive(Debug)]
pub struct Viewer {
    pages: Vec<PageInfo>,
    zoom: Zoom,
    view: View,
    origin: DocumentPoint,
    file_state: FileState,
    jumps_back: Vec<Position>,
    jumps_forward: Vec<Position>,
}

impl Viewer {
    pub fn new(pages: Vec<PageInfo>, cell: CellSize, pane: Pane) -> Self {
        let sizes = sizes(&pages);
        let scale = fit_width(&sizes, cell, pane);
        Self {
            view: View {
                layout: Layout::new(sizes, scale, cell).for_pane(pane),
                pane,
                top: 0,
                left: 0,
            },
            pages,
            zoom: Zoom::FitWidth,
            origin: DocumentPoint {
                column: 0.0,
                row: 0.0,
            },
            file_state: FileState::Fresh,
            jumps_back: Vec::new(),
            jumps_forward: Vec::new(),
        }
    }

    pub fn bookmark(&self) -> (Zoom, Position) {
        (self.zoom, self.top_left())
    }
    pub fn restore(&mut self, (zoom, position): (Zoom, Position)) {
        self.fit(zoom, None);
        self.scroll_to(position);
    }
    pub fn zoom(&self) -> Zoom {
        self.zoom
    }

    pub fn view(&self) -> &View {
        &self.view
    }

    pub fn page(&self) -> usize {
        self.view.current_page()
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    pub fn apply(&mut self, command: Command) {
        let last = self.page_count().saturating_sub(1);
        let page = self.page();
        match command {
            Command::Next(count) => self.go_to_page(page.saturating_add(count).min(last)),
            Command::Previous(count) => self.go_to_page(page.saturating_sub(count)),
            Command::First => self.jump(|viewer| viewer.go_to_page(0)),
            Command::Last => self.jump(|viewer| viewer.go_to_page(last)),
            Command::GoTo(number) => {
                self.jump(|viewer| viewer.go_to_page(number.saturating_sub(1).min(last)));
            }
            Command::Scroll { columns, rows } => self.scroll(columns, rows),
            Command::ScrollHalfPanes(halves) => {
                self.scroll(0, self.half_pane_rows().saturating_mul(halves))
            }
            Command::Zoom { steps, anchor } => {
                self.magnify(ZOOM_STEP.powi(steps), anchor);
            }
            Command::Magnify { per_mille, anchor } => {
                self.magnify(f64::from(per_mille) / 1000.0, anchor);
            }
            Command::FitWidth => self.fit(Zoom::FitWidth, None),
            Command::FitPage => self.fit(Zoom::FitPage, None),
            Command::ToggleFit(at) => {
                let zoom = if self.zoom == Zoom::FitWidth {
                    Zoom::FitPage
                } else {
                    Zoom::FitWidth
                };
                self.fit(zoom, Some(at));
            }
            Command::Click(at) => self.jump(|viewer| viewer.follow_link(at)),
            Command::JumpBack(count) => self.walk_history(count, Direction::Back),
            Command::JumpForward(count) => self.walk_history(count, Direction::Forward),
            Command::SearchSubmit
            | Command::Outline(_)
            | Command::SearchDismiss
            | Command::SearchNext(_)
            | Command::SearchPrevious(_)
            | Command::Inverse(_)
            | Command::ToggleFollow
            | Command::SetFollow(_)
            | Command::ToggleDark
            | Command::SetDark(_)
            | Command::Visual(_)
            | Command::Quit => {}
        }
    }

    pub fn resized(&mut self, cell: CellSize, pane: Pane) {
        let page = self.page();
        let scale = self.scale_for(self.zoom, cell, pane);
        self.relayout(sizes(&self.pages), scale, cell, pane, (0.0, 0.0));
        if self.zoom == Zoom::FitPage {
            self.go_to_page(page);
        }
    }

    pub fn reloaded(&mut self, pages: Vec<PageInfo>) {
        let anchor = self.top_left();
        self.pages = pages;
        let cell = self.view.layout.cell();
        let pane = self.view.pane;
        let scale = self.scale_for(self.zoom, cell, pane);
        self.view = View {
            layout: Layout::new(sizes(&self.pages), scale, cell).for_pane(pane),
            ..self.view.clone()
        };
        self.scroll_to(anchor);
        self.file_state = FileState::Fresh;
    }

    pub fn unchanged(&mut self) {
        self.file_state = FileState::Fresh;
    }

    pub fn unreadable(&mut self) {
        self.file_state = FileState::Unreadable;
    }

    pub fn position_under(&self, at: Option<ScreenCell>) -> Option<Position> {
        let at = at.unwrap_or(ScreenCell {
            column: u16::try_from(self.view.pane.columns / 2).unwrap_or(u16::MAX),
            row: u16::try_from(self.view.pane.rows / 2).unwrap_or(u16::MAX),
        });
        self.view.page_under(at.column, at.row)
    }

    pub fn failed_reload(&self) -> bool {
        self.file_state == FileState::Unreadable
    }

    pub fn zoom_label(&self) -> String {
        match self.zoom {
            Zoom::FitWidth => "Fit width".to_owned(),
            Zoom::FitPage => "Fit page".to_owned(),
            Zoom::Free(_) => self.zoom_percent(),
        }
    }

    pub fn zoom_percent(&self) -> String {
        let fit = self.scale_for(Zoom::FitWidth, self.view.layout.cell(), self.view.pane);
        let percent = 100.0 * self.view.layout.scale().pixels_per_point() / fit.pixels_per_point();
        format!("{}%", nearest_whole(percent))
    }

    pub fn status_line(
        &self,
        file_name: &str,
        command_line: Option<&str>,
        notice: Option<&str>,
    ) -> String {
        if let Some(line) = command_line {
            return format!(":{line}");
        }
        let mut parts = vec![format!("page {}/{}", self.page() + 1, self.page_count())];
        match self.zoom {
            Zoom::FitWidth => {}
            Zoom::FitPage => parts.push("fit page".to_owned()),
            Zoom::Free(_) => parts.push(self.zoom_label()),
        }
        parts.push(file_name.to_owned());
        if self.file_state == FileState::Unreadable {
            parts.push("✗ unreadable".to_owned());
        }
        parts.extend(notice.map(str::to_owned));
        parts.join(" · ")
    }

    pub fn follow(&mut self, target: LinkTarget) {
        self.jump(|viewer| viewer.go_to_target(target));
    }

    pub fn jump_to(&mut self, target: Position) {
        self.jump(|viewer| viewer.show(target, true));
    }

    pub fn show(&mut self, target: Position, new_page: bool) {
        if self.zoom == Zoom::FitPage {
            if target.page != self.page() {
                self.go_to_page(target.page);
            }
            return;
        }
        let point = self.view.layout.point_of(target);
        let rows = f64::from(self.view.pane.rows);
        let columns = f64::from(self.view.pane.columns);
        let top = f64::from(self.view.top);
        let left = f64::from(self.view.left);
        let row_seen = (top..top + rows).contains(&point.row);
        let column_seen = (left..left + columns).contains(&point.column);
        if !new_page && row_seen && column_seen {
            return;
        }
        if new_page || !row_seen {
            self.view.top = nearest_whole((point.row - rows / 3.0).floor());
        }
        if !column_seen {
            self.view.left = nearest_whole((point.column - columns / 3.0).floor());
        }
        self.view = self.view.clone().clamped();
        self.origin = self.view.origin();
    }

    fn jump(&mut self, move_view: impl FnOnce(&mut Self)) {
        let from = self.top_left();
        let before = (self.view.top, self.view.left);
        move_view(self);
        if (self.view.top, self.view.left) == before {
            return;
        }
        if self.jumps_back.len() == JUMP_HISTORY {
            self.jumps_back.remove(0);
        }
        self.jumps_back.push(from);
        self.jumps_forward.clear();
    }

    fn walk_history(&mut self, count: usize, direction: Direction) {
        for _ in 0..count {
            let here = self.top_left();
            let (from, to) = match direction {
                Direction::Back => (&mut self.jumps_back, &mut self.jumps_forward),
                Direction::Forward => (&mut self.jumps_forward, &mut self.jumps_back),
            };
            let Some(target) = from.pop() else {
                return;
            };
            to.push(here);
            self.scroll_to(target);
        }
    }

    fn top_left(&self) -> Position {
        self.view.layout.position_at(self.view.point_at(0.0, 0.0))
    }

    fn scroll_to(&mut self, position: Position) {
        let last = self.page_count().saturating_sub(1);
        let position = if position.page > last {
            Position {
                page: last,
                x: position.x,
                y: 0.0,
            }
        } else {
            position
        };
        let point = self.view.layout.point_of(position);
        self.view = self.view.clone().scrolled_to(point, 0.0, 0.0);
        self.origin = self.view.origin();
    }

    fn go_to_page(&mut self, page: usize) {
        self.view.top = self.view.layout.page_top(page);
        self.view = self.view.clone().clamped();
        self.origin = self.view.origin();
    }

    fn half_pane_rows(&self) -> i32 {
        i32::try_from(self.view.pane.rows / 2)
            .unwrap_or(i32::MAX)
            .max(1)
    }

    fn scroll(&mut self, columns: i32, rows: i32) {
        self.view.top = self.view.top.saturating_add_signed(rows);
        self.view.left = self.view.left.saturating_add_signed(columns);
        self.view = self.view.clone().clamped();
        self.origin = self.view.origin();
    }

    fn magnify(&mut self, factor: f64, anchor: Option<ScreenCell>) {
        let current = self.view.layout.scale().pixels_per_point();
        let wanted = (current * factor).clamp(MIN_PIXELS_PER_POINT, MAX_PIXELS_PER_POINT);
        let scale = Scale::from_pixels_per_point(wanted);
        self.zoom = Zoom::Free(scale);
        let at = self.screen_point(anchor);
        self.relayout(
            sizes(&self.pages),
            scale,
            self.view.layout.cell(),
            self.view.pane,
            at,
        );
    }

    fn fit(&mut self, zoom: Zoom, anchor: Option<ScreenCell>) {
        let page = anchor
            .and_then(|at| self.view.page_under(at.column, at.row))
            .map_or_else(|| self.page(), |position| position.page);
        self.zoom = zoom;
        let cell = self.view.layout.cell();
        let pane = self.view.pane;
        let scale = self.scale_for(zoom, cell, pane);
        let at = self.screen_point(anchor);
        self.relayout(sizes(&self.pages), scale, cell, pane, at);
        if zoom == Zoom::FitPage {
            self.go_to_page(page);
        }
    }

    pub fn web_link_under(&self, at: ScreenCell) -> Option<&WebAddress> {
        match &self.link_under(at)?.target {
            Destination::Web(address) => Some(address),
            Destination::Page(_) => None,
        }
    }

    fn link_under(&self, at: ScreenCell) -> Option<&Link> {
        let position = self.view.page_under(at.column, at.row)?;
        self.pages
            .get(position.page)?
            .links
            .iter()
            .find(|link| link.area.contains(narrow(position.x), narrow(position.y)))
    }

    fn follow_link(&mut self, at: ScreenCell) {
        let Some(&Destination::Page(target)) = self.link_under(at).map(|link| &link.target) else {
            return;
        };
        self.go_to_target(target);
    }

    fn go_to_target(&mut self, target: LinkTarget) {
        let target = Position {
            page: target.page.min(self.page_count().saturating_sub(1)),
            x: 0.0,
            y: f64::from(target.top.unwrap_or(0.0)),
        };
        let row = self.view.layout.point_of(target).row;
        self.view.top = nearest_whole(row.floor());
        self.view = self.view.clone().clamped();
        self.origin = self.view.origin();
    }

    fn screen_point(&self, anchor: Option<ScreenCell>) -> (f64, f64) {
        anchor.map_or(
            (
                f64::from(self.view.pane.columns) / 2.0,
                f64::from(self.view.pane.rows) / 2.0,
            ),
            |at| (f64::from(at.column) + 0.5, f64::from(at.row) + 0.5),
        )
    }

    fn scale_for(&self, zoom: Zoom, cell: CellSize, pane: Pane) -> Scale {
        match zoom {
            Zoom::FitWidth => fit_width(&sizes(&self.pages), cell, pane),
            Zoom::FitPage => fit_page(&sizes(&self.pages), cell, pane),
            Zoom::Free(scale) => scale,
        }
    }

    fn relayout(
        &mut self,
        sizes: Vec<PageSize>,
        scale: Scale,
        cell: CellSize,
        pane: Pane,
        (screen_column, screen_row): (f64, f64),
    ) {
        let anchor = self.view.layout.position_at(self.view.point_from(
            self.origin,
            screen_column,
            screen_row,
        ));
        let layout = Layout::new(sizes, scale, cell).for_pane(pane);
        let point = layout.point_of(anchor);
        let view = View {
            layout,
            pane,
            top: 0,
            left: 0,
        };
        self.origin = view.origin_for(point, screen_column, screen_row);
        self.view = view.at_origin(self.origin);
    }
}

#[derive(Debug, Clone, Copy)]
enum Direction {
    Back,
    Forward,
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "page coordinates in points fit comfortably in f32"
)]
fn narrow(value: f64) -> f32 {
    value as f32
}

fn sizes(pages: &[PageInfo]) -> Vec<PageSize> {
    pages.iter().map(|page| page.size).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Tile;
    use crate::pdf::PointRect;

    const CELL: CellSize = CellSize {
        width: 10,
        height: 20,
    };
    const PANE: Pane = Pane {
        columns: 80,
        rows: 24,
    };

    fn letter() -> PageInfo {
        PageInfo {
            size: PageSize {
                width: 612.0,
                height: 792.0,
            },
            links: Vec::new(),
        }
    }

    fn document(pages: usize) -> Vec<PageInfo> {
        vec![letter(); pages]
    }

    fn viewer(pages: usize) -> Viewer {
        Viewer::new(document(pages), CELL, PANE)
    }

    fn cell(column: u16, row: u16) -> ScreenCell {
        ScreenCell { column, row }
    }

    #[test]
    fn tiles_are_half_the_pane_tall_between_8_and_48_rows() {
        let pane = |rows| Pane { columns: 80, rows };
        let first = Tile {
            page: 0,
            column: 0,
            row: 0,
        };
        let tile_rows =
            |viewer: &Viewer| viewer.view().layout.tile_region(first).height / CELL.height;
        let mut viewer = Viewer::new(document(1), CELL, pane(29));
        assert_eq!(tile_rows(&viewer), 15);
        viewer.resized(CELL, pane(10));
        assert_eq!(tile_rows(&viewer), 8);
        viewer.resized(CELL, pane(200));
        assert_eq!(tile_rows(&viewer), 48);
    }

    #[test]
    fn opens_on_the_first_page_filling_the_pane_width() {
        let viewer = viewer(3);
        assert_eq!(viewer.page(), 0);
        assert_eq!(viewer.view().layout.page_cells(0).0, 80);
    }

    #[test]
    fn next_stops_at_the_last_page() {
        let mut viewer = viewer(3);
        viewer.apply(Command::Next(10));
        assert_eq!(viewer.page(), 2);
    }

    #[test]
    fn previous_stops_at_the_first_page() {
        let mut viewer = viewer(3);
        viewer.apply(Command::Next(1));
        viewer.apply(Command::Previous(5));
        assert_eq!(viewer.page(), 0);
    }

    #[test]
    fn going_to_a_page_puts_its_top_at_the_top_of_the_view() {
        let mut viewer = viewer(5);
        viewer.apply(Command::GoTo(3));
        assert_eq!(viewer.page(), 2);
        assert_eq!(viewer.view().top, viewer.view().layout.page_top(2));
    }

    #[test]
    fn go_to_is_one_based_and_clamped() {
        let mut viewer = viewer(5);
        viewer.apply(Command::GoTo(99));
        assert_eq!(viewer.page(), 4);
        viewer.apply(Command::GoTo(0));
        assert_eq!(viewer.page(), 0);
    }

    #[test]
    fn first_and_last_jump_to_the_ends() {
        let mut viewer = viewer(4);
        viewer.apply(Command::Last);
        assert_eq!(viewer.page(), 3);
        viewer.apply(Command::First);
        assert_eq!(viewer.page(), 0);
    }

    #[test]
    fn scrolling_moves_the_view_by_rows_and_stops_at_the_top() {
        let mut viewer = viewer(3);
        viewer.apply(Command::Scroll {
            columns: 0,
            rows: 5,
        });
        assert_eq!(viewer.view().top, 5);
        viewer.apply(Command::Scroll {
            columns: 0,
            rows: -9,
        });
        assert_eq!(viewer.view().top, 0);
    }

    #[test]
    fn half_pane_scrolls_move_by_half_the_pane_height() {
        let mut viewer = viewer(3);
        viewer.apply(Command::ScrollHalfPanes(1));
        assert_eq!(viewer.view().top, 12);
        viewer.apply(Command::ScrollHalfPanes(2));
        assert_eq!(viewer.view().top, 36);
        viewer.apply(Command::ScrollHalfPanes(-1));
        assert_eq!(viewer.view().top, 24);
    }

    #[test]
    fn half_pane_scrolls_move_at_least_one_row_in_a_tiny_pane() {
        let mut viewer = Viewer::new(
            document(3),
            CELL,
            Pane {
                columns: 80,
                rows: 1,
            },
        );
        viewer.apply(Command::ScrollHalfPanes(1));
        assert_eq!(viewer.view().top, 1);
    }

    #[test]
    fn scrolling_flows_from_one_page_into_the_next() {
        let mut viewer = viewer(3);
        let second = viewer.view().layout.page_top(1);
        viewer.apply(Command::Scroll {
            columns: 0,
            rows: i32::try_from(second).unwrap(),
        });
        assert_eq!(viewer.page(), 1);
    }

    #[test]
    fn at_fit_width_there_is_nothing_to_pan_sideways() {
        let mut viewer = viewer(1);
        viewer.apply(Command::Scroll {
            columns: 4,
            rows: 0,
        });
        assert_eq!(viewer.view().left, 0);
    }

    #[test]
    fn zooming_in_makes_the_page_wider_than_the_pane() {
        let mut viewer = viewer(1);
        viewer.apply(Command::Zoom {
            steps: 3,
            anchor: None,
        });
        assert!(viewer.view().layout.page_cells(0).0 > 100);
    }

    #[test]
    fn zooming_keeps_the_point_under_the_pointer_in_place() {
        let mut viewer = viewer(2);
        let at = cell(30, 10);
        let before = viewer.view().page_under(at.column, at.row).unwrap();
        viewer.apply(Command::Zoom {
            steps: 4,
            anchor: Some(at),
        });
        let after = viewer.view().page_under(at.column, at.row).unwrap();
        assert_eq!(after.page, before.page);
        let tolerance = 20.0 / viewer.view().layout.scale().pixels_per_point();
        assert!((after.x - before.x).abs() <= tolerance);
        assert!((after.y - before.y).abs() <= tolerance);
    }

    #[test]
    fn magnify_scales_by_the_given_factor_around_the_pointer() {
        let mut viewer = viewer(2);
        let before = viewer.view().layout.scale().pixels_per_point();
        let at = cell(30, 10);
        let under = viewer.view().page_under(at.column, at.row).unwrap();
        viewer.apply(Command::Magnify {
            per_mille: 1030,
            anchor: Some(at),
        });
        let after = viewer.view().layout.scale().pixels_per_point();
        assert!((after / before - 1.03).abs() < 0.002);
        let still_under = viewer.view().page_under(at.column, at.row).unwrap();
        let tolerance = 20.0 / viewer.view().layout.scale().pixels_per_point();
        assert!((still_under.y - under.y).abs() <= tolerance);
    }

    #[test]
    fn a_long_pinch_keeps_the_page_under_the_pointer() {
        let retina = CellSize {
            width: 20,
            height: 40,
        };
        let mut viewer = Viewer::new(
            document(5),
            retina,
            Pane {
                columns: 84,
                rows: 34,
            },
        );
        viewer.apply(Command::Scroll {
            columns: 0,
            rows: 20,
        });
        let at = cell(40, 25);
        let start = viewer.view().page_under(at.column, at.row).unwrap();
        for _ in 0..30 {
            viewer.apply(Command::Magnify {
                per_mille: 1030,
                anchor: Some(at),
            });
        }
        let end = viewer.view().page_under(at.column, at.row).unwrap();
        let pixels_per_point = viewer.view().layout.scale().pixels_per_point();
        let rows_off = (end.y - start.y) * pixels_per_point / f64::from(retina.height);
        let columns_off = (end.x - start.x) * pixels_per_point / f64::from(retina.width);
        assert!(rows_off.abs() <= 0.6, "drifted {rows_off:+.2} rows");
        assert!(
            columns_off.abs() <= 0.6,
            "drifted {columns_off:+.2} columns"
        );
    }

    #[test]
    fn zoom_has_a_limit() {
        let mut viewer = viewer(1);
        viewer.apply(Command::Zoom {
            steps: 200,
            anchor: None,
        });
        assert!(viewer.view().layout.scale().pixels_per_point() <= MAX_PIXELS_PER_POINT);
    }

    #[test]
    fn fit_page_shows_the_whole_current_page() {
        let mut viewer = viewer(3);
        viewer.apply(Command::GoTo(2));
        viewer.apply(Command::FitPage);
        assert_eq!(viewer.page(), 1);
        assert!(viewer.view().layout.page_cells(1).1 <= PANE.rows);
        assert_eq!(viewer.view().top, viewer.view().layout.page_top(1));
    }

    #[test]
    fn fit_width_returns_from_a_free_zoom() {
        let mut viewer = viewer(1);
        viewer.apply(Command::Zoom {
            steps: 2,
            anchor: None,
        });
        viewer.apply(Command::FitWidth);
        assert_eq!(viewer.zoom, Zoom::FitWidth);
        assert_eq!(viewer.view().layout.page_cells(0).0, 80);
    }

    #[test]
    fn toggling_the_fit_switches_between_width_and_page() {
        let mut viewer = viewer(2);
        viewer.apply(Command::ToggleFit(cell(10, 10)));
        assert_eq!(viewer.zoom, Zoom::FitPage);
        viewer.apply(Command::ToggleFit(cell(10, 10)));
        assert_eq!(viewer.zoom, Zoom::FitWidth);
    }

    #[test]
    fn toggling_the_fit_from_a_free_zoom_returns_to_fit_width() {
        let mut viewer = viewer(2);
        viewer.apply(Command::Zoom {
            steps: 2,
            anchor: None,
        });
        viewer.apply(Command::ToggleFit(cell(10, 10)));
        assert_eq!(viewer.zoom, Zoom::FitWidth);
    }

    fn linked_document() -> Vec<PageInfo> {
        let mut pages = document(3);
        pages[0].links.push(Link {
            area: PointRect {
                x0: 100.0,
                y0: 100.0,
                x1: 200.0,
                y1: 120.0,
            },
            target: Destination::Page(LinkTarget {
                page: 2,
                top: Some(300.0),
            }),
        });
        pages[0].links.push(Link {
            area: PointRect {
                x0: 100.0,
                y0: 200.0,
                x1: 200.0,
                y1: 220.0,
            },
            target: Destination::Web(WebAddress::try_from("https://example.com").unwrap()),
        });
        pages
    }

    fn cell_over(viewer: &Viewer, x: f64, y: f64) -> ScreenCell {
        let layout = &viewer.view().layout;
        let point = layout.point_of(Position { page: 0, x, y });
        ScreenCell {
            column: u16::try_from(nearest_whole(point.column.floor())).unwrap(),
            row: u16::try_from(nearest_whole(point.row.floor())).unwrap(),
        }
    }

    #[test]
    fn clicking_a_link_jumps_to_its_target() {
        let mut viewer = Viewer::new(linked_document(), CELL, PANE);
        let on_link = cell_over(&viewer, 150.0, 110.0);
        viewer.apply(Command::Click(on_link));
        let layout = &viewer.view().layout;
        let expected = layout.point_of(Position {
            page: 2,
            x: 0.0,
            y: 300.0,
        });
        assert_eq!(viewer.view().top, nearest_whole(expected.row.floor()));
    }

    #[test]
    fn clicking_beside_a_link_does_nothing() {
        let mut viewer = Viewer::new(linked_document(), CELL, PANE);
        let off_link = cell_over(&viewer, 400.0, 110.0);
        viewer.apply(Command::Click(off_link));
        assert_eq!(viewer.view().top, 0);
    }

    #[test]
    fn clicking_a_web_link_leaves_the_view_and_jump_history_alone() {
        let mut viewer = Viewer::new(linked_document(), CELL, PANE);
        viewer.apply(Command::Scroll {
            columns: 0,
            rows: 1,
        });
        let top = viewer.view().top;
        let on_web_link = cell_over(&viewer, 150.0, 210.0);
        viewer.apply(Command::Click(on_web_link));
        assert_eq!(viewer.view().top, top);
        viewer.apply(Command::JumpBack(1));
        assert_eq!(viewer.view().top, top);
    }

    #[test]
    fn jumping_back_after_a_link_returns_to_where_the_click_happened() {
        let mut viewer = Viewer::new(linked_document(), CELL, PANE);
        let before = viewer.view().top;
        let on_link = cell_over(&viewer, 150.0, 110.0);
        viewer.apply(Command::Click(on_link));
        let target = viewer.view().top;
        assert_ne!(target, before);
        viewer.apply(Command::JumpBack(1));
        assert_eq!(viewer.view().top, before);
        viewer.apply(Command::JumpForward(1));
        assert_eq!(viewer.view().top, target);
    }

    #[test]
    fn following_a_heading_puts_its_top_at_the_top_and_can_be_undone() {
        let mut viewer = viewer(5);
        viewer.follow(LinkTarget {
            page: 3,
            top: Some(300.0),
        });
        let expected = viewer.view().layout.point_of(Position {
            page: 3,
            x: 0.0,
            y: 300.0,
        });
        assert_eq!(viewer.view().top, nearest_whole(expected.row.floor()));
        viewer.apply(Command::JumpBack(1));
        assert_eq!(viewer.view().top, 0);
    }

    #[test]
    fn first_last_and_go_to_are_jumps_that_can_be_undone_in_order() {
        let mut viewer = viewer(9);
        viewer.apply(Command::GoTo(4));
        viewer.apply(Command::Last);
        viewer.apply(Command::First);
        viewer.apply(Command::JumpBack(1));
        assert_eq!(viewer.page(), 8);
        viewer.apply(Command::JumpBack(2));
        assert_eq!(viewer.page(), 0);
        viewer.apply(Command::JumpForward(1));
        assert_eq!(viewer.page(), 3);
    }

    #[test]
    fn paging_and_scrolling_are_not_jumps() {
        let mut viewer = viewer(5);
        viewer.apply(Command::GoTo(3));
        viewer.apply(Command::Next(1));
        viewer.apply(Command::Scroll {
            columns: 0,
            rows: 5,
        });
        viewer.apply(Command::JumpBack(1));
        assert_eq!(viewer.view().top, 0);
    }

    #[test]
    fn a_jump_that_does_not_move_the_view_is_not_remembered() {
        let mut viewer = viewer(5);
        viewer.apply(Command::GoTo(3));
        viewer.apply(Command::GoTo(3));
        viewer.apply(Command::JumpBack(1));
        assert_eq!(viewer.page(), 0);
    }

    #[test]
    fn a_new_jump_after_going_back_drops_the_forward_history() {
        let mut viewer = viewer(9);
        viewer.apply(Command::GoTo(4));
        viewer.apply(Command::GoTo(7));
        viewer.apply(Command::JumpBack(1));
        viewer.apply(Command::GoTo(2));
        viewer.apply(Command::JumpForward(1));
        assert_eq!(viewer.page(), 1);
        viewer.apply(Command::JumpBack(1));
        assert_eq!(viewer.page(), 3);
    }

    #[test]
    fn jumping_past_either_end_of_the_history_stays_put() {
        let mut viewer = viewer(5);
        viewer.apply(Command::JumpBack(1));
        viewer.apply(Command::JumpForward(1));
        assert_eq!(viewer.page(), 0);
        viewer.apply(Command::GoTo(3));
        viewer.apply(Command::JumpBack(10));
        assert_eq!(viewer.page(), 0);
        viewer.apply(Command::JumpForward(10));
        assert_eq!(viewer.page(), 2);
    }

    #[test]
    fn jump_history_survives_a_reload_that_shortens_the_document() {
        let mut viewer = viewer(9);
        viewer.apply(Command::GoTo(8));
        viewer.apply(Command::GoTo(2));
        viewer.apply(Command::JumpBack(1));
        viewer.apply(Command::JumpBack(1));
        viewer.reloaded(document(4));
        viewer.apply(Command::JumpForward(1));
        assert_eq!(viewer.page(), 3);
    }

    #[test]
    fn reload_keeps_the_page() {
        let mut viewer = viewer(5);
        viewer.apply(Command::GoTo(3));
        viewer.reloaded(document(6));
        assert_eq!(viewer.page(), 2);
        assert_eq!(viewer.view().top, viewer.view().layout.page_top(2));
    }

    #[test]
    fn reload_keeps_the_scroll_position_inside_the_page() {
        let mut viewer = viewer(5);
        viewer.apply(Command::GoTo(2));
        viewer.apply(Command::Scroll {
            columns: 0,
            rows: 7,
        });
        let top = viewer.view().top;
        viewer.reloaded(document(5));
        assert_eq!(viewer.view().top, top);
    }

    #[test]
    fn reload_clamps_when_the_document_shrinks() {
        let mut viewer = viewer(10);
        viewer.apply(Command::GoTo(9));
        viewer.reloaded(document(4));
        assert_eq!(viewer.page(), 3);
    }

    #[test]
    fn a_wider_pane_keeps_fit_width_filling_it_and_keeps_the_page() {
        let mut viewer = viewer(4);
        viewer.apply(Command::GoTo(3));
        viewer.resized(
            CELL,
            Pane {
                columns: 120,
                rows: 30,
            },
        );
        assert_eq!(viewer.view().layout.page_cells(0).0, 120);
        assert_eq!(viewer.page(), 2);
    }

    #[test]
    fn a_good_reload_clears_the_unreadable_marker() {
        let mut viewer = viewer(2);
        viewer.unreadable();
        viewer.reloaded(document(2));
        assert_eq!(viewer.status_line("a.pdf", None, None), "page 1/2 · a.pdf");
    }

    #[test]
    fn a_followed_line_is_shown_a_third_down_unless_it_is_on_screen_already() {
        let mut viewer = viewer(3);
        let target = |page, x, y| Position { page, x, y };
        viewer.show(target(1, 72.0, 400.0), true);
        assert_eq!(viewer.page(), 1);
        let row = viewer.view().layout.point_of(target(1, 72.0, 400.0)).row;
        assert_eq!(viewer.view().top, nearest_whole((row - 8.0).floor()));
        let top = viewer.view().top;
        viewer.show(target(1, 72.0, 420.0), false);
        assert_eq!(viewer.view().top, top);
        viewer.show(target(1, 72.0, 700.0), false);
        assert!(viewer.view().top > top);
        viewer.apply(Command::Zoom {
            steps: 20,
            anchor: None,
        });
        viewer.show(target(2, 580.0, 100.0), false);
        let point = viewer.view().layout.point_of(target(2, 580.0, 100.0));
        assert!(f64::from(viewer.view().left) < point.column);
        assert!(point.column < f64::from(viewer.view().left + PANE.columns));
        viewer.apply(Command::FitPage);
        viewer.show(target(0, 72.0, 700.0), true);
        assert_eq!(viewer.page(), 0);
        viewer.show(target(0, 72.0, 100.0), true);
        assert_eq!(viewer.page(), 0);
    }

    #[test]
    fn status_line_shows_position_and_file() {
        let mut viewer = viewer(12);
        viewer.apply(Command::GoTo(3));
        assert_eq!(
            viewer.status_line("thesis.pdf", None, None),
            "page 3/12 · thesis.pdf"
        );
    }

    #[test]
    fn status_line_marks_an_unreadable_file() {
        let mut viewer = viewer(12);
        viewer.unreadable();
        assert_eq!(
            viewer.status_line("thesis.pdf", None, None),
            "page 1/12 · thesis.pdf · ✗ unreadable"
        );
    }

    #[test]
    fn status_line_shows_the_zoom_relative_to_fit_width() {
        let mut viewer = viewer(12);
        viewer.apply(Command::Zoom {
            steps: 1,
            anchor: None,
        });
        assert_eq!(
            viewer.status_line("thesis.pdf", None, None),
            "page 1/12 · 110% · thesis.pdf"
        );
        viewer.apply(Command::FitPage);
        assert_eq!(
            viewer.status_line("thesis.pdf", None, None),
            "page 1/12 · fit page · thesis.pdf"
        );
    }

    #[test]
    fn status_line_shows_the_command_line_while_typing() {
        let viewer = viewer(12);
        assert_eq!(viewer.status_line("thesis.pdf", Some("4"), None), ":4");
        assert_eq!(
            viewer.status_line("thesis.pdf", Some("4"), Some("intro.tex:7")),
            ":4"
        );
    }
}
