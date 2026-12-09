//! Decoded media images behind one memory budget (gpui-ce.md §5.2, §9 items 7 and 8).
//!
//! gpui animates GIF and WebP but shows only the first frame of an APNG, and LINE's animated
//! stickers are APNG. Media images (photos, video thumbnails, stickers) therefore go through
//! [`DecodedImages`], a gpui `ImageCache` that decodes files on the background executor: every
//! frame of an APNG, GIF or animated WebP, one frame of anything else, as BGRA.
//!
//! Decoded frames are large (a 240 × 240 sticker of 12 frames takes 2.7 MB), so the cache keeps
//! about [`BUDGET`] bytes. When a decode finishes, the images drawn least recently go first and
//! their textures leave the windows' sprite atlases; an image drawn within the last [`IN_USE`]
//! is on screen and stays. A `list` lays out only the rows in view, so the animations of the
//! others pause and stop touching their images. An animated `img` needs an `.id()`: its frame
//! index lives in element state.

use std::{
    borrow::Borrow,
    collections::{HashMap, HashSet},
    hash::Hash,
    io::Cursor,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    App, AppContext as _, Context, Entity, EntityId, Global, ImageCache, ImageCacheError, Pixels,
    RenderImage, Resource, Size, Task, WeakEntity, Window, px, size,
};
use image::{
    AnimationDecoder as _, DynamicImage, Frame, Frames, ImageDecoder as _, ImageFormat,
    ImageReader, Rgba,
    codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder},
};
use tracing::debug;

/// Decoded bytes the cache keeps when nothing on screen needs more.
pub const BUDGET: usize = 64 << 20;

/// An image drawn this recently is on screen and is not evicted.
pub const IN_USE: Duration = Duration::from_secs(1);

/// Makes glibc serve decoded frames from `mmap`, so an evicted image goes back to the OS.
///
/// glibc raises its mmap threshold (up to 32 MiB) each time an mmapped block is freed, after
/// which frames come from the heap and freed ones stay in the process: RSS crept up by about
/// 12 MB per pass through the demo's sticker room while the decoded bytes stayed at
/// [`BUDGET`]. Setting the threshold fixes it at glibc's default of 128 KiB (a 240 × 240
/// frame is 225 KiB). Call before other threads start.
pub fn return_freed_frames() {
    #[cfg(target_env = "gnu")]
    // SAFETY: mallopt(3) only changes an allocator parameter; M_MMAP_THRESHOLD takes a byte
    // count, and no other thread allocates yet.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024);
    }
}

/// The app-wide [`DecodedImages`].
struct GlobalImages(Entity<DecodedImages>);

impl Global for GlobalImages {}

/// Creates the app-wide [`DecodedImages`].
pub fn init(cx: &mut App) {
    let images = cx.new(|cx| DecodedImages {
        this: cx.weak_entity(),
        entries: HashMap::new(),
        lru: Lru::default(),
    });
    cx.set_global(GlobalImages(images));
}

/// The app-wide [`DecodedImages`], for `img(path).image_cache(&cache(cx))`.
pub fn cache(cx: &App) -> Entity<DecodedImages> {
    cx.global::<GlobalImages>().0.clone()
}

enum Entry {
    /// On the background executor; the views to notify when it is done.
    Decoding {
        views: HashSet<EntityId>,
        _task: Task<()>,
    },
    Done(Result<Arc<RenderImage>, ImageCacheError>),
}

/// Decoded media images, least recently drawn evicted first.
pub struct DecodedImages {
    this: WeakEntity<Self>,
    entries: HashMap<Arc<Path>, Entry>,
    lru: Lru<Arc<Path>>,
}

impl DecodedImages {
    /// The natural size of the image of `path`, once it is decoded.
    pub fn size(&self, path: &Path) -> Option<Size<Pixels>> {
        match self.entries.get(path)? {
            Entry::Done(Ok(image)) => {
                let natural = image.size(0);
                Some(size(
                    px(natural.width.0 as f32),
                    px(natural.height.0 as f32),
                ))
            }
            _ => None,
        }
    }

