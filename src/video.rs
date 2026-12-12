#[cfg(test)]
mod tests;

use crate::layout::CellSize;
use crate::pdf::{PageInfo, PageSize};
use anyhow::{Context, Result, ensure};
use image::RgbaImage;
use ratatui::layout::Rect;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{
    Arc,
    mpsc::{self, Receiver, TryRecvError},
};
use std::thread;
use std::time::{Duration, Instant};

const FPS: u32 = 15;
const STEP: Duration = Duration::from_nanos(1_000_000_000 / 15);
pub const EDGE: u16 = 14;

pub fn recognizes(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" | "mpg" | "mpeg"
            )
        })
}

fn input(cmd: &mut Command, path: &Path) -> Result<()> {
    ensure!(path.is_file(), "expected a local video");
    cmd.stdin(Stdio::null())
        .stderr(Stdio::null())
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,avi,mpeg",
            "-i",
        ])
        .arg(std::path::absolute(path)?);
    Ok(())
}

#[derive(Clone, Copy, Debug)]
pub struct Clip {
    width: u32,
    height: u32,
    pub duration: Duration,
}

pub fn probe(path: &Path) -> Result<Clip> {
    let mut cmd = Command::new("ffprobe");
    cmd.args([
        "-select_streams",
        "V:0",
        "-show_entries",
        "stream=width,height,sample_aspect_ratio:stream_side_data=rotation:format=duration",
        "-of",
        "json",
    ]);
    input(&mut cmd, path)?;
    let output = cmd.output().context("install FFmpeg with ffprobe")?;
    ensure!(output.status.success(), "cannot read video");
    let value: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    let stream = &value["streams"][0];
    let mut width = stream["width"].as_f64().context("no video stream")?;
    let mut height = stream["height"].as_f64().context("no video height")?;
    if let Some((a, b)) = stream["sample_aspect_ratio"]
        .as_str()
        .and_then(|v| v.split_once(':'))
    {
        let ratio = a.parse::<f64>()? / b.parse::<f64>()?;
        if ratio.is_finite() && ratio > 0. {
            width *= ratio;
        }
    }
    if stream["side_data_list"][0]["rotation"]
        .as_i64()
        .unwrap_or(0)
        % 180
        != 0
    {
        std::mem::swap(&mut width, &mut height);
    }
    ensure!(width > 0. && height > 0., "invalid movie size");
    let scale = (640. / width).min(480. / height).min(1.);
    let duration = Duration::try_from_secs_f64(
        value["format"]["duration"]
            .as_str()
            .context("unknown video duration")?
            .parse()?,
    )?;
    ensure!(!duration.is_zero(), "empty movie");
    let dimension = |v| crate::pdf::nearest_whole(v * scale).clamp(1, 640);
    Ok(Clip {
        width: dimension(width),
        height: dimension(height),
        duration,
    })
}

impl Clip {
    pub fn page(self) -> PageInfo {
        PageInfo {
            size: PageSize {
                width: self.width as f32,
                height: self.height as f32,
            },
            links: vec![],
        }
    }
    pub fn fit(self, area: Rect, cell: CellSize) -> Rect {
        if area.is_empty() {
            return area;
        }
        let ratio = f64::from(self.width) * f64::from(cell.height)
            / (f64::from(self.height) * f64::from(cell.width));
        let limit = |value: f64, max: u16| {
            u16::try_from(crate::pdf::nearest_whole(value))
                .unwrap_or(max)
                .clamp(1, max)
        };
        let w = limit(f64::from(area.height) * ratio, area.width);
        let h = limit(f64::from(area.width) / ratio, area.height);
        Rect::new(
            area.x + (area.width - w) / 2,
            area.y + (area.height - h) / 2,
            w,
            h,
        )
    }
}

struct Decoder {
    child: Child,
    frames: Receiver<RgbaImage>,
}

