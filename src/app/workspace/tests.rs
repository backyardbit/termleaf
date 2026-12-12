use super::super::tests::headless_app;
use super::*;

fn app() -> (App, Receiver<Event>) {
    headless_app(Pane {
        columns: 80,
        rows: 24,
    })
}

#[test]
fn controls_reserve_their_own_cells_and_hide_for_reading() {
    let (mut app, _) = app();
    let area = Rect::new(0, 0, 81, 26);
    app.workspace.resize(area);
    assert_eq!(app.workspace.pages(), Rect::new(1, 1, 79, 24));
    app.handle(Event::Key(Key::Char('b')));
    assert!(app.workspace.pages().x > 1);
    app.handle(Event::Key(Key::Controls));
    assert_eq!(app.workspace.pages(), page_area(area));
}

#[test]
fn thumbnails_render_the_whole_page_and_clicks_jump_to_it() {
    let (mut app, _) = app();
    app.workspace.resize(Rect::new(0, 0, 81, 26));
    app.handle(Event::Key(Key::Char('b')));
    let previews = app.previews();
    assert_eq!(previews.len(), 3);
    let preview = &previews[1];
    assert_eq!(preview.key.page, 1);
    assert!(preview.area.right() <= app.workspace.pages().x);
    app.handle(Event::Mouse(MouseInput::Press(ScreenCell {
        column: preview.area.x,
        row: preview.area.y,
    })));
    assert_eq!(app.viewer.page(), 1);
}

#[test]
fn searching_for_a_filename_shortcut_keeps_it_in_the_query() {
    let (mut app, _) = app();
    for key in "/ob".chars() {
        app.handle(Event::Key(Key::Char(key)));
    }
    assert_eq!(app.keys.search_line(), Some("ob"));
}

fn finish(app: &mut App, inbox: &Receiver<Event>) {
    while app.workspace.pending.is_some() {
        app.handle(inbox.recv_timeout(Duration::from_secs(5)).unwrap());
    }
}

#[test]
fn switching_back_restores_the_page_and_failed_opens_leave_it_alone() {
    let (mut app, inbox) = app();
    app.apply(Command::Last);
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    app.open(dir.join("two-pages.pdf"), Mode::Open);
    finish(&mut app, &inbox);
    assert_eq!(app.viewer.page_count(), 2);
    app.handle(Event::Key(Key::Char('[')));
    finish(&mut app, &inbox);
    assert_eq!(app.viewer.page(), 2);
    app.open(dir.join("missing"), Mode::Open);
    finish(&mut app, &inbox);
    assert_eq!(app.viewer.page(), 2);
    assert!(app.status().contains("Cannot open"));
}

#[test]
fn a_quick_preview_returns_to_the_original_document_without_leaving_a_tab() {
    let (mut app, inbox) = app();
    app.apply(Command::Last);
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/two-pages.pdf");
    app.picker_action(files::Action::Peek(path));
    finish(&mut app, &inbox);
    assert_eq!(app.viewer.page_count(), 2);
    app.handle(Event::Key(Key::Char(' ')));
    finish(&mut app, &inbox);
    assert_eq!(app.viewer.page(), 2);
    assert_eq!(app.workspace.tabs.len(), 1);
}

#[test]
fn visible_thumbnails_reach_the_terminal_and_stay_cached_while_panning() {
    let (mut app, inbox) = app();
    app.workspace.resize(Rect::new(0, 0, 97, 26));
    app.handle(Event::Key(Key::Char('b')));
    let previews = app.previews();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        app.prepare_frame(Instant::now());
        if previews.iter().all(|p| app.cached(p.key).is_some()) {
            break;
        }
        app.handle(
            inbox
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap(),
        );
    }
    let ids: Vec<_> = previews.iter().map(|p| app.cached(p.key)).collect();
    app.apply(Command::Scroll {
        columns: 0,
        rows: 1,
    });
    app.prepare_frame(Instant::now());
    assert_eq!(
        ids,
        previews
            .iter()
            .map(|p| app.cached(p.key))
            .collect::<Vec<_>>()
    );
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(97, 26)).unwrap();
    let drawn = terminal.draw(|f| app.draw(f)).unwrap();
    for p in previews {
        assert!(
            drawn.buffer[(p.area.x, p.area.y)]
                .symbol()
                .contains('\u{10eeee}')
        );
    }
}

