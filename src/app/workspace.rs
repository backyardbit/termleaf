use super::interface::{Body, CLOSE_COLUMNS, Panel, TabHover, Thumbnail};
use super::*;
use crate::layout::Position;
use crate::viewer::Zoom;
use crate::{controls, files, video};

#[cfg(test)]
mod tests;

fn tab_hover(rect: Rect, at: Option<ScreenCell>) -> TabHover {
    match at {
        Some(at) if rect.contains((at.column, at.row).into()) => {
            if at.column >= rect.right().saturating_sub(CLOSE_COLUMNS) {
                TabHover::Close
            } else {
                TabHover::Title
            }
        }
        _ => TabHover::Idle,
    }
}

struct Tab {
    path: PathBuf,
    bookmark: Option<(Zoom, Position)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Open,
    Preview,
    Close,
}

struct Pending {
    path: PathBuf,
    generation: Generation,
    renderer: Renderer,
    watcher: Option<notify::RecommendedWatcher>,
    dirty: bool,
    mode: Mode,
}

pub(super) struct Workspace {
    pub(super) player: Option<video::Player>,
    area: Rect,
    tabs: Vec<Tab>,
    active: usize,
    watching: Generation,
    hidden: bool,
    thumbnails: bool,
    pub(super) first: Option<usize>,
    dragging: bool,
    hover: Option<ScreenCell>,
    pub(super) files: Option<files::Files>,
    pending: Option<Pending>,
    back: Option<(PathBuf, Mode)>,
    watcher: Option<notify::RecommendedWatcher>,
    pub(super) notice: Option<String>,
    pub(super) changed: bool,
    pub(super) editor_path: Arc<Mutex<PathBuf>>,
}

impl Workspace {
    pub(super) fn new(path: &Path, watcher: Option<notify::RecommendedWatcher>) -> Self {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
        Self {
            editor_path: Arc::new(Mutex::new(path.clone())),
            player: None,
            tabs: vec![Tab {
                path,
                bookmark: None,
            }],
            active: 0,
            watching: 0,
            area: Rect::default(),
            hidden: false,
            thumbnails: false,
            first: None,
            dragging: false,
            hover: None,
            files: None,
            pending: None,
            back: None,
            watcher,
            notice: None,
            changed: false,
        }
    }

    pub(super) fn active_write(&mut self, id: Generation) -> bool {
        if let Some(pending) = self.pending.as_mut().filter(|p| p.generation == id) {
            pending.dirty = true;
        }
        id == self.watching
    }

    pub(super) fn watching(&mut self, id: Generation, watcher: Result<notify::RecommendedWatcher>) {
        let Some(pending) = self.pending.as_mut().filter(|p| p.generation == id) else {
            return;
        };
        if let Ok(watcher) = watcher {
            pending.watcher = Some(watcher);
            pending.renderer.load(id);
        } else {
            self.notice = Some(format!("Cannot watch {}", display_name(&pending.path)));
            self.pending = None;
        }
    }

    pub(super) fn current(&self) -> &Path {
        &self.tabs[self.active].path
    }
    pub(super) fn resize(&mut self, area: Rect) {
        self.area = area;
    }
    fn visible(&self) -> bool {
        !self.hidden && self.area.height >= 4 && self.area.width >= 3
    }
    fn tab_row(&self) -> u16 {
        u16::from(self.visible() && self.tabs.len() > 1 && self.area.height >= 5)
    }
    pub(super) fn pages(&self) -> Rect {
        let mut area = page_area(self.area);
        if self.visible() {
            let top = if self.area.height >= 28 { 2 } else { 1 } + self.tab_row();
            let left = if self.player.is_none()
                && self.thumbnails
                && area.width >= 25
                && area.height >= top + 3
            {
                (area.width / 5).clamp(9, 16)
            } else {
                1
            };
            area.x += left;
            area.width -= left + 1;
            area.y += top;
            area.height -= top;
        }
        area
    }
    fn tab_cells(&self) -> impl Iterator<Item = (usize, Rect)> {
        let count = self
            .tabs
            .len()
            .min(usize::from((self.area.width / 16).max(1)));
        let first = (self.active.saturating_sub(count / 2)).min(self.tabs.len() - count);
        let width = self.area.width / u16::try_from(count).unwrap_or(1);
        (0..u16::try_from(count).unwrap_or(0)).map(move |i| {
            (
                first + usize::from(i),
                Rect::new(
                    i * width,
                    0,
                    if usize::from(i) + 1 == count {
                        self.area.width - i * width
                    } else {
                        width
                    },
                    self.tab_row(),
                ),
            )
        })
    }
    fn picker(&mut self) {
        let paths = self.tabs.iter().map(|t| t.path.clone()).collect::<Vec<_>>();
        self.files = Some(files::Files::new(self.current(), &paths));
    }
}