impl Decoder {
    fn start(path: &Path, clip: Clip, offset: Duration) -> Result<Self> {
        let mut cmd = Command::new("ffmpeg");
        cmd.args([
            "-nostdin",
            "-threads",
            "2",
            "-ss",
            &offset.as_secs_f64().to_string(),
        ]);
        input(&mut cmd, path)?;
        let filter = format!(
            "fps={FPS}:round=up,scale={}:{}:flags=bilinear",
            clip.width, clip.height
        );
        let mut child = cmd
            .args([
                "-map", "0:V:0", "-an", "-sn", "-dn", "-vf", &filter, "-pix_fmt", "rgba", "-f",
                "rawvideo", "pipe:1",
            ])
            .stdout(Stdio::piped())
            .spawn()
            .context("install FFmpeg to play video")?;
        let mut stdout = child.stdout.take().context("missing video pipe")?;
        let (tx, frames) = mpsc::sync_channel(2);
        thread::spawn(move || {
            loop {
                let mut image = RgbaImage::new(clip.width, clip.height);
                if stdout.read_exact(image.as_mut()).is_err() || tx.send(image).is_err() {
                    break;
                }
            }
        });
        Ok(Self { child, frames })
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Debug, Clone)]
pub struct Picture(pub Arc<RgbaImage>);
impl PartialEq for Picture {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for Picture {}

pub struct Player {
    path: PathBuf,
    pub clip: Clip,
    pub picture: Option<Picture>,
    decoder: Option<Decoder>,
    pub position: Duration,
    offset: Duration,
    next: Instant,
    pub paused: bool,
    pub failed: bool,
    waiting: bool,
}

impl Player {
    pub fn new(path: &Path, clip: Clip) -> Self {
        let mut player = Self {
            path: path.to_owned(),
            clip,
            picture: None,
            decoder: None,
            position: Duration::ZERO,
            offset: Duration::ZERO,
            next: Instant::now(),
            paused: false,
            failed: false,
            waiting: true,
        };
        player.seek(Duration::ZERO);
        player
    }
    pub fn seek(&mut self, offset: Duration) {
        self.offset = offset.min(self.clip.duration.saturating_sub(STEP));
        self.decoder = Decoder::start(&self.path, self.clip, self.offset).ok();
        self.failed = self.decoder.is_none();
        self.waiting = true;
        self.next = Instant::now();
    }
    pub fn toggle(&mut self) {
        if self.decoder.is_none() {
            self.seek(Duration::ZERO);
            self.paused = false;
        } else {
            self.paused = !self.paused;
        }
        self.next = Instant::now();
    }
    pub fn deadline(&self) -> Option<Instant> {
        (self.decoder.is_some() && (!self.paused || self.waiting)).then_some(self.next)
    }
    pub fn tick(&mut self, now: Instant) {
        if self.deadline().is_none_or(|t| t > now) {
            return;
        }
        let Some(decoder) = &self.decoder else {
            return;
        };
        for _ in 0..3 {
            match decoder.frames.try_recv() {
                Ok(frame) => {
                    self.picture = Some(Picture(Arc::new(frame)));
                    if self.waiting {
                        self.position = self.offset;
                        self.next = now;
                        self.waiting = false;
                    } else {
                        self.position = (self.position + STEP).min(self.clip.duration);
                    }
                    self.next += STEP;
                    if self.paused || self.next > now {
                        break;
                    }
                }
                Err(TryRecvError::Empty) => {
                    self.next = now + Duration::from_millis(8);
                    break;
                }
                Err(TryRecvError::Disconnected) => {
                    self.failed = self.waiting
                        || self.position + Duration::from_millis(250) < self.clip.duration;
                    if !self.failed {
                        self.position = self.clip.duration;
                    }
                    self.paused = true;
                    self.decoder = None;
                    break;
                }
            }
        }
    }
}

pub fn seek_position(column: u16, width: u16, duration: Duration) -> Option<Duration> {
    let span = width.checked_sub(EDGE * 2)?;
    if span == 0 || !(EDGE..width - EDGE).contains(&column) {
        return None;
    }
    Some(duration.mul_f64(f64::from(column - EDGE) / f64::from(span)))
}
pub fn clock(t: Duration) -> String {
    format!("{}:{:02}", t.as_secs() / 60, t.as_secs() % 60)
}