#[test]
fn toolbar_and_thumbnail_offsets_leave_clicks_on_the_right_page_cell() {
    let (mut app, _) = app();
    app.workspace.resize(Rect::new(0, 0, 97, 26));
    app.handle(Event::Key(Key::Char('b')));
    let at = ScreenCell { column: 16, row: 1 };
    assert_eq!(
        app.page_input(MouseInput::Press(at)),
        Some(MouseInput::Press(ScreenCell { column: 0, row: 0 }))
    );
}

#[test]
fn a_write_during_open_is_rechecked_on_the_new_tab() {
    let (mut app, inbox) = app();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/two-pages.pdf");
    app.open(path, Mode::Open);
    let opening = app.workspace.pending.as_ref().unwrap().generation;
    app.handle(Event::FileChanged(opening));
    finish(&mut app, &inbox);
    assert!(app.reload_at.is_some());
}

#[test]
fn scrolling_the_sidebar_away_and_back_reuses_the_image_in_the_terminal() {
    let (mut app, inbox) = app();
    app.workspace.resize(Rect::new(0, 0, 97, 18));
    app.handle(Event::Key(Key::Char('b')));
    let key = app.previews()[0].key;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        app.prepare_frame(Instant::now());
        if app.cached(key).is_some() {
            break;
        }
        app.handle(
            inbox
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap(),
        );
    }
    let id = app.cached(key);
    for direction in [Wheel::Down, Wheel::Up] {
        app.handle(Event::Mouse(MouseInput::Wheel {
            direction,
            at: ScreenCell { column: 2, row: 3 },
            zoom: false,
            sideways: false,
        }));
        app.prepare_frame(Instant::now());
    }
    assert_eq!(app.cached(key), id);
}

#[test]
fn graphical_controls_and_dialogs_are_images_with_no_terminal_labels() {
    let (mut app, inbox) = app();
    app.workspace.resize(Rect::new(0, 0, 81, 26));
    app.ui.text = false;
    for key in [None, Some('b'), Some('t'), Some('t'), Some('o')] {
        if let Some(ch) = key {
            app.handle(Event::Key(Key::Char(ch)));
        }
        app.prepare_ui();
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.ui.busy() {
            app.handle(
                inbox
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .unwrap(),
            );
            app.prepare_ui();
        }
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(81, 26)).unwrap();
        let frame = terminal.draw(|f| app.draw(f)).unwrap();
        for cell in frame.buffer.content() {
            assert!(
                cell.symbol().trim().is_empty() || cell.symbol().contains('\u{10eeee}'),
                "{}",
                cell.symbol()
            );
        }
        for y in [0, 25] {
            assert!(frame.buffer[(4, y)].symbol().contains('\u{10eeee}'));
        }
        if app.outline.shown() || app.workspace.files.is_some() {
            assert!(frame.buffer[(40, 13)].symbol().contains('\u{10eeee}'));
        }
        app.outgoing.clear();
        app.prepare_ui();
        assert!(app.outgoing.is_empty());
    }
}

#[test]
fn landscape_thumbnails_fit_more_pages_in_a_split_pane() {
    let (mut app, _) = app();
    let page = crate::pdf::PageInfo {
        size: crate::pdf::PageSize {
            width: 720.,
            height: 430.,
        },
        links: Vec::new(),
    };
    app.viewer.reloaded(vec![page; 5]);
    app.workspace.resize(Rect::new(0, 0, 44, 24));
    app.handle(Event::Key(Key::Char('b')));
    assert!(app.previews().len() >= 4);
}

#[test]
fn the_graphical_footer_distinguishes_a_failed_reload_from_a_filename() {
    let (mut app, _) = app();
    app.file_name = "unreadable.pdf".into();
    app.ui.text = false;
    app.workspace.resize(Rect::new(0, 0, 81, 26));
    assert!(matches!(
        app.footer(),
        Body::Document {
            unreadable: false,
            ..
        }
    ));
    app.viewer.unreadable();
    assert!(matches!(
        app.footer(),
        Body::Document {
            unreadable: true,
            ..
        }
    ));
}

