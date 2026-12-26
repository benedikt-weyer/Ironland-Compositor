//! Desktop background image.
//!
//! The source image is decoded once at startup. Per output it's scaled and
//! center-cropped to fill the output exactly ("cover" fit, like every other
//! desktop's wallpaper setting), producing a [`MemoryRenderBuffer`] that's
//! cached per size, so outputs of different sizes don't evict each other's.

use smithay::{
    backend::{allocator::Fourcc, renderer::element::memory::MemoryRenderBuffer},
    utils::{Logical, Size, Transform},
};
use tracing::warn;

/// Shipped as the wallpaper whenever no `wallpaper` path is configured, or
/// the configured one fails to load.
static DEFAULT_WALLPAPER: &[u8] = include_bytes!("../../resources/wallpaper.webp");

/// How many sizes each cache keeps. Must be at least the number of
/// differently sized outputs, or they rebuild their buffers every frame.
const MAX_CACHED: usize = 8;

/// Buffers by key, least recently used first, at most [`MAX_CACHED`].
#[derive(Debug)]
struct BufferCache<K>(Vec<(K, MemoryRenderBuffer)>);

impl<K: PartialEq> BufferCache<K> {
    fn get_or_build(
        &mut self,
        key: K,
        build: impl FnOnce() -> MemoryRenderBuffer,
    ) -> &MemoryRenderBuffer {
        let entry = match self.0.iter().position(|(cached, _)| *cached == key) {
            Some(index) => self.0.remove(index),
            None => {
                if self.0.len() >= MAX_CACHED {
                    self.0.remove(0);
                }
                (key, build())
            }
        };
        self.0.push(entry);
        &self.0.last().expect("just pushed above").1
    }
}

#[derive(Debug)]
pub struct Wallpaper {
    image: image::RgbaImage,
    cache: BufferCache<Size<i32, Logical>>,
    blur_cache: BufferCache<(Size<i32, Logical>, u32)>,
}

impl Wallpaper {
    /// Loads the wallpaper from `path` if given and decodable, falling back
    /// to the built-in default image otherwise (a missing/invalid path is
    /// logged and ignored rather than treated as fatal, matching how the
    /// rest of `config` handles bad settings).
    pub fn load(path: Option<&str>) -> Wallpaper {
        let image = path
            .and_then(|path| match image::open(path) {
                Ok(image) => Some(image.to_rgba8()),
                Err(err) => {
                    warn!(path, %err, "Failed to load configured wallpaper, using default");
                    None
                }
            })
            .unwrap_or_else(default_image);
        Wallpaper {
            image,
            cache: BufferCache(Vec::new()),
            blur_cache: BufferCache(Vec::new()),
        }
    }

    /// The buffer to render for an output of logical `size`, built on the
    /// first call for that size.
    pub fn buffer_for(&mut self, size: Size<i32, Logical>) -> &MemoryRenderBuffer {
        let image = &self.image;
        self.cache.get_or_build(size, || rasterize(image, size))
    }

    /// A Gaussian-blurred copy of the output-sized wallpaper. This is cached
    /// independently because it is only needed when backdrop blur is enabled.
    pub fn blurred_buffer_for(
        &mut self,
        size: Size<i32, Logical>,
        radius: u32,
    ) -> &MemoryRenderBuffer {
        let radius = radius.clamp(1, 50);
        let image = &self.image;
        self.blur_cache.get_or_build((size, radius), || {
            let rasterized = rasterize_image(image, size);
            buffer_from_image(&image::imageops::blur(&rasterized, radius as f32))
        })
    }
}

fn default_image() -> image::RgbaImage {
    image::load_from_memory(DEFAULT_WALLPAPER)
        .expect("built-in default wallpaper is a valid image")
        .to_rgba8()
}

/// Scales `image` up just enough to cover a `size`-sized output, then crops
/// the centered `size`-sized window out of it.
fn rasterize(image: &image::RgbaImage, size: Size<i32, Logical>) -> MemoryRenderBuffer {
    buffer_from_image(&rasterize_image(image, size))
}

fn rasterize_image(image: &image::RgbaImage, size: Size<i32, Logical>) -> image::RgbaImage {
    let target_w = size.w.max(1) as u32;
    let target_h = size.h.max(1) as u32;

    let (src_w, src_h) = image.dimensions();
    let scale = f64::max(target_w as f64 / src_w as f64, target_h as f64 / src_h as f64);
    let scaled_w = ((src_w as f64 * scale).round() as u32).max(target_w);
    let scaled_h = ((src_h as f64 * scale).round() as u32).max(target_h);

    let scaled = image::imageops::resize(image, scaled_w, scaled_h, image::imageops::FilterType::Triangle);

    let crop_x = (scaled_w - target_w) / 2;
    let crop_y = (scaled_h - target_h) / 2;
    image::imageops::crop_imm(&scaled, crop_x, crop_y, target_w, target_h).to_image()
}

fn buffer_from_image(image: &image::RgbaImage) -> MemoryRenderBuffer {
    MemoryRenderBuffer::from_slice(
        image,
        Fourcc::Abgr8888,
        (image.width() as i32, image.height() as i32),
        1,
        Transform::Normal,
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_wallpaper_decodes() {
        let image = default_image();
        assert!(image.width() > 0 && image.height() > 0);
    }

    fn empty_buffer() -> MemoryRenderBuffer {
        buffer_from_image(&image::RgbaImage::new(1, 1))
    }

    #[test]
    fn buffer_for_handles_a_range_of_output_sizes_and_aspect_ratios() {
        let mut wallpaper = Wallpaper::load(None);

        for size in [Size::from((1920, 1080)), Size::from((800, 600)), Size::from((3440, 1440))] {
            wallpaper.buffer_for(size);
            assert_eq!(wallpaper.cache.0.last().map(|(cached, _)| *cached), Some(size));
        }
    }

    #[test]
    fn alternating_keys_are_built_once_each() {
        let mut cache = BufferCache(Vec::new());
        let mut builds = 0;

        // Two differently sized outputs rendering in turn.
        for _ in 0..10 {
            for key in [1, 2] {
                cache.get_or_build(key, || {
                    builds += 1;
                    empty_buffer()
                });
            }
        }
        assert_eq!(builds, 2);
    }

    #[test]
    fn cache_evicts_the_least_recently_used_key() {
        let mut cache = BufferCache(Vec::new());
        for key in 0..MAX_CACHED {
            cache.get_or_build(key, empty_buffer);
        }
        cache.get_or_build(0, || panic!("0 is still cached"));
        cache.get_or_build(MAX_CACHED, empty_buffer);

        assert_eq!(cache.0.len(), MAX_CACHED);
        assert!(cache.0.iter().any(|(key, _)| *key == 0));
        assert!(!cache.0.iter().any(|(key, _)| *key == 1));
    }

    #[test]
    fn unloadable_path_falls_back_to_default() {
        let wallpaper = Wallpaper::load(Some("/nonexistent/path/to/wallpaper.png"));
        assert!(wallpaper.image.width() > 0);
    }

    #[test]
    fn blurred_buffer_is_cached_by_size_and_radius() {
        let mut wallpaper = Wallpaper::load(None);
        let size = Size::from((320, 200));
        for radius in [8, 16, 8, 16] {
            wallpaper.blurred_buffer_for(size, radius);
        }
        let keys: Vec<_> = wallpaper.blur_cache.0.iter().map(|(key, _)| *key).collect();
        assert_eq!(keys, [(size, 8), (size, 16)]);
    }
}
