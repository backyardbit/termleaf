use super::*;
use crate::layout::{CellSize, Pane};
use crate::pdf::{PageInfo, PageSize};

fn document(pages: usize, rows: u32) -> Viewer {
    let page = PageInfo {
        size: PageSize {
            width: 100.,
            height: 100.,
        },
        links: vec![],
    };
    Viewer::new(
        vec![page; pages],
        CellSize {
            width: 10,
            height: 20,
        },
        Pane { columns: 40, rows },
    )
}

#[test]
fn every_button_works_even_in_a_split_pane() {
    let mut viewer = document(12, 20);
    viewer.apply(Command::Next(1));
    for width in [40, 60, 80, 120] {
        let actions: Vec<_> = (0..width)
            .filter_map(|column| toolbar(width, column, &viewer))
            .collect();
        for action in [
            Action::Files,
            Action::Thumbnails,
            Action::Apply(Command::Previous(1)),
            Action::Apply(Command::Next(1)),
            Action::Apply(Command::Zoom {
                steps: 1,
                anchor: None,
            }),
            Action::Apply(Command::Zoom {
                steps: -1,
                anchor: None,
            }),
            Action::Apply(Command::FitPage),
            Action::Apply(Command::FitWidth),
            Action::Search,
            Action::Hide,
        ] {
            assert!(actions.contains(&action), "{width}: {action:?}");
        }
        assert_eq!(toolbar(width, width, &viewer), None);
    }
}

#[test]
fn labels_are_clickable_and_page_count_is_read_only() {
    let mut viewer = document(12, 20);
    viewer.apply(Command::Next(1));
    let items = buttons(110, &viewer, true, None);
    for (label, action) in [
        ("Files", Some(Action::Files)),
        ("Thumbnails", Some(Action::Thumbnails)),
        ("2 / 12", None),
        ("Search", Some(Action::Search)),
        ("F2", Some(Action::Hide)),
    ] {
        let item = items.iter().find(|b| b.label == label).unwrap();
        for column in item.start..item.start + item.width {
            assert_eq!(toolbar(110, column, &viewer), action);
        }
    }
}

#[test]
fn dragging_to_either_end_reaches_the_document_boundary() {
    let mut viewer = document(5, 20);
    viewer.apply(scroll(&viewer, 19));
    assert_eq!(viewer.view().top, viewer.view().max_top());
    viewer.apply(scroll(&viewer, 10));
    assert!(viewer.view().top.abs_diff(viewer.view().max_top() / 2) < 8);
    viewer.apply(scroll(&viewer, 0));
    assert_eq!(viewer.view().top, 0);
}

#[test]
fn thumb_tracks_the_visible_fraction_without_painting_the_status_line() {
    let mut viewer = document(2, 20);
    for (row, first) in [(0, 0), (19, 205)] {
        viewer.apply(scroll(&viewer, row));
        assert_eq!(thumb(&viewer, 400), (first, 195));
    }
}

#[test]
fn a_fitting_document_and_a_one_row_track_stay_put() {
    for viewer in [document(1, 20), document(3, 1)] {
        assert_eq!(
            scroll(&viewer, 12),
            Command::Scroll {
                columns: 0,
                rows: 0
            }
        );
    }
}

#[test]
fn repeated_next_clicks_keep_the_same_target_at_page_ten() {
    let mut viewer = document(12, 20);
    viewer.apply(Command::GoTo(9));
    let next = |viewer: &Viewer| {
        (0..80)
            .filter(|&column| toolbar(80, column, viewer) == Some(Action::Apply(Command::Next(1))))
            .collect::<Vec<_>>()
    };
    let before = next(&viewer);
    viewer.apply(Command::Next(1));
    assert_eq!(before, next(&viewer));
}

#[test]
fn a_narrow_split_still_names_the_file_and_page_controls() {
    let items = buttons(40, &document(12, 20), true, None);
    assert!(items.iter().any(|b| b.label == "Files") && items.iter().any(|b| b.label == "Pages"));
}

#[test]
fn the_toolbar_reports_the_zoom_and_keeps_the_controls_grouped() {
    let mut viewer = document(3, 20);
    viewer.apply(Command::Zoom {
        steps: 1,
        anchor: None,
    });
    let buttons = buttons(96, &viewer, false, None);
    assert!(buttons.iter().any(|b| b.label == "110%"));
    for pair in buttons.windows(2) {
        assert!(pair[0].start + pair[0].width <= pair[1].start);
    }
}