impl App {
    fn open(&mut self, path: PathBuf, mode: Mode) {
        self.workspace.files = None;
        self.workspace.notice = None;
        if self.workspace.current() == path {
            self.workspace.pending = None;
            return;
        }
        if self.workspace.pending.is_some() {
            return;
        }
        let generation = self.next_generation();
        let events = self.encoders.events.clone();
        let wanted = self.wanted.clone();
        let renderer = Renderer::spawn(
            path.clone(),
            move |response| {
                let _ = events.send(Event::Renderer(response));
            },
            send_to(Arc::clone(&self.encoders.jobs), wanted.clone()),
            move |key| wanted.contains(key),
        );
        if self.dark {
            renderer.set_dark(generation, generation, true);
        }
        let events = self.encoders.events.clone();
        let target = path.clone();
        thread::spawn(move || {
            let changes = events.clone();
            let watcher = watch(&target, move || {
                let _ = changes.send(Event::FileChanged(generation));
            });
            let _ = events.send(Event::Watching(generation, watcher));
        });
        self.workspace.pending = Some(Pending {
            dirty: false,
            watcher: None,
            path,
            renderer,
            generation,
            mode,
        });
    }

    pub(super) fn opening(&self, response: &Response) -> bool {
        self.workspace.pending.as_ref().is_some_and(|p| matches!(response,
            Response::Loaded{generation,..}|Response::Unreadable{generation} if *generation==p.generation))
    }

    pub(super) fn switch(&mut self, response: Response) {
        let Some(pending) = self.workspace.pending.take() else {
            return;
        };
        let name = display_name(&pending.path);
        let Response::Loaded {
            video,
            generation,
            pages,
            outline,
        } = response
        else {
            self.workspace.notice = Some(if video::recognizes(&pending.path) {
                format!("Cannot open {name}. Check the video and FFmpeg installation.")
            } else {
                format!("Cannot open {name}")
            });
            return;
        };
        let ws = &mut self.workspace;
        ws.watcher = pending.watcher;
        ws.watching = generation;
        ws.back = (pending.mode == Mode::Preview).then(|| {
            let mode = if ws.tabs.iter().any(|tab| tab.path == pending.path) {
                Mode::Open
            } else {
                Mode::Close
            };
            (ws.current().to_owned(), mode)
        });
        if pending.mode == Mode::Close {
            ws.tabs.remove(ws.active);
        } else {
            ws.tabs[ws.active].bookmark = Some(self.viewer.bookmark());
        }
        ws.active = ws
            .tabs
            .iter()
            .position(|t| t.path == pending.path)
            .unwrap_or_else(|| {
                ws.tabs.push(Tab {
                    path: pending.path,
                    bookmark: None,
                });
                ws.tabs.len() - 1
            });
        ws.player = video.map(|clip| video::Player::new(ws.current(), clip));
        self.shelf_waits = false;
        self.landing = false;
        ws.dragging = false;
        ws.changed = true;
        ws.first = None;
        ws.files = None;
        if let Ok(mut path) = ws.editor_path.lock() {
            *path = ws.current().to_owned();
        }
        self.inverse = Inverse::new(ws.current(), Box::new(Jumper::default()));
        self.follow.switched();
        self.file_name = name;
        self.renderer = pending.renderer;
        let view = self.viewer.view();
        self.viewer = Viewer::new(pages, view.layout.cell(), view.pane);
        if let Some(bookmark) = ws.tabs[ws.active].bookmark.take() {
            self.viewer.restore(bookmark);
        }
        self.outline = OutlinePanel::new(outline);
        self.keys = KeyParser::default();
        self.visual = Visual::default();
        self.search = Search::default();
        self.gestures = Gestures::default();
        self.generation = generation;
        self.requested_generation = generation;
        self.document_generation = generation;
        self.renderer
            .set_dark(self.document_generation, self.generation, self.dark);
        self.reload_at = pending.dirty.then(|| Instant::now() + RELOAD_SETTLE);
        self.reload_retries = 0;
        self.zooming_until = None;
        self.requested_view = None;
        self.shown = None;
        self.stretched.clear();
        self.in_flight.clear();
        self.shelf.forget(|_| true);
        self.forget_all_tiles();
    }

