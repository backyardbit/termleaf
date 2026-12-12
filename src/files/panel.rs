use super::*;
use crate::mouse::Wheel;

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct Panel {
    pub rows: Rect,
    pub folder: Rect,
    pub tabs: Rect,
    pub bounds: Rect,
    pub step: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing {
    pub panel: Panel,
    pub browsing: bool,
    pub directory: String,
    pub entries: Vec<Row>,
    pub message: String,
    pub count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    pub directory: bool,
    pub selected: bool,
    pub current: bool,
    pub detail: String,
}

fn clean(path: &Path) -> String {
    path.to_string_lossy().replace(char::is_control, "�")
}

impl Files {
    pub fn listing(&mut self, area: Rect) -> Listing {
        self.receive();
        let width = area.width.saturating_sub(4).clamp(1, 66).min(area.width);
        let entries = self.list().entries.len();
        let step = if area.height >= 16 { 2 } else { 1 };
        let height =
            (u16::try_from(entries).unwrap_or(10).clamp(3, 10) * step + 7).min(area.height);
        let bounds = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        let header = if height >= 8 { 5 } else { 0 };
        let footer = if height >= 8 { 2 } else { 0 };
        let rows = Rect::new(bounds.x, bounds.y + header, width, height - header - footer);
        let folder = Rect::new(bounds.x, bounds.y + 1, width / 2, 2);
        let tabs = Rect::new(folder.right(), folder.y, width - folder.width, 2);
        self.panel = Panel {
            rows,
            folder,
            tabs,
            bounds,
            step,
        };
        let visible = usize::from((rows.height / step).max(1));
        let list = self.list();
        list.top = list
            .top
            .min(list.selected)
            .max((list.selected + 1).saturating_sub(visible))
            .min(entries.saturating_sub(visible));
        let list = if self.browsing {
            &self.folder
        } else {
            &self.tabs
        };
        let entries = list
            .entries
            .iter()
            .enumerate()
            .skip(list.top)
            .take(visible)
            .map(|(index, item)| Row {
                name: clean(Path::new(item.path.file_name().unwrap_or_default())),
                directory: item.directory,
                selected: index == list.selected,
                current: item.path == self.current,
                detail: if self.browsing {
                    item.path
                        .extension()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_uppercase()
                } else {
                    clean(item.path.parent().unwrap_or(Path::new(".")))
                },
            })
            .collect();
        let message = if self.loading() && self.browsing {
            "Reading folder…"
        } else {
            self.error.as_deref().unwrap_or("Empty folder")
        };
        Listing {
            panel: self.panel.clone(),
            browsing: self.browsing,
            entries,
            directory: clean(&self.directory),
            message: message.to_owned(),
            count: self.tabs.entries.len(),
        }
    }
}
impl Files {
    pub fn mouse(&mut self, input: MouseInput) -> Action {
        let at = input.at();
        let point = (at.column, at.row).into();
        let inside = self.panel.bounds.contains(point);
        match input {
            MouseInput::Wheel {
                direction: Wheel::Up,
                ..
            } if inside => return self.key(Key::Up),
            MouseInput::Wheel {
                direction: Wheel::Down,
                ..
            } if inside => return self.key(Key::Down),
            MouseInput::Press(_) => self.pressed = Some(at),
            MouseInput::Drag(_) => self.pressed = None,
            MouseInput::Release(_) if self.pressed.take() == Some(at) => {
                if !inside {
                    return Action::Close;
                }
                if self.panel.rows.contains(point) {
                    let offset = usize::from((at.row - self.panel.rows.y) / self.panel.step);
                    let list = self.list();
                    let index = list.top + offset;
                    if index < list.entries.len() {
                        list.selected = index;
                        return self.open();
                    }
                } else if self.panel.folder.contains(point) {
                    self.browsing = true;
                } else if self.panel.tabs.contains(point) {
                    self.browsing = false;
                } else if self.browsing
                    && at.row >= self.panel.folder.bottom()
                    && at.row < self.panel.rows.y
                {
                    self.parent();
                }
            }
            _ => {}
        }
        Action::Stay
    }
}