    fn decoded(
        &mut self,
        path: Arc<Path>,
        frames: Result<Vec<Frame>, ImageCacheError>,
        cx: &mut Context<Self>,
    ) {
        let Some(Entry::Decoding { views, .. }) = self.entries.remove(&path) else {
            return;
        };
        let now = Instant::now();
        let result = frames.map(|frames| {
            let bytes = frames.iter().map(|f| f.buffer().as_raw().len()).sum();
            self.lru.insert(path.clone(), bytes, now);
            Arc::new(RenderImage::new(frames))
        });
        if let Err(error) = &result {
            debug!("media image not decoded: {error}");
        }
        self.entries.insert(path, Entry::Done(result));
        for evicted in self.lru.evict(BUDGET, IN_USE, now) {
            if let Some(Entry::Done(Ok(image))) = self.entries.remove(&evicted) {
                cx.drop_image(image, None);
            }
        }
        for view in views {
            (**cx).notify(view);
        }
    }
}

impl ImageCache for DecodedImages {
    fn load(
        &mut self,
        resource: &Resource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        let Resource::Path(path) = resource else {
            return Some(Err(ImageCacheError::Asset(
                "media images are files in the daemon's cache".into(),
            )));
        };
        match self.entries.get_mut(path) {
            Some(Entry::Done(result)) => {
                if result.is_ok() {
                    self.lru.touch(path, Instant::now());
                }
                return Some(result.clone());
            }
            Some(Entry::Decoding { views, .. }) => {
                views.insert(window.current_view());
                return None;
            }
            None => {}
        }
        let decode = cx.background_executor().spawn({
            let path = path.clone();
            async move { decode_file(&path) }
        });
        let (this, key) = (self.this.clone(), path.clone());
        let task = cx.spawn(async move |cx| {
            let frames = decode.await;
            let _ = this.update(cx, |this, cx| this.decoded(key, frames, cx));
        });
        self.entries.insert(
            path.clone(),
            Entry::Decoding {
                views: HashSet::from([window.current_view()]),
                _task: task,
            },
        );
        None
    }
}

/// Decodes the image file at `path` into BGRA frames, as gpui draws them.
pub fn decode_file(path: &Path) -> Result<Vec<Frame>, ImageCacheError> {
    let bytes = std::fs::read(path)?;
    let mut frames = decode(&bytes)?;
    for frame in &mut frames {
        for pixel in frame.buffer_mut().as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
    }
    Ok(frames)
}

/// RGBA frames: every frame of an APNG, GIF or animated WebP, else one frame with the EXIF
/// orientation applied.
fn decode(bytes: &[u8]) -> image::ImageResult<Vec<Frame>> {
    let animation: Option<Frames> = match image::guess_format(bytes)? {
        ImageFormat::Png => {
            let decoder = PngDecoder::new(Cursor::new(bytes))?;
            if decoder.is_apng()? {
                Some(decoder.apng()?.into_frames())
            } else {
                None
            }
        }
        ImageFormat::Gif => Some(GifDecoder::new(Cursor::new(bytes))?.into_frames()),
        ImageFormat::WebP => {
            let mut decoder = WebPDecoder::new(Cursor::new(bytes))?;
            if decoder.has_animation() {
                decoder.set_background_color(Rgba([0, 0, 0, 0]))?;
                Some(decoder.into_frames())
            } else {
                None
            }
        }
        _ => None,
    };
    if let Some(animation) = animation {
        let frames = animation.collect_frames()?;
        if !frames.is_empty() {
            return Ok(frames);
        }
    }
    let mut decoder = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()?
        .into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(vec![Frame::new(image.into_rgba8())])
}

/// Sizes and last uses of cached values, to keep them within a byte budget.
struct Lru<K> {
    entries: HashMap<K, (usize, Instant)>,
    bytes: usize,
}

impl<K> Default for Lru<K> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            bytes: 0,
        }
    }
}

impl<K: Eq + Hash + Clone> Lru<K> {
    fn insert(&mut self, key: K, bytes: usize, now: Instant) {
        if let Some((old, _)) = self.entries.insert(key, (bytes, now)) {
            self.bytes -= old;
        }
        self.bytes += bytes;
    }