    fn close_tab(&mut self, index: usize) {
        let ws = &mut self.workspace;
        if ws.tabs.len() < 2 {
            return;
        }
        ws.notice = None;
        if index == ws.active {
            if ws.pending.is_some() {
                return;
            }
            let previous = (index + ws.tabs.len() - 1) % ws.tabs.len();
            let path = ws
                .back
                .as_ref()
                .map_or_else(|| ws.tabs[previous].path.clone(), |(path, _)| path.clone());
            self.open(path, Mode::Close);
        } else {
            let tab = ws.tabs.remove(index);
            if index < ws.active {
                ws.active -= 1;
            }
            if ws.back.as_ref().is_some_and(|(path, _)| *path == tab.path) {
                ws.back = None;
            }
            if ws.pending.as_ref().is_some_and(|p| p.path == tab.path) {
                ws.pending = None;
            }
        }
    }

    fn picker_action(&mut self, action: files::Action) {
        match action {
            files::Action::Close => self.workspace.files = None,
            files::Action::Open(path) => self.open(path, Mode::Open),
            files::Action::Peek(path) => self.open(path, Mode::Preview),
            files::Action::Stay => {}
        }
    }

    fn toggle_thumbnails(&mut self) {
        let ws = &mut self.workspace;
        ws.thumbnails = ws.hidden || !ws.thumbnails;
        ws.hidden = false;
        ws.first = None;
        if !ws.area.is_empty() {
            self.viewer
                .resized(self.viewer.view().layout.cell(), pane_of(ws.pages()));
        }
    }

    pub(super) fn workspace_key(&mut self, key: Key) -> bool {
        let ws = &mut self.workspace;
        ws.notice = None;
        if key == Key::Interrupt {
            return false;
        }
        if let Some(files) = &mut ws.files {
            let action = files.key(key);
            self.picker_action(action);
            return true;
        }
        if key == Key::Controls {
            ws.hidden = !ws.hidden;
            return true;
        }
        if !self.keys.browsing() {
            return false;
        }
        match key {
            Key::Escape if ws.pending.is_some() => ws.pending = None,
            Key::Char(' ') | Key::Escape if ws.back.is_some() => {
                if let Some((path, mode)) = ws.back.clone() {
                    self.open(path, mode);
                }
            }
            Key::Enter if ws.back.is_some() => ws.back = None,
            Key::Char('o') => ws.picker(),
            Key::Char('b') if ws.player.is_none() => self.toggle_thumbnails(),
            Key::Char('W') if ws.tabs.len() > 1 => {
                let active = ws.active;
                self.close_tab(active);
            }
            Key::Char('[' | ']') if ws.tabs.len() > 1 => {
                let n = ws.tabs.len();
                let step = if key == Key::Char(']') { 1 } else { n - 1 };
                let path = ws.tabs[(ws.active + step) % n].path.clone();
                self.open(path, Mode::Open);
            }
            Key::Char('q') => return false,
            _ if ws.player.is_some() => {
                if let Some(player) = &mut ws.player {
                    match key {
                        Key::Char(' ' | 'k' | 'p') => player.toggle(),
                        Key::Left | Key::Char('h') => {
                            player.seek(player.position.saturating_sub(Duration::from_secs(5)))
                        }
                        Key::Right | Key::Char('l') => {
                            player.seek(player.position + Duration::from_secs(5))
                        }
                        Key::Char('0') => player.seek(Duration::ZERO),
                        _ => {}
                    }
                }
            }
            _ => return false,
        }
        true
    }

