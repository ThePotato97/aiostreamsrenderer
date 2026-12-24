use super::copies::Copies;
use crate::trace::section;
use fast_image_resize::{FilterType, ResizeAlg, ResizeOptions, Resizer};
use image::{DynamicImage, RgbaImage};
use paint::{Blur, Pixels};
use std::path::Path;
use zune_core::bytestream::ZCursor;
use zune_core::colorspace::ColorSpace;
use zune_core::options::{DecoderOptions, JpegScale};
use zune_jpeg::JpegDecoder;

/// A picture at about the size it is drawn at. Copies of much larger ones are kept beside them.
pub fn decode(
    path: &Path,
    (width, height): (u32, u32),
    blur: Blur,
    copies: &Copies,
) -> Option<Pixels> {
    // In steps, as one growing into focus asks for every size on the way.
    let wanted = width.next_multiple_of(64).max(64);
    let height = (height as u64 * wanted as u64 / width.max(1) as u64).max(1) as u32;
    let copy = path.with_added_extension(wanted.to_string());
    let open = |path: &Path| open_at_least(&std::fs::read(path).ok()?, (wanted, height));
    let Opened {
        mut picture,
        whole,
        mut opaque,
    } = section(c"read picture", || open(&copy).or_else(|| open(path)))?;
    if picture.width() as f32 > wanted as f32 * 1.2 {
        picture = section(c"shrink", || shrink(&picture, (wanted, height), opaque));
    }
    if whole > wanted * 3 / 2 {
        copies.keep(copy, &picture, opaque);
    }
    if blur.is_blurred() {
        // A blurred picture has no detail to lose, and a small one blurs in no time.
        let less = (blur.sigma / 2.0).max(1.0);
        let size = [wanted, height].map(|v| ((v as f32 / less) as u32).max(1));
        picture = shrink(&picture, size.into(), opaque);
        if blur.room != [0.0; 2] {
            picture = with_room(&picture, blur.room);
            opaque = false;
        }
        picture = picture.fast_blur(blur.sigma / less);
    }
    let opaque = opaque || !picture.color().has_alpha();
    let mut rgba = picture.into_rgba8();
    let opaque = opaque || premultiply(&mut rgba);
    Some(Pixels {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
        opaque,
        wash: false,
    })
}

/// Re-encoded no larger than just covers `screen`, where that makes the file smaller.
pub fn fit(file: &[u8], screen: (u32, u32)) -> Option<Vec<u8>> {
    let (width, height) = super::size_of_file(file)?;
    let scale = (screen.0 as f32 / width as f32)
        .max(screen.1 as f32 / height as f32)
        .min(1.0);
    let size = (
        (width as f32 * scale).ceil() as u32,
        (height as f32 * scale).ceil() as u32,
    );
    let Opened {
        mut picture,
        opaque,
        ..
    } = open_at_least(file, size)?;
    if picture.width() > size.0 {
        picture = shrink(&picture, size, opaque);
    }
    let smaller = super::copies::encode(picture, opaque)?;
    (smaller.len() < file.len()).then_some(smaller)
}

struct Opened {
    picture: DynamicImage,
    /// Its whole width.
    whole: u32,
    /// JPEGs come out with an alpha channel, as what is drawn needs one.
    opaque: bool,
}

fn open_at_least(file: &[u8], size: (u32, u32)) -> Option<Opened> {
    jpeg_at_least(file, size).or_else(|| {
        let picture = image::load_from_memory(file).ok()?;
        let whole = picture.width();
        Some(Opened {
            picture,
            whole,
            opaque: false,
        })
    })
}

/// At the smallest of its eighths that is still at least `size`.
fn jpeg_at_least(file: &[u8], (width, height): (u32, u32)) -> Option<Opened> {
    if !file.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let options = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGBA)
        .set_max_width(1 << 15)
        .set_max_height(1 << 15);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(file), options);
    decoder.decode_headers().ok()?;
    let (whole, _) = decoder.dimensions()?;
    let scale = [
        JpegScale::Eighth,
        JpegScale::Quarter,
        JpegScale::ThreeEighths,
        JpegScale::Half,
        JpegScale::FiveEighths,
        JpegScale::ThreeQuarters,
        JpegScale::SevenEighths,
    ]
    .into_iter()
    .find(|&scale| {
        decoder
            .scaled_dimensions(scale)
            .is_some_and(|(w, h)| w as u32 >= width && h as u32 >= height)
    });
    decoder.set_options(options.jpeg_set_scale(scale));
    let pixels = decoder.decode().ok()?;
    let (w, h) = decoder.output_dimensions()?;
    let picture = RgbaImage::from_raw(w as u32, h as u32, pixels)?;
    Some(Opened {
        picture: DynamicImage::ImageRgba8(picture),
        whole: whole as u32,
        opaque: true,
    })
}

fn with_room(picture: &DynamicImage, room: [f32; 2]) -> DynamicImage {
    let (width, height) = (picture.width(), picture.height());
    let [x, y] = [(width, room[0]), (height, room[1])]
        .map(|(side, share)| (side as f32 * share).round() as u32);
    let mut roomy = RgbaImage::new(width + 2 * x, height + 2 * y);
    image::imageops::replace(&mut roomy, &picture.to_rgba8(), x as i64, y as i64);
    DynamicImage::ImageRgba8(roomy)
}

fn shrink(picture: &DynamicImage, (width, height): (u32, u32), opaque: bool) -> DynamicImage {
    let mut small = DynamicImage::new(width, height, picture.color());
    let how = ResizeOptions::new()
        .resize_alg(ResizeAlg::Convolution(FilterType::Hamming))
        .use_alpha(!opaque);
    match Resizer::new().resize(picture, &mut small, &how) {
        Ok(()) => small,
        Err(_) => picture.thumbnail_exact(width, height),
    }
}

/// Says whether nothing in it was see-through.
fn premultiply(picture: &mut RgbaImage) -> bool {
    let mut is_opaque = true;
    for p in picture.pixels_mut() {
        let a = p[3] as u32;
        if a != 255 {
            is_opaque = false;
            for c in &mut p.0[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
        }
    }
    is_opaque
}
