mod panel;
use crate::keys::Key;
use crate::mouse::MouseInput;
pub use panel::Listing;
use panel::Panel;
use ratatui::layout::Rect;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

#[cfg(test)]
mod tests;

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Stay,
    Close,
    Open(PathBuf),
    Peek(PathBuf),
}

#[derive(Default)]
struct List {
    entries: Vec<Entry>,
    selected: usize,
    top: usize,
}

struct Entry {
    path: PathBuf,
    directory: bool,
}

pub struct Files {
    current: PathBuf,
    directory: PathBuf,
    tabs: List,
    folder: List,
    browsing: bool,
    pending: Option<Receiver<std::io::Result<List>>>,
    error: Option<String>,
    panel: Panel,
    pressed: Option<crate::keys::ScreenCell>,
}

fn scan(directory: &Path, focus: &Path) -> std::io::Result<List> {
    let mut entries = Vec::new();
    for item in std::fs::read_dir(directory)? {
        let item = item?;
        let Ok(kind) = item.file_type() else { continue };
        let path = item.path();
        let path = path.strip_prefix(".").map(Path::to_owned).unwrap_or(path);
        let kind = if kind.is_symlink() {
            let Ok(metadata) = path.metadata() else {
                continue;
            };
            metadata.file_type()
        } else {
            kind
        };
        if kind.is_file() || kind.is_dir() {
            entries.push(Entry {
                path,
                directory: kind.is_dir(),
            });
        }
    }
    entries.sort_by_cached_key(|entry| {
        (
            !entry.directory,
            entry
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase(),
        )
    });
    let selected = entries
        .iter()
        .position(|entry| entry.path.file_name() == focus.file_name())
        .unwrap_or_default();
    Ok(List {
        entries,
        selected,
        top: 0,
    })
}

impl Files {
    pub fn new(current: &Path, tabs: &[PathBuf]) -> Self {
        let directory = current
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut files = Self {
            current: current.to_owned(),
            directory: PathBuf::new(),
            tabs: List {
                entries: tabs
                    .iter()
                    .map(|p| Entry {
                        path: p.clone(),
                        directory: false,
                    })
                    .collect(),
                selected: tabs.iter().position(|p| p == current).unwrap_or_default(),
                top: 0,
            },
            browsing: true,
            pending: None,
            folder: List::default(),
            error: None,
            panel: Panel::default(),
            pressed: None,
        };
        files.visit(directory.to_owned(), current.to_owned());
        files
    }

    fn visit(&mut self, directory: PathBuf, focus: PathBuf) {
        self.directory = directory.clone();
        self.folder = List::default();
        self.error = None;
        self.browsing = true;
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        if let Err(error) = std::thread::Builder::new().spawn(move || {
            let _ = tx.send(scan(&directory, &focus));
        }) {
            self.pending = None;
            self.error = Some(error.to_string());
        }
    }

    fn receive(&mut self) {
        let Some(rx) = &self.pending else { return };
        match rx.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => self.error = Some("Directory scan stopped".into()),
            Ok(Err(error)) => self.error = Some(format!("Cannot read folder · {error}")),
            Ok(Ok(folder)) => self.folder = folder,
        }
        self.pending = None;
    }

    fn list(&mut self) -> &mut List {
        if self.browsing {
            &mut self.folder
        } else {
            &mut self.tabs
        }
    }

    fn parent(&mut self) {
        let parent = match self.directory.parent() {
            _ if self.directory.file_name().is_none() && self.directory.is_relative() => {
                self.directory.join("..")
            }
            Some(path) if path.as_os_str().is_empty() => PathBuf::from("."),
            Some(path) => path.to_owned(),
            None => return,
        };
        self.visit(parent, self.directory.clone());
    }

    fn open(&mut self) -> Action {
        let list = self.list();
        let Some(entry) = list.entries.get(list.selected) else {
            return Action::Stay;
        };
        if !entry.directory {
            return Action::Open(entry.path.clone());
        }
        let directory = entry.path.clone();
        self.visit(directory, PathBuf::new());
        Action::Stay
    }

    pub fn key(&mut self, key: Key) -> Action {
        let page = usize::from((self.panel.rows.height / self.panel.step.max(1)).max(1));
        let list = self.list();
        let last = list.entries.len().saturating_sub(1);
        match key {
            Key::Escape | Key::Interrupt | Key::Char('q') => return Action::Close,
            Key::Tab => self.browsing = !self.browsing,
            Key::Down | Key::Char('j') => list.selected = (list.selected + 1).min(last),
            Key::Up | Key::Char('k') => list.selected = list.selected.saturating_sub(1),
            Key::PageDown | Key::Control('d') => list.selected = (list.selected + page).min(last),
            Key::PageUp | Key::Control('u') => list.selected = list.selected.saturating_sub(page),
            Key::Char('G') => list.selected = last,
            Key::Char('g') => list.selected = 0,
            Key::Left | Key::Backspace | Key::Char('h') => self.parent(),
            Key::Char(' ') => {
                return match self.open() {
                    Action::Open(path) => Action::Peek(path),
                    action => action,
                };
            }
            Key::Enter | Key::Right | Key::Char('l') => return self.open(),
            _ => {}
        }
        Action::Stay
    }

    pub fn loading(&self) -> bool {
        self.pending.is_some()
    }
}
