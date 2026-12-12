use super::*;

#[test]
fn movie_extensions_are_case_insensitive_and_do_not_take_over_documents() {
    assert!(recognizes(Path::new("a.MP4")));
    assert!(recognizes(Path::new("a.webm")));
    assert!(!recognizes(Path::new("a.pdf")));
}

#[test]
fn a_portrait_movie_fits_inside_a_wide_pane() {
    let clip = Clip {
        width: 360,
        height: 640,
        duration: Duration::from_secs(3),
    };
    let rect = clip.fit(
        Rect::new(1, 2, 80, 28),
        CellSize {
            width: 10,
            height: 20,
        },
    );
    assert_eq!(rect, Rect::new(25, 2, 32, 28));
}

#[test]
fn the_timeline_seeks_within_the_movie_and_ignores_the_buttons() {
    assert_eq!(
        seek_position(50, 100, Duration::from_secs(30)),
        Some(Duration::from_secs(15))
    );
    assert_eq!(seek_position(1, 100, Duration::from_secs(30)), None);
    assert_eq!(seek_position(5, 10, Duration::from_secs(30)), None);
}

#[test]
fn a_real_video_decodes_distinct_frames_and_seeks() {
    if Command::new("ffmpeg").arg("-version").output().is_err() {
        return;
    }
    let path = std::env::temp_dir().join(format!("termleaf-movie-{}.mp4", std::process::id()));
    let status = Command::new("ffmpeg")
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
            "-n",
        ])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    let clip = probe(&path).unwrap();
    assert_eq!(clip.duration, Duration::from_secs(2));
    let decoder = Decoder::start(&path, clip, Duration::ZERO).unwrap();
    let first = decoder.frames.recv_timeout(Duration::from_secs(5)).unwrap();
    let second = decoder.frames.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_ne!(first, second);
    drop(decoder);
    let later = Decoder::start(&path, clip, Duration::from_secs(1)).unwrap();
    let frame = later.frames.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_ne!(first, frame);
    std::fs::remove_file(path).unwrap();
}