    fn button(&mut self, action: controls::Action) {
        match action {
            controls::Action::Apply(command) => {
                self.apply(command);
            }
            controls::Action::Hide => self.workspace.hidden = true,
            controls::Action::Thumbnails => self.toggle_thumbnails(),
            controls::Action::Files => self.workspace.picker(),
            controls::Action::Search if self.keys.browsing() => {
                self.keys.feed(Key::Char('/'));
            }
            controls::Action::Search => {}
        }
    }

    pub(super) fn page_input(&mut self, input: MouseInput) -> Option<MouseInput> {
        let ws = &mut self.workspace;
        if let Some(files) = &mut ws.files {
            let action = files.mouse(input);
            self.picker_action(action);
            return None;
        }
        if ws.area.is_empty() {
            return Some(input);
        }
        let at = input.at();
        ws.hover = Some(at);
        let pages = ws.pages();
        let press = matches!(input, MouseInput::Press(_));
        if ws.player.is_some() && at.row >= ws.tab_row() {
            if press {
                if at.row < pages.y && at.column < 4 {
                    ws.picker();
                } else if at.row < pages.y && at.column >= ws.area.width.saturating_sub(4) {
                    ws.hidden = true;
                } else if let Some(player) = &mut ws.player {
                    if at.row < pages.y
                        && let Some(offset) =
                            video::seek_position(at.column, ws.area.width, player.clip.duration)
                    {
                        player.seek(offset);
                    } else if at.row < pages.bottom() {
                        player.toggle();
                    }
                }
            }
            return None;
        }
        if press {
            ws.dragging = ws.visible()
                && at.column == pages.right()
                && (pages.y..pages.bottom()).contains(&at.row);
        }
        if ws.dragging
            && matches!(
                input,
                MouseInput::Press(_) | MouseInput::Drag(_) | MouseInput::Release(_)
            )
        {
            ws.dragging = !matches!(input, MouseInput::Release(_));
            self.apply(controls::scroll(
                &self.viewer,
                at.row.saturating_sub(pages.y),
            ));
            return None;
        }
        if at.row < pages.y {
            if press && at.row < ws.tab_row() {
                let tab = ws
                    .tab_cells()
                    .find(|(_, r)| r.contains((at.column, at.row).into()));
                if let Some((index, rect)) = tab {
                    if tab_hover(rect, Some(at)) == TabHover::Close {
                        self.close_tab(index);
                    } else {
                        let path = ws.tabs[index].path.clone();
                        self.open(path, Mode::Open);
                    }
                }
            } else if press
                && let Some(action) = controls::toolbar(ws.area.width, at.column, &self.viewer)
            {
                self.button(action);
            }
            return None;
        }
        if at.row >= pages.bottom() || at.column >= pages.right() {
            return None;
        }
        if at.column < pages.x {
            self.preview_input(input);
            return None;
        }
        let at = ScreenCell {
            column: at.column - pages.x,
            row: at.row - pages.y,
        };
        Some(match input {
            MouseInput::Press(_) => MouseInput::Press(at),
            MouseInput::ModifierPress(_) => MouseInput::ModifierPress(at),
            MouseInput::Hover(_) => MouseInput::Hover(at),
            MouseInput::Drag(_) => MouseInput::Drag(at),
            MouseInput::Release(_) => MouseInput::Release(at),
            MouseInput::Wheel {
                direction,
                zoom,
                sideways,
                ..
            } => MouseInput::Wheel {
                direction,
                zoom,
                sideways,
                at,
            },
        })
    }

