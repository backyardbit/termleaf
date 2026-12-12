use super::*;
use crate::keys::ScreenCell;

use std::time::{Duration, Instant};

#[test]
fn tabs_can_be_opened_while_the_directory_loads() {
    let tabs = [PathBuf::from("first.md"), PathBuf::from("second.md")];
    let mut files = Files::new(&tabs[0], &tabs);
    assert!(files.loading());
    files.key(Key::Tab);
    files.key(Key::Down);
    assert_eq!(files.key(Key::Enter), Action::Open(tabs[1].clone()));
}

fn display(files: &mut Files) -> Listing {
    let start = Instant::now();
    loop {
        let listing = files.listing(Rect::new(2, 1, 76, 16));
        if !files.loading() {
            return listing;
        }
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::yield_now();
    }
}

#[test]
fn going_up_selects_the_folder_we_just_left() {
    let current = Path::new("src/files/tests.rs");
    let mut files = Files::new(current, &[]);
    assert!(
        display(&mut files)
            .entries
            .iter()
            .any(|row| row.name == "tests.rs")
    );
    assert_eq!(files.key(Key::Enter), Action::Open(current.to_owned()));
    files.key(Key::Backspace);
    display(&mut files);
    assert_eq!(files.key(Key::Enter), Action::Stay);
    assert!(
        display(&mut files)
            .entries
            .iter()
            .any(|row| row.name == "tests.rs")
    );
    files.key(Key::Char('G'));
    assert_eq!(files.key(Key::Enter), Action::Open(current.to_owned()));
    assert_eq!(files.key(Key::Escape), Action::Close);
}

fn click(files: &mut Files, label: &str) -> Action {
    let listing = display(files);
    let area = if label == "Open tabs" {
        listing.panel.tabs
    } else {
        let index = listing
            .entries
            .iter()
            .position(|row| row.name == label)
            .unwrap();
        let mut rows = listing.panel.rows;
        rows.y += u16::try_from(index).unwrap() * listing.panel.step;
        rows
    };
    let at = ScreenCell {
        column: area.x + area.width / 2,
        row: area.y + 1,
    };
    files.mouse(MouseInput::Press(at));
    files.mouse(MouseInput::Release(at))
}

#[test]
fn clicking_a_tab_opens_the_document_from_its_original_folder() {
    let tabs = [
        PathBuf::from("src/files/tests.rs"),
        PathBuf::from("elsewhere/other.md"),
    ];
    let mut files = Files::new(&tabs[0], &tabs);
    assert_eq!(click(&mut files, "Open tabs"), Action::Stay);
    assert_eq!(click(&mut files, "other.md"), Action::Open(tabs[1].clone()));
}

#[test]
fn browsing_from_a_bare_filename_keeps_the_original_tab_path() {
    let current = Path::new("Cargo.toml");
    let mut files = Files::new(current, &[current.to_owned()]);
    display(&mut files);
    assert_eq!(files.key(Key::Enter), Action::Open(current.to_owned()));
}

#[test]
fn an_unreadable_folder_reports_the_problem_and_keeps_tabs_available() {
    let current = Path::new("Cargo.toml/not-a-file");
    let tabs = [PathBuf::from("README.md")];
    let mut files = Files::new(current, &tabs);
    assert!(display(&mut files).message.contains("Cannot read folder"));
    assert_eq!(files.key(Key::Enter), Action::Stay);
    files.key(Key::Tab);
    assert_eq!(files.key(Key::Enter), Action::Open(tabs[0].clone()));
}

#[test]
fn space_previews_the_selected_file() {
    let current = Path::new("src/files/tests.rs");
    let mut files = Files::new(current, &[]);
    display(&mut files);
    assert_eq!(files.key(Key::Char(' ')), Action::Peek(current.to_owned()));
}