    fn touch<Q: Eq + Hash + ?Sized>(&mut self, key: &Q, now: Instant)
    where
        K: Borrow<Q>,
    {
        if let Some((_, used)) = self.entries.get_mut(key) {
            *used = now;
        }
    }

    /// Removes the least recently used values until at most `budget` bytes are left, except
    /// those used within `in_use` before `now`; returns the removed keys.
    fn evict(&mut self, budget: usize, in_use: Duration, now: Instant) -> Vec<K> {
        if self.bytes <= budget {
            return Vec::new();
        }
        let mut idle: Vec<(Instant, K)> = self
            .entries
            .iter()
            .filter(|(_, (_, used))| now.saturating_duration_since(*used) >= in_use)
            .map(|(key, (_, used))| (*used, key.clone()))
            .collect();
        idle.sort_unstable_by_key(|(used, _)| *used);
        let mut evicted = Vec::new();
        for (_, key) in idle {
            if self.bytes <= budget {
                break;
            }
            if let Some((bytes, _)) = self.entries.remove(&key) {
                self.bytes -= bytes;
                evicted.push(key);
            }
        }
        evicted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An RGBA APNG of `frames` frames of 2 × 2 pixels, frame `k` filled with `[k, 20, 30, 255]`.
    fn apng(frames: u8) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, 2, 2);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_animated(u32::from(frames), 0).unwrap();
        encoder.set_frame_delay(1, 10).unwrap();
        let mut writer = encoder.write_header().unwrap();
        for k in 0..frames {
            writer
                .write_image_data(&[k, 20, 30, 255].repeat(4))
                .unwrap();
        }
        writer.finish().unwrap();
        out
    }

    /// Every frame of an animated PNG, in BGRA and with its delay; a still PNG is one frame.
    #[test]
    fn decodes_every_apng_frame_as_bgra() {
        let dir = tempfile::tempdir().unwrap();
        let animated = dir.path().join("sticker.png");
        std::fs::write(&animated, apng(3)).unwrap();
        let frames = decode_file(&animated).unwrap();
        assert_eq!(frames.len(), 3);
        for (k, frame) in frames.iter().enumerate() {
            assert_eq!(&frame.buffer().as_raw()[..4], &[30, 20, k as u8, 255]);
            assert_eq!(Duration::from(frame.delay()), Duration::from_millis(100));
        }

        let still = dir.path().join("still.png");
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
        encoder.set_color(png::ColorType::Rgba);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[1, 2, 3, 4]).unwrap();
        writer.finish().unwrap();
        std::fs::write(&still, bytes).unwrap();
        let frames = decode_file(&still).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].buffer().as_raw(), &[3, 2, 1, 4]);

        let broken = dir.path().join("broken.png");
        std::fs::write(&broken, b"\x89PNG\r\n\x1a\nnot really").unwrap();
        assert!(decode_file(&broken).is_err());
    }

    /// Over budget, the least recently used values go first, and values in use stay even
    /// when that leaves the cache over budget.
    #[test]
    fn keeps_decoded_bytes_within_the_budget() {
        let start = Instant::now();
        let at = |secs: u64| start + Duration::from_secs(secs);
        let mut lru = Lru::default();
        lru.insert("a", 40, at(0));
        lru.insert("b", 40, at(1));
        lru.insert("c", 40, at(2));
        lru.touch("a", at(3));
        assert_eq!(lru.evict(100, IN_USE, at(10)), ["b"]);
        assert_eq!(lru.bytes, 80);
        assert!(lru.evict(100, IN_USE, at(10)).is_empty());

        // A sticker-heavy chat scrolled past: everything off screen goes, the two images in
        // view stay although they alone exceed the budget.
        for k in 0..50u64 {
            lru.insert(format!("{k}").leak(), 40, at(20 + k));
        }
        lru.touch("48", at(69));
        let evicted = lru.evict(60, IN_USE, at(69));
        assert_eq!(evicted.len(), 50);
        assert_eq!(lru.bytes, 80);
        assert!(lru.entries.contains_key("48") && lru.entries.contains_key("49"));
    }
}