    fn footer(&self) -> Body {
        if self.opening_notice().is_some()
            || self.outline.shown()
            || self.keys.search_line().is_some()
            || self.keys.command_line().is_some()
        {
            return Body::Status(self.status());
        }
        if let Some(player) = &self.workspace.player {
            let hint = if player.failed {
                "Cannot decode video. Check FFmpeg."
            } else if self.workspace.back.is_some() {
                "Space back · Enter keep · P play/pause"
            } else {
                "Space play/pause · ← → seek · Silent"
            };
            return Body::Status(format!("{}    ·    {hint}", self.file_name));
        }
        Body::Document {
            file: self.file_name.clone(),
            zoom: self.viewer.zoom_label(),
            page: format!("{} / {}", self.viewer.page() + 1, self.viewer.page_count()),
            notice: self.notice(),
            unreadable: self.viewer.failed_reload(),
        }
    }

    pub(super) fn panels(&mut self) -> Vec<Panel> {
        let ws = &self.workspace;
        let cell = self.viewer.view().layout.cell();
        let pages = ws.pages();
        let mut panels = Vec::new();
        let mut add = |rect, body| panels.push(Panel::new(rect, body, cell));
        if !self.ui.text {
            add(
                Rect::new(0, ws.area.height.saturating_sub(1), ws.area.width, 1),
                self.footer(),
            );
        }
        if ws.visible() {
            let offset = ws.tab_row();
            if offset > 0 {
                for (i, rect) in ws.tab_cells() {
                    let hot = tab_hover(rect, ws.hover);
                    add(
                        rect,
                        Body::Tab(display_name(&ws.tabs[i].path), i == ws.active, hot),
                    );
                }
            }
            let toolbar = Rect::new(0, offset, ws.area.width, pages.y - offset);
            if let Some(player) = &ws.player {
                add(
                    toolbar,
                    Body::Playback {
                        position: player.position,
                        duration: player.clip.duration,
                        paused: player.paused || player.failed,
                    },
                );
            } else {
                let hover = ws
                    .hover
                    .filter(|at| toolbar.contains((at.column, at.row).into()))
                    .map(|at| at.column);
                add(
                    toolbar,
                    Body::Toolbar(controls::buttons(
                        ws.area.width,
                        &self.viewer,
                        pages.x > 1,
                        hover,
                    )),
                );
                let (top, length) =
                    controls::thumb(&self.viewer, u32::from(pages.height) * cell.height);
                add(
                    Rect::new(pages.right(), pages.y, 1, pages.height),
                    Body::Track(top, length),
                );
                if pages.x > 1 {
                    let slots = self
                        .previews()
                        .iter()
                        .map(|p| Thumbnail {
                            top: p.area.y - pages.y,
                            height: p.key.region.height,
                            bottom: p.slot.bottom() - pages.y,
                            page: p.key.page + 1,
                            selected: p.key.page == self.viewer.page(),
                        })
                        .collect();
                    add(
                        Rect::new(0, pages.y, pages.x, pages.height),
                        Body::Side(slots),
                    );
                }
            }
        }
        if let Some(player) = &ws.player
            && let Some(picture) = &player.picture
        {
            add(player.clip.fit(pages, cell), Body::Movie(picture.clone()));
        }
        if self.outline.shown() && !self.ui.text {
            add(
                pages,
                Body::Contents(self.outline.visible_headings(usize::from(pages.height))),
            );
        }
        let area = page_area(ws.area);
        if let Some(files) = &mut self.workspace.files {
            let listing = files.listing(area);
            add(listing.panel.bounds, Body::Picker(listing));
        }
        panels
    }

    pub(super) fn preview_notice(&self) -> Option<String> {
        self.workspace
            .back
            .as_ref()
            .map(|_| "Space back · Enter keep".to_owned())
    }

    pub(super) fn opening_notice(&self) -> Option<String> {
        self.workspace
            .pending
            .as_ref()
            .map(|p| format!("Opening {}…", display_name(&p.path)))
            .or_else(|| self.workspace.notice.clone())
    }
}