#[test]
fn clicking_the_active_tab_cross_restores_the_previous_document() {
    let (mut app, inbox) = app();
    app.workspace.resize(Rect::new(0, 0, 81, 26));
    app.apply(Command::Last);
    app.open(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/two-pages.pdf"),
        Mode::Open,
    );
    finish(&mut app, &inbox);
    app.handle(Event::Mouse(MouseInput::Press(ScreenCell {
        column: 78,
        row: 0,
    })));
    finish(&mut app, &inbox);
    assert_eq!(app.workspace.tabs.len(), 1);
    assert_eq!(app.viewer.page(), 2);
    assert_eq!(app.workspace.tab_row(), 0);
}

#[test]
fn closing_a_background_tab_keeps_the_preview_without_reopening_the_closed_file() {
    let (mut app, inbox) = app();
    app.workspace.resize(Rect::new(0, 0, 80, 26));
    app.open(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/two-pages.pdf"),
        Mode::Preview,
    );
    finish(&mut app, &inbox);
    let generation = app.generation;
    app.handle(Event::Mouse(MouseInput::Press(ScreenCell {
        column: 38,
        row: 0,
    })));
    assert!(app.workspace.pending.is_none());
    assert!(app.workspace.back.is_none());
    assert_eq!(app.workspace.tabs.len(), 1);
    assert_eq!(app.workspace.active, 0);
    assert_eq!(app.generation, generation);
    assert_eq!(app.viewer.page_count(), 2);
}

#[test]
fn the_cross_highlights_separately_from_the_tab_title() {
    let (mut app, _) = app();
    app.workspace.resize(Rect::new(0, 0, 80, 26));
    app.workspace.tabs.push(Tab {
        path: PathBuf::from("notes.md"),
        bookmark: None,
    });
    let mut hover = |column| {
        app.handle(Event::Mouse(MouseInput::Hover(ScreenCell {
            column,
            row: 0,
        })));
        app.panels()
    };
    assert_ne!(hover(5), hover(38));
}

#[test]
fn opening_the_sidebar_requests_previews_immediately_while_pages_reflow() {
    let (mut app, _inbox) = app();
    app.workspace.resize(Rect::new(0, 0, 82, 26));
    let now = Instant::now();
    let cell = app.viewer.view().layout.cell();
    assert_eq!(app.viewer.view().pane, pane_of(app.workspace.pages()));
    app.handle(Event::Key(Key::Char('b')));
    app.fit_to_at(cell, pane_of(app.workspace.pages()), now);
    app.prepare_frame(now);
    assert!(app.may_transmit(now));
    assert!(app.in_flight.contains(&app.previews()[0].key));
}

#[test]
fn clicking_a_thumbnail_keeps_the_sidebar_stationary() {
    let (mut app, _inbox) = app();
    app.workspace.resize(Rect::new(0, 0, 82, 18));
    app.handle(Event::Key(Key::Char('b')));
    app.workspace.first = Some(1);
    let second = app.previews()[0].area;
    app.preview_input(MouseInput::Press(ScreenCell {
        column: second.x,
        row: second.y,
    }));
    assert_eq!(app.viewer.page(), 1);
    assert_eq!(app.previews()[0].key.page, 1);
}

#[test]
fn video_tabs_play_pause_seek_and_close_back_to_the_document() {
    use std::process::Command;
    if Command::new("ffmpeg").arg("-version").output().is_err() {
        return;
    }
    let path = std::env::temp_dir().join(format!("termleaf-tab-{}.mp4", std::process::id()));
    assert!(
        Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=160x90:rate=15",
                "-t",
                "2",
                "-c:v",
                "mpeg4",
                "-n"
            ])
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    let (mut app, inbox) = app();
    app.workspace.resize(Rect::new(0, 0, 100, 26));
    app.open(path.clone(), Mode::Open);
    finish(&mut app, &inbox);
    assert!(app.workspace.player.is_some());
    app.handle(Event::Key(Key::Char(' ')));
    assert!(app.workspace.player.as_ref().unwrap().paused);
    app.handle(Event::Mouse(MouseInput::Press(ScreenCell {
        column: 50,
        row: 1,
    })));
    app.handle(Event::Key(Key::Char('W')));
    finish(&mut app, &inbox);
    assert!(app.workspace.player.is_none());
    assert_eq!(app.viewer.page_count(), 3);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn dark_mode_persists_when_opening_another_tab() {
    let (mut app, inbox) = app();
    app.handle(Event::Key(Key::Char('i')));
    assert!(app.dark);
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/two-pages.pdf");
    app.open(path, Mode::Open);
    finish(&mut app, &inbox);
    assert!(app.dark);
    assert_eq!(app.viewer.page_count(), 2);
}
