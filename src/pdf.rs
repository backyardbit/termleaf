use crate::browser::WebAddress;
use crate::dark::{self, SampleFormat};
use anyhow::{Context, Result, bail, ensure};
use image::RgbImage;
use mupdf::{
    BlendMode, ColorParams, Colorspace, DestinationKind, Device, DisplayList, Document, Function,
    Image, Matrix, NativeDevice, Outline, Page, Path as VectorPath, Pixmap, Quad, Rect,
    StrokeState, Text, link::LinkDestination,
};
use std::cell::RefCell;

use crate::selection::{Glyph, PageText, TextLine};
use std::num::NonZero;
use std::rc::Rc;

const END_OF_FILE_MARKER: &[u8] = b"%%EOF";
const TRAILER_WINDOW: usize = 1024;
const WHITE: i32 = 255;
const IMAGE_SCALER_REACH: f32 = 5.0;
const FULL_PAGE_COVERAGE: f32 = 0.85;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PixelSize {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PixelRegion {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Scale(u32);

impl Scale {
    const UNITS_PER_PIXEL: f64 = 1000.0;

    pub fn from_pixels_per_point(pixels_per_point: f64) -> Self {
        Self(nearest_whole(pixels_per_point * Self::UNITS_PER_PIXEL).max(1))
    }

    pub fn at_most(pixels_per_point: f64) -> Self {
        Self(nearest_whole((pixels_per_point * Self::UNITS_PER_PIXEL).floor()).max(1))
    }

    pub fn pixels_per_point(self) -> f64 {
        f64::from(self.0) / Self::UNITS_PER_PIXEL
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is rounded and clamped into u32's range first"
)]
pub fn nearest_whole(value: f64) -> u32 {
    if value.is_nan() {
        return 0;
    }
    value.round().clamp(0.0, f64::from(u32::MAX)) as u32
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageSize {
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointRect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl PointRect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        (self.x0..=self.x1).contains(&x) && (self.y0..=self.y1).contains(&y)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LinkTarget {
    pub page: usize,
    pub top: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Destination {
    Page(LinkTarget),
    Web(WebAddress),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub area: PointRect,
    pub target: Destination,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Heading {
    pub title: String,
    pub depth: usize,
    pub target: Option<LinkTarget>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PageInfo {
    pub size: PageSize,
    pub links: Vec<Link>,
}

pub struct Pdf {
    recorded: Option<RecordedPage>,
    document: Document,
    page_count: usize,
}

struct RecordedPage {
    index: usize,
    list: DisplayList,
    images: Vec<PageImage>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ImageKind {
    Mask,
    Color {
        covers_page: bool,
        preserve: Option<bool>,
    },
}

struct PageImage {
    image: Image,
    area: Option<Rect>,
    decoded: Option<Pixmap>,
    kind: ImageKind,
}

impl PageImage {
    fn touches(&self, transform: &Matrix, region: &Rect) -> bool {
        let Some(area) = self.area else {
            return true;
        };
        let area = area.transform(transform);
        let source_pixel = (area.width() / self.image.width() as f32)
            .max(area.height() / self.image.height() as f32)
            .max(1.0);
        let reach = IMAGE_SCALER_REACH * source_pixel;
        let reached = Rect::new(
            area.x0 - reach,
            area.y0 - reach,
            area.x1 + reach,
            area.y1 + reach,
        );
        !reached.intersect(region).is_empty()
    }

    fn preserve(&mut self) -> bool {
        match &mut self.kind {
            ImageKind::Mask => false,
            ImageKind::Color { preserve, .. } => {
                if let Some(keep) = *preserve {
                    return keep;
                }
                let keep = !self
                    .decoded
                    .as_ref()
                    .is_some_and(pixmap_looks_like_scanned_page);
                *preserve = Some(keep);
                keep
            }
        }
    }
}

fn is_invertible_image(image: &Image) -> bool {
    image.bits_per_components() <= 1 || image.width() <= 2 || image.height() <= 2
}

fn covers_most_of_page(area: Rect, page_bounds: Rect) -> bool {
    let page_area = page_bounds.width() * page_bounds.height();
    let overlap = area.intersect(&page_bounds);
    page_area > 0.0 && (overlap.width() * overlap.height()) >= page_area * FULL_PAGE_COVERAGE
}

fn pixmap_looks_like_scanned_page(pixmap: &Pixmap) -> bool {
    let Ok(stride) = usize::try_from(pixmap.stride()) else {
        return false;
    };
    let Some(colorspace) = pixmap.color_space() else {
        return false;
    };
    let components = pixmap.n();
    let format = if colorspace.is_gray() && components >= 1 {
        SampleFormat::Gray { stride, components }
    } else if colorspace.is_rgb() && components >= 3 {
        SampleFormat::Rgb { stride, components }
    } else if colorspace.is_cmyk() && components >= 4 {
        SampleFormat::Cmyk { stride, components }
    } else {
        return false;
    };
    dark::is_scanned_page(pixmap.samples(), pixmap.width(), pixmap.height(), format)
}

struct PageImages {
    bounds: Rect,
    found: Vec<PageImage>,
    pattern_depth: usize,
}

impl PageImages {
    fn new(bounds: Rect) -> Self {
        Self {
            bounds,
            found: Vec::new(),
            pattern_depth: 0,
        }
    }

    fn found(&mut self, image: &Image, ctm: Matrix, color: bool) {
        let area = (self.pattern_depth == 0).then(|| Rect::new(0.0, 0.0, 1.0, 1.0).transform(&ctm));
        let kind = if color && let Some(area) = area {
            let covers_page = covers_most_of_page(area, self.bounds);
            let preserve = if is_invertible_image(image) {
                Some(false)
            } else if !covers_page {
                Some(true)
            } else {
                None
            };
            ImageKind::Color {
                covers_page,
                preserve,
            }
        } else {
            ImageKind::Mask
        };
        self.found.push(PageImage {
            image: image.clone(),
            area,
            decoded: None,
            kind,
        });
    }
}

impl NativeDevice for PageImages {
    fn fill_image(&mut self, image: &Image, ctm: Matrix, _: f32, _: ColorParams) {
        self.found(image, ctm, true);
    }

    fn fill_image_mask(
        &mut self,
        image: &Image,
        ctm: Matrix,
        _: &Colorspace,
        _: &[f32],
        _: f32,
        _: ColorParams,
    ) {
        self.found(image, ctm, false);
    }

    fn clip_image_mask(&mut self, image: &Image, ctm: Matrix, _: Rect) {
        self.found(image, ctm, false);
    }

    fn begin_tile(
        &mut self,
        _: Rect,
        _: Rect,
        _: f32,
        _: f32,
        _: Matrix,
        _: Option<NonZero<i32>>,
        _: Option<NonZero<i32>>,
    ) -> Option<NonZero<i32>> {
        self.pattern_depth += 1;
        None
    }

    fn end_tile(&mut self) {
        self.pattern_depth = self.pattern_depth.saturating_sub(1);
    }
}

struct ImageMaskDevice {
    inner: Device,
    unit_square: VectorPath,
    gray: Colorspace,
    page_bounds: Rect,
    full_page_decisions: Vec<(Rect, bool)>,
    mask_depth: usize,
    pattern_depth: usize,
    clips: Vec<bool>,
    group_alphas: Vec<f32>,
}

impl ImageMaskDevice {
    fn new(
        pixmap: &Pixmap,
        page_bounds: Rect,
        full_page_decisions: Vec<(Rect, bool)>,
    ) -> Result<Self> {
        let mut unit_square = VectorPath::new()?;
        unit_square.rect(0.0, 0.0, 1.0, 1.0)?;
        Ok(Self {
            inner: Device::from_pixmap(pixmap)?,
            unit_square,
            gray: Colorspace::device_gray(),
            page_bounds,
            full_page_decisions,
            mask_depth: 0,
            pattern_depth: 0,
            clips: Vec::new(),
            group_alphas: Vec::new(),
        })
    }

    fn active(&self) -> bool {
        self.mask_depth == 0 && self.pattern_depth == 0
    }

    fn preserve_full_page(&self, area: Rect, image: &Image) -> bool {
        if let Some((_, keep)) = self.full_page_decisions.iter().find(|(known, _)| {
            (known.x0 - area.x0).abs() <= 2.0
                && (known.y0 - area.y0).abs() <= 2.0
                && (known.x1 - area.x1).abs() <= 2.0
                && (known.y1 - area.y1).abs() <= 2.0
        }) {
            return *keep;
        }
        !image
            .to_pixmap()
            .ok()
            .is_some_and(|pixmap| pixmap_looks_like_scanned_page(&pixmap))
    }
}

impl NativeDevice for ImageMaskDevice {
    fn fill_image(&mut self, img: &Image, ctm: Matrix, alpha: f32, cp: ColorParams) {
        if !self.active() || is_invertible_image(img) {
            return;
        }
        let area = Rect::new(0.0, 0.0, 1.0, 1.0).transform(&ctm);
        if covers_most_of_page(area, self.page_bounds) && !self.preserve_full_page(area, img) {
            return;
        }
        let group_alpha = self.group_alphas.iter().copied().product::<f32>();
        let _ = self.inner.fill_path(
            &self.unit_square,
            false,
            &ctm,
            &self.gray,
            &[1.0],
            alpha * group_alpha,
            cp,
        );
    }

    fn clip_path(&mut self, path: &VectorPath, even_odd: bool, ctm: Matrix, _: Rect) {
        if self.active() {
            let _ = self.inner.clip_path(path, even_odd, &ctm);
            self.clips.push(true);
        }
    }

    fn clip_stroke_path(&mut self, path: &VectorPath, stroke: &StrokeState, ctm: Matrix, _: Rect) {
        if self.active() {
            let _ = self.inner.clip_stroke_path(path, stroke, &ctm);
            self.clips.push(true);
        }
    }

    fn clip_text(&mut self, text: &Text, ctm: Matrix, _: Rect) {
        if self.active() {
            let _ = self.inner.clip_text(text, &ctm);
            self.clips.push(true);
        }
    }

    fn clip_stroke_text(&mut self, text: &Text, stroke: &StrokeState, ctm: Matrix, _: Rect) {
        if self.active() {
            let _ = self.inner.clip_stroke_text(text, stroke, &ctm);
            self.clips.push(true);
        }
    }

    fn clip_image_mask(&mut self, img: &Image, ctm: Matrix, _: Rect) {
        if self.active() {
            let _ = self.inner.clip_image_mask(img, &ctm);
            self.clips.push(true);
        }
    }

    fn pop_clip(&mut self) {
        if self.active() && self.clips.pop() == Some(true) {
            let _ = self.inner.pop_clip();
        }
    }

    fn begin_mask(&mut self, _: Rect, _: bool, _: &Colorspace, _: &[f32], _: ColorParams) {
        self.mask_depth += 1;
    }

    fn end_mask(&mut self, _: &Function) {
        self.mask_depth = self.mask_depth.saturating_sub(1);
        if self.active() {
            self.clips.push(false);
        }
    }

    fn begin_group(&mut self, _: Rect, _: &Colorspace, _: bool, _: bool, _: BlendMode, alpha: f32) {
        if self.active() {
            self.group_alphas.push(alpha);
        }
    }

    fn end_group(&mut self) {
        if self.active() {
            self.group_alphas.pop();
        }
    }

    fn begin_tile(
        &mut self,
        _: Rect,
        _: Rect,
        _: f32,
        _: f32,
        _: Matrix,
        _: Option<NonZero<i32>>,
        _: Option<NonZero<i32>>,
    ) -> Option<NonZero<i32>> {
        self.pattern_depth += 1;
        None
    }

    fn end_tile(&mut self) {
        self.pattern_depth = self.pattern_depth.saturating_sub(1);
    }
}

fn page_images(list: &DisplayList) -> Result<Vec<PageImage>> {
    let bounds = list.bounds();
    let images = Rc::new(RefCell::new(PageImages::new(bounds)));
    {
        let device = Device::from_native(Rc::clone(&images))?;
        list.run(&device, &Matrix::IDENTITY, bounds)?;
    }
    Ok(std::mem::take(&mut images.borrow_mut().found))
}

fn decode_whole_images_in(
    images: &mut [PageImage],
    transform: &Matrix,
    region: &Rect,
) -> Result<()> {
    for image in images
        .iter_mut()
        .filter(|image| image.decoded.is_none() && image.touches(transform, region))
    {
        image.decoded = Some(image.image.to_pixmap()?);
    }
    Ok(())
}

const TEXT_EXTENSIONS: &[&str] = &[
    "txt", "text", "log", "rst", "tex", "bib", "sty", "csv", "tsv", "json", "jsonl", "toml",
    "yaml", "yml", "xml", "ini", "conf", "cfg", "css", "rs", "py", "js", "jsx", "ts", "tsx", "go",
    "java", "c", "cpp", "cc", "h", "hpp", "cs", "swift", "kt", "rb", "php", "lua", "sh", "bash",
    "zsh", "fish", "sql", "diff", "patch",
];

impl Pdf {
    pub fn from_file_bytes(bytes: &[u8], path: &std::path::Path) -> Result<Self> {
        let extension = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let markdown = matches!(extension.as_str(), "md" | "markdown");
        if !markdown && !TEXT_EXTENSIONS.contains(&extension.as_str()) {
            return Self::from_bytes(bytes);
        }
        if bytes.is_empty() || bytes.contains(&0) || bytes.starts_with(b"%PDF-") {
            return Self::from_bytes(bytes);
        }
        let source = std::str::from_utf8(bytes).context("expected UTF-8 text")?;
        if markdown {
            return Self::from_bytes(crate::markdown::render(source).as_bytes());
        }
        let escaped = source
            .replace('&', "&amp;amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let html = format!(
            r#"<html><head><meta charset="utf-8"></head><body><pre>{escaped}</pre></body></html>"#
        );
        Self::from_bytes(html.as_bytes())
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        ensure!(!bytes.is_empty(), "the document is empty");
        let complete = is_complete(bytes);
        ensure!(
            !bytes.starts_with(b"%PDF-") || complete,
            "the PDF is incomplete"
        );
        static DISABLE_EXTERNAL_FONTS: std::sync::Once = std::sync::Once::new();
        DISABLE_EXTERNAL_FONTS.call_once(|| mupdf::Context::get().set_use_document_css(false));
        let document = Document::from_bytes(bytes, "")?;
        ensure!(!document.is_pdf() || complete, "the PDF is incomplete");
        let page_count = usize::try_from(document.page_count()?)?;
        ensure!(page_count > 0, "the document has no pages");
        if !document.is_pdf() {
            document.load_page(0)?.bounds()?;
        }
        Ok(Self {
            recorded: None,
            document,
            page_count,
        })
    }

    pub fn pages(&self) -> Vec<PageInfo> {
        (0..self.page_count)
            .map(|index| {
                self.load(index)
                    .and_then(|page| page_info(&page))
                    .unwrap_or(PageInfo {
                        size: PageSize {
                            width: 612.0,
                            height: 792.0,
                        },
                        links: Vec::new(),
                    })
            })
            .collect()
    }

    pub fn page_count(&self) -> usize {
        self.page_count
    }

    pub fn outline(&self) -> Vec<Heading> {
        let mut headings = Vec::new();
        if let Ok(outline) = self.document.outlines() {
            flatten_outline(&outline, 0, &mut headings);
        }
        headings
    }

    pub fn search(&self, page_index: usize, query: &str) -> Result<Vec<crate::search::Hit>> {
        use mupdf::text_page::SearchHitResponse;
        let mut hits = Vec::new();
        if query.trim().is_empty() {
            return Ok(hits);
        }
        let page = self.load(page_index)?;
        let bounds = page.bounds()?;
        let text = page.to_text_page(mupdf::TextPageFlags::empty())?;
        text.search_cb(query, &mut hits, |hits, quads| {
            let areas = quads.iter().map(|quad| quad_area(quad, &bounds)).collect();
            hits.push(crate::search::Hit {
                page: page_index,
                areas,
            });
            if hits.len() >= crate::search::MAX_HITS {
                SearchHitResponse::AbortSearch
            } else {
                SearchHitResponse::ContinueSearch
            }
        })?;
        Ok(hits)
    }

    pub fn text(&self, page_index: usize) -> Result<PageText> {
        let page = self.load(page_index)?;
        let bounds = page.bounds()?;
        let text = page.to_text_page(mupdf::TextPageFlags::empty())?;
        let lines = text
            .blocks()
            .enumerate()
            .flat_map(|(block, content)| {
                content
                    .lines()
                    .map(|line| TextLine {
                        block,
                        glyphs: line
                            .chars()
                            .filter_map(|glyph| {
                                Some(Glyph {
                                    character: glyph.char()?,
                                    area: quad_area(&glyph.quad(), &bounds),
                                })
                            })
                            .collect(),
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        Ok(PageText::from_lines(lines))
    }

    pub fn render(
        &mut self,
        page_index: usize,
        scale: Scale,
        region: PixelRegion,
        dark: bool,
    ) -> Result<RgbImage> {
        let recorded = self.recording(page_index)?;
        let bounds = recorded.list.bounds();
        let mut transform = Matrix::new_translate(-bounds.x0, -bounds.y0);
        let pixels_per_point = scale_factor(scale);
        transform.concat(Matrix::new_scale(pixels_per_point, pixels_per_point));
        let mut pixmap = Pixmap::new(
            &Colorspace::device_rgb(),
            i32::try_from(region.x)?,
            i32::try_from(region.y)?,
            i32::try_from(region.width)?,
            i32::try_from(region.height)?,
            false,
        )?;
        pixmap.clear_with(WHITE)?;
        let area = Rect::from(pixmap.rect());
        decode_whole_images_in(&mut recorded.images, &transform, &area)?;
        {
            let device = Device::from_pixmap(&pixmap)?;
            recorded.list.run(&device, &transform, area)?;
        }
        let mut image = rgb_image(&pixmap)?;
        if dark {
            let mask = preserved_image_mask(recorded, &transform, region, area)?;
            dark::invert(&mut image, mask.as_deref());
        }
        Ok(image)
    }

    fn recording(&mut self, page_index: usize) -> Result<&mut RecordedPage> {
        let stale = self
            .recorded
            .as_ref()
            .is_none_or(|recorded| recorded.index != page_index);
        if stale {
            let list = self.load(page_index)?.to_display_list(true)?;
            let images = page_images(&list)?;
            self.recorded = Some(RecordedPage {
                index: page_index,
                list,
                images,
            });
        }
        self.recorded.as_mut().context("no page is recorded")
    }

    fn load(&self, page_index: usize) -> Result<Page> {
        Ok(self.document.load_page(i32::try_from(page_index)?)?)
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "a scale is a few thousand units at most, well inside f32's precision"
)]
fn scale_factor(scale: Scale) -> f32 {
    scale.pixels_per_point() as f32
}

fn flatten_outline(outline: &[Outline], depth: usize, headings: &mut Vec<Heading>) {
    for entry in outline {
        headings.push(Heading {
            title: entry.title.trim().to_owned(),
            depth,
            target: entry.dest.and_then(link_target),
        });
        flatten_outline(&entry.down, depth + 1, headings);
    }
}

fn link_target(destination: LinkDestination) -> Option<LinkTarget> {
    Some(LinkTarget {
        page: usize::try_from(destination.loc.page_number).ok()?,
        top: destination_top(destination.kind),
    })
}

fn quad_area(quad: &Quad, bounds: &Rect) -> PointRect {
    let points = [&quad.ul, &quad.ur, &quad.ll, &quad.lr];
    PointRect {
        x0: points.iter().map(|p| p.x).fold(f32::INFINITY, f32::min) - bounds.x0,
        y0: points.iter().map(|p| p.y).fold(f32::INFINITY, f32::min) - bounds.y0,
        x1: points.iter().map(|p| p.x).fold(f32::NEG_INFINITY, f32::max) - bounds.x0,
        y1: points.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max) - bounds.y0,
    }
}

fn page_info(page: &Page) -> Result<PageInfo> {
    let bounds = page.bounds()?;
    let links = page
        .links()?
        .filter_map(|link| {
            let target = match link.dest {
                Some(destination) => Destination::Page(link_target(destination)?),
                None => Destination::Web(WebAddress::try_from(link.uri.as_str()).ok()?),
            };
            Some(Link {
                area: PointRect {
                    x0: link.bounds.x0 - bounds.x0,
                    y0: link.bounds.y0 - bounds.y0,
                    x1: link.bounds.x1 - bounds.x0,
                    y1: link.bounds.y1 - bounds.y0,
                },
                target,
            })
        })
        .collect();
    Ok(PageInfo {
        size: PageSize {
            width: bounds.x1 - bounds.x0,
            height: bounds.y1 - bounds.y0,
        },
        links,
    })
}

fn destination_top(kind: DestinationKind) -> Option<f32> {
    match kind {
        DestinationKind::XYZ { top, .. }
        | DestinationKind::FitH { top }
        | DestinationKind::FitBH { top } => top,
        DestinationKind::FitR { top, .. } => Some(top),
        _ => None,
    }
}

fn preserved_image_mask(
    recorded: &mut RecordedPage,
    transform: &Matrix,
    region: PixelRegion,
    area: Rect,
) -> Result<Option<Vec<u8>>> {
    let mut has_preserved = false;
    let mut full_page_decisions = Vec::new();
    for image in &mut recorded.images {
        if !image.touches(transform, &area) {
            continue;
        }
        let keep = image.preserve();
        if keep {
            has_preserved = true;
        }
        if matches!(
            image.kind,
            ImageKind::Color {
                covers_page: true,
                ..
            }
        ) && let Some(bounds) = image.area
        {
            full_page_decisions.push((bounds.transform(transform), keep));
        }
    }
    if !has_preserved {
        return Ok(None);
    }
    let mut pixmap = Pixmap::new(
        &Colorspace::device_gray(),
        i32::try_from(region.x)?,
        i32::try_from(region.y)?,
        i32::try_from(region.width)?,
        i32::try_from(region.height)?,
        false,
    )?;
    pixmap.clear_with(0)?;
    {
        let page_bounds = recorded.list.bounds().transform(transform);
        let mask_device = ImageMaskDevice::new(&pixmap, page_bounds, full_page_decisions)?;
        let device = Device::from_native(mask_device)?;
        recorded.list.run(&device, transform, area)?;
    }
    gray_bytes(&pixmap).map(Some)
}

fn gray_bytes(pixmap: &Pixmap) -> Result<Vec<u8>> {
    let width = usize::try_from(pixmap.width())?;
    let height = usize::try_from(pixmap.height())?;
    let stride = usize::try_from(pixmap.stride())?;
    ensure!(
        pixmap.n() == 1,
        "unexpected mask pixmap with {} components",
        pixmap.n()
    );
    let mut pixels = Vec::with_capacity(width * height);
    for row in pixmap.samples().chunks(stride).take(height) {
        pixels.extend_from_slice(row.get(..width).unwrap_or(row));
    }
    Ok(pixels)
}

fn rgb_image(pixmap: &Pixmap) -> Result<RgbImage> {
    let width = pixmap.width();
    let height = pixmap.height();
    let stride = usize::try_from(pixmap.stride())?;
    let row_bytes = usize::try_from(width)? * 3;
    if pixmap.n() != 3 {
        bail!("unexpected pixmap with {} components", pixmap.n());
    }
    let samples = pixmap.samples();
    let mut pixels = Vec::with_capacity(row_bytes * usize::try_from(height)?);
    for row in samples.chunks(stride) {
        pixels.extend_from_slice(row.get(..row_bytes).unwrap_or(row));
    }
    RgbImage::from_raw(width, height, pixels).context("pixmap size mismatch")
}

fn is_complete(bytes: &[u8]) -> bool {
    let tail = &bytes[bytes.len().saturating_sub(TRAILER_WINDOW)..];
    tail.windows(END_OF_FILE_MARKER.len())
        .any(|window| window == END_OF_FILE_MARKER)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name)
    }

    #[test]
    fn unicode_and_multiline_matches_keep_one_navigation_stop_per_occurrence() {
        let pdf = open("search.pdf");
        assert_eq!(pdf.search(0, "CAFÉ").unwrap().len(), 1);
        assert_eq!(pdf.search(0, "naïve résumé").unwrap().len(), 1);
        assert_eq!(pdf.search(0, "needle").unwrap().len(), 2);
        let multiline = pdf.search(0, "across several").unwrap();
        assert_eq!(multiline.len(), 1);
        assert_eq!(multiline[0].areas.len(), 2);
    }

    #[test]
    fn native_text_search_finds_each_occurrence_and_ignores_case() {
        let pdf = open("three-pages.pdf");
        let hits = pdf.search(0, "THIS IS PAGE").unwrap();
        assert_eq!(hits.len(), 1);
        assert!(!hits[0].areas.is_empty());
        assert!(hits[0].areas[0].x1 > hits[0].areas[0].x0);
        assert!(pdf.search(0, "").unwrap().is_empty());
        assert!(pdf.search(0, "not present café").unwrap().is_empty());
    }

    #[test]
    fn the_outline_lists_every_heading_in_order_with_its_depth_and_page() {
        let outline = open("outline.pdf").outline();
        let summary: Vec<_> = outline
            .iter()
            .map(|heading| {
                (
                    heading.title.as_str(),
                    heading.depth,
                    heading.target.map(|target| target.page),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                ("Introduction", 0, Some(0)),
                ("Background", 1, Some(0)),
                ("Method", 0, Some(1)),
                ("Setup", 1, Some(1)),
                ("Measurements", 1, Some(1)),
                ("Results", 0, Some(2)),
            ]
        );
    }

    #[test]
    fn a_heading_lower_on_its_page_points_lower_down() {
        let outline = open("outline.pdf").outline();
        let top = |index: usize| outline[index].target.and_then(|target| target.top);
        assert!(top(4) > top(3), "{:?} {:?}", top(3), top(4));
    }

    #[test]
    fn a_pdf_without_bookmarks_has_an_empty_outline() {
        assert!(open("three-pages.pdf").outline().is_empty());
    }

    #[test]
    fn page_text_lists_lines_in_reading_order_with_each_glyph_on_the_page() {
        let pdf = open("three-pages.pdf");
        let text = pdf.text(1).unwrap();
        let lines: Vec<String> = text
            .lines
            .iter()
            .map(|line| line.glyphs.iter().map(|glyph| glyph.character).collect())
            .collect();
        assert_eq!(lines.first().map(String::as_str), Some("2 Second"));
        assert!(lines[1].starts_with("This is page two, with some math:"));
        assert_ne!(text.lines[0].block, text.lines[1].block);
        let size = pdf.pages()[1].size;
        for glyph in text.lines.iter().flat_map(|line| &line.glyphs) {
            assert!(glyph.area.x0 >= 0.0 && glyph.area.x1 <= size.width);
            assert!(glyph.area.y0 >= 0.0 && glyph.area.y1 <= size.height);
            assert!(glyph.area.x0 <= glyph.area.x1 && glyph.area.y0 < glyph.area.y1);
        }
    }

    #[test]
    fn opens_and_renders_a_vector_image_without_a_filename() {
        let mut pdf = Pdf::from_bytes(br#"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40"><rect width="80" height="40" fill="red"/></svg>"#).unwrap();
        let tile = pdf
            .render(
                0,
                Scale::from_pixels_per_point(1.0),
                PixelRegion {
                    x: 0,
                    y: 0,
                    width: 10,
                    height: 10,
                },
                false,
            )
            .unwrap();
        assert_eq!(tile.get_pixel(5, 5).0, [255, 0, 0]);
    }

    #[test]
    fn ignores_document_stylesheets_that_can_load_local_fonts() {
        let html =
            b"<html><head><style>p {display:none}</style></head><body><p>Visible</p></body></html>";
        let pdf = Pdf::from_bytes(html).unwrap();
        assert_eq!(pdf.search(0, "Visible").unwrap().len(), 1);
    }

    #[test]
    fn source_files_show_literal_tags_and_entities() {
        for name in ["sample.RS", "note.txt", "paper.tex"] {
            let pdf = Pdf::from_file_bytes(b"<b> &lt; </b>", Path::new(name)).unwrap();
            assert_eq!(pdf.search(0, "<b> &lt; </b>").unwrap().len(), 1);
        }
    }

    #[test]
    fn markdown_links_are_clickable_in_both_extensions() {
        for name in ["README.md", "notes.MARKDOWN"] {
            let pdf =
                Pdf::from_file_bytes(b"[home](https://example.org)", Path::new(name)).unwrap();
            assert!(matches!(
                pdf.pages()[0].links[0].target,
                Destination::Web(_)
            ));
        }
    }

    #[test]
    fn only_opens_a_png_once_it_has_a_readable_page() {
        let mut png = std::io::Cursor::new(Vec::new());
        RgbImage::new(32, 16)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let bytes = png.into_inner();
        assert!(Pdf::from_bytes(&bytes[..16]).is_err());
        let pdf = Pdf::from_bytes(&bytes).unwrap();
        let size = pdf.pages()[0].size;
        assert_eq!(size.width, size.height * 2.0);
    }

    #[test]
    fn a_pdf_header_alone_reports_an_incomplete_write() {
        let error = Pdf::from_bytes(b"%PDF-1.7\n").err().unwrap();
        assert_eq!(error.to_string(), "the PDF is incomplete");
    }

    #[test]
    fn text_extensions_do_not_turn_empty_or_binary_data_into_pages() {
        for bytes in [b"".as_slice(), b"hello\x00world", b"\xff"] {
            assert!(Pdf::from_file_bytes(bytes, Path::new("source.txt")).is_err());
        }
    }

    #[test]
    fn counts_pages() {
        assert_eq!(open("three-pages.pdf").pages().len(), 3);
    }

    fn open(name: &str) -> Pdf {
        Pdf::from_bytes(&fs::read(fixture(name)).unwrap()).unwrap()
    }

    #[test]
    fn reports_every_page_size_in_points() {
        let pages = open("three-pages.pdf").pages();
        assert_eq!(pages.len(), 3);
        let letter = pages[0].size;
        assert!((letter.width - 612.0).abs() < 1.0 && (letter.height - 792.0).abs() < 1.0);
    }

    #[test]
    fn renders_just_the_requested_region() {
        let region = PixelRegion {
            x: 100,
            y: 200,
            width: 120,
            height: 80,
        };
        let image = open("three-pages.pdf")
            .render(0, Scale::from_pixels_per_point(1.5), region, false)
            .unwrap();
        assert_eq!(image.dimensions(), (120, 80));
    }

    #[test]
    fn a_region_is_cut_from_the_same_render_as_the_whole_page() {
        let mut pdf = open("three-pages.pdf");
        let scale = Scale::from_pixels_per_point(1.0);
        let whole = pdf
            .render(
                0,
                scale,
                PixelRegion {
                    x: 0,
                    y: 0,
                    width: 612,
                    height: 792,
                },
                false,
            )
            .unwrap();
        let region = PixelRegion {
            x: 90,
            y: 60,
            width: 200,
            height: 100,
        };
        let part = pdf.render(0, scale, region, false).unwrap();
        let expected = image::imageops::crop_imm(&whole, 90, 60, 200, 100).to_image();
        assert_eq!(part, expected);
    }

    #[test]
    fn a_page_renders_the_same_after_another_page_was_rendered() {
        let scale = Scale::from_pixels_per_point(1.0);
        let region = PixelRegion {
            x: 50,
            y: 40,
            width: 300,
            height: 200,
        };
        let first = open("three-pages.pdf")
            .render(0, scale, region, false)
            .unwrap();
        let mut pdf = open("three-pages.pdf");
        pdf.render(1, scale, region, false).unwrap();
        let again = pdf.render(0, scale, region, false).unwrap();
        assert_eq!(again, first);
        assert_ne!(pdf.render(1, scale, region, false).unwrap(), first);
    }

    #[test]
    fn the_region_outside_the_page_is_white() {
        let region = PixelRegion {
            x: 0,
            y: 0,
            width: 10,
            height: 10,
        };
        let image = open("three-pages.pdf")
            .render(0, Scale::from_pixels_per_point(1.0), region, false)
            .unwrap();
        assert_eq!(image.get_pixel(0, 0).0, [255, 255, 255]);
    }

    fn page_of(link: &Link) -> Option<(usize, Option<f32>)> {
        match link.target {
            Destination::Page(LinkTarget { page, top }) => Some((page, top)),
            Destination::Web(_) => None,
        }
    }

    #[test]
    fn finds_an_internal_link_and_its_target_page() {
        let pages = open("linked.pdf").pages();
        let link = pages[0]
            .links
            .iter()
            .find(|link| page_of(link).is_some_and(|(page, _)| page == 2))
            .expect("a link to page three");
        assert!(link.area.x1 > link.area.x0 && link.area.y1 > link.area.y0);
        assert!(link.area.y1 < pages[0].size.height);
    }

    #[test]
    fn a_link_lands_where_its_section_starts_measured_from_the_top() {
        let pages = open("linked.pdf").pages();
        let link = pages[0]
            .links
            .iter()
            .find(|link| page_of(link).is_some_and(|(page, _)| page == 2))
            .unwrap();
        let top = page_of(link)
            .and_then(|(_, top)| top)
            .expect("the section's position");
        assert!(top > 0.0 && top < pages[2].size.height / 2.0);
    }

    #[test]
    fn finds_a_web_link_beside_an_internal_one() {
        let pages = open("web-link.pdf").pages();
        let web: Vec<&Destination> = pages[0]
            .links
            .iter()
            .map(|link| &link.target)
            .filter(|target| matches!(target, Destination::Web(_)))
            .collect();
        assert_eq!(
            web,
            [&Destination::Web(
                WebAddress::try_from("https://example.com/termleaf").unwrap()
            )]
        );
        assert!(pages[0].links.iter().any(|link| page_of(link).is_some()));
    }

    #[test]
    fn a_link_contains_the_points_inside_its_area() {
        let area = PointRect {
            x0: 10.0,
            y0: 20.0,
            x1: 50.0,
            y1: 30.0,
        };
        assert!(area.contains(12.0, 25.0));
        assert!(!area.contains(60.0, 25.0));
    }

    #[test]
    fn scale_round_trips_through_its_stored_form() {
        let scale = Scale::from_pixels_per_point(1.25);
        assert!((scale.pixels_per_point() - 1.25).abs() < 1e-9);
    }

    #[test]
    fn rejects_a_half_written_file() {
        let bytes = fs::read(fixture("three-pages.pdf")).unwrap();
        let half = &bytes[..bytes.len() / 2];
        assert!(Pdf::from_bytes(half).is_err());
    }

    #[test]
    fn rejects_an_empty_file() {
        assert!(Pdf::from_bytes(&[]).is_err());
    }

    #[test]
    fn an_image_split_across_tiles_lands_where_the_whole_page_puts_it() {
        let scale = Scale::from_pixels_per_point(1.0);
        let whole = open("image.pdf")
            .render(
                0,
                scale,
                PixelRegion {
                    x: 0,
                    y: 0,
                    width: 200,
                    height: 160,
                },
                false,
            )
            .unwrap();
        let mut tiled = open("image.pdf");
        for (x, width) in [(0, 80), (80, 120)] {
            let tile = tiled
                .render(
                    0,
                    scale,
                    PixelRegion {
                        x,
                        y: 0,
                        width,
                        height: 160,
                    },
                    false,
                )
                .unwrap();
            let expected = image::imageops::crop_imm(&whole, x, 0, width, 160).to_image();
            let worst = tile
                .as_raw()
                .iter()
                .zip(expected.as_raw())
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            assert!(worst <= 2, "tile at x {x} is off by {worst} levels");
        }
    }

    fn single_page_pdf_with_image(
        page: PixelSize,
        image: PixelSize,
        color_space: &str,
        bits_per_component: u8,
        image_data: &[u8],
        content: &str,
    ) -> Vec<u8> {
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = vec![0usize];
        let push_obj = |pdf: &mut Vec<u8>, offsets: &mut Vec<usize>, body: &[u8]| {
            offsets.push(pdf.len());
            let index = offsets.len() - 1;
            pdf.extend_from_slice(format!("{index} 0 obj\n").as_bytes());
            pdf.extend_from_slice(body);
            pdf.extend_from_slice(b"\nendobj\n");
        };
        push_obj(&mut pdf, &mut offsets, b"<< /Type /Catalog /Pages 2 0 R >>");
        push_obj(
            &mut pdf,
            &mut offsets,
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        );
        push_obj(
            &mut pdf,
            &mut offsets,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] \
                 /Resources << /XObject << /Im0 5 0 R >> >> /Contents 4 0 R >>",
                page.width, page.height
            )
            .as_bytes(),
        );
        push_obj(
            &mut pdf,
            &mut offsets,
            format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            )
            .as_bytes(),
        );
        let mut image_obj = format!(
            "<< /Type /XObject /Subtype /Image /Width {} /Height {} \
             /ColorSpace /{color_space} /BitsPerComponent {bits_per_component} /Length {} >>\nstream\n",
            image.width,
            image.height,
            image_data.len()
        )
        .into_bytes();
        image_obj.extend_from_slice(image_data);
        image_obj.extend_from_slice(b"\nendstream");
        push_obj(&mut pdf, &mut offsets, &image_obj);

        let xref = pdf.len();
        pdf.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len()).as_bytes(),
        );
        for offset in &offsets[1..] {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                offsets.len()
            )
            .as_bytes(),
        );
        pdf
    }

    #[test]
    fn dark_mode_inverts_text_and_paper_without_touching_embedded_figures() {
        let scale = Scale::from_pixels_per_point(1.0);
        let region = PixelRegion {
            x: 0,
            y: 0,
            width: 200,
            height: 160,
        };
        let light = open("image.pdf").render(0, scale, region, false).unwrap();
        let dark = open("image.pdf").render(0, scale, region, true).unwrap();
        assert_eq!(light.get_pixel(5, 5).0, [255, 255, 255]);
        assert_eq!(dark.get_pixel(5, 5).0, [crate::dark::DARK_BACKGROUND; 3]);
        assert_eq!(dark.get_pixel(80, 70).0, light.get_pixel(80, 70).0);

        let mut tiled_dark = open("image.pdf");
        for (x, width) in [(0, 80), (80, 120)] {
            let tile = tiled_dark
                .render(
                    0,
                    scale,
                    PixelRegion {
                        x,
                        y: 0,
                        width,
                        height: 160,
                    },
                    true,
                )
                .unwrap();
            let expected = image::imageops::crop_imm(&dark, x, 0, width, 160).to_image();
            let worst = tile
                .as_raw()
                .iter()
                .zip(expected.as_raw())
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            assert!(worst <= 2, "dark tile at x {x} is off by {worst} levels");
        }

        let mut text_pdf = open("three-pages.pdf");
        let text_region = PixelRegion {
            x: 0,
            y: 0,
            width: 400,
            height: 200,
        };
        let dark_text = text_pdf.render(0, scale, text_region, true).unwrap();
        assert_eq!(
            dark_text.get_pixel(5, 5).0,
            [crate::dark::DARK_BACKGROUND; 3]
        );
        assert!(
            dark_text
                .pixels()
                .any(|pixel| pixel.0[0] >= 200 && pixel.0[1] >= 200 && pixel.0[2] >= 200)
        );
    }

    #[test]
    fn dark_mode_respects_clip_paths_around_embedded_images() {
        let mut pixels = Vec::with_capacity(40 * 40 * 3);
        for _ in 0..(40 * 40) {
            pixels.extend_from_slice(&[40, 200, 60]);
        }
        let bytes = single_page_pdf_with_image(
            PixelSize {
                width: 120,
                height: 120,
            },
            PixelSize {
                width: 40,
                height: 40,
            },
            "DeviceRGB",
            8,
            &pixels,
            "q 30 30 30 60 re W n 80 0 0 80 20 20 cm /Im0 Do Q",
        );
        let mut pdf = Pdf::from_bytes(&bytes).unwrap();
        let rendered = pdf
            .render(
                0,
                Scale::from_pixels_per_point(1.0),
                PixelRegion {
                    x: 0,
                    y: 0,
                    width: 120,
                    height: 120,
                },
                true,
            )
            .unwrap();
        assert_eq!(rendered.get_pixel(45, 60).0, [40, 200, 60]);
        assert_eq!(
            rendered.get_pixel(80, 60).0,
            [crate::dark::DARK_BACKGROUND; 3]
        );
    }

    #[test]
    fn dark_mode_inverts_full_page_scans_and_bilevel_images() {
        let mut scan_pixels = vec![245u8; 40 * 40];
        for y in 15..25 {
            for x in 15..25 {
                scan_pixels[y * 40 + x] = 10;
            }
        }
        let scan_bytes = single_page_pdf_with_image(
            PixelSize {
                width: 100,
                height: 100,
            },
            PixelSize {
                width: 40,
                height: 40,
            },
            "DeviceGray",
            8,
            &scan_pixels,
            "q 100 0 0 100 0 0 cm /Im0 Do Q",
        );
        let mut scan = Pdf::from_bytes(&scan_bytes).unwrap();
        let region = PixelRegion {
            x: 0,
            y: 0,
            width: 100,
            height: 100,
        };
        let rendered = scan
            .render(0, Scale::from_pixels_per_point(1.0), region, true)
            .unwrap();
        assert!(rendered.get_pixel(5, 5).0[0] < 45);
        assert!(rendered.get_pixel(50, 50).0[0] > 200);

        let bilevel_bytes = single_page_pdf_with_image(
            PixelSize {
                width: 100,
                height: 100,
            },
            PixelSize {
                width: 16,
                height: 16,
            },
            "DeviceGray",
            1,
            &[0xff; 2 * 16],
            "q 40 0 0 40 30 30 cm /Im0 Do Q",
        );
        let mut bilevel = Pdf::from_bytes(&bilevel_bytes).unwrap();
        let rendered = bilevel
            .render(0, Scale::from_pixels_per_point(1.0), region, true)
            .unwrap();
        assert_eq!(
            rendered.get_pixel(50, 50).0,
            [crate::dark::DARK_BACKGROUND; 3]
        );
    }
}
