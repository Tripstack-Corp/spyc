//! Decoding a picture's bytes, for the screen and for the clipboard, the right
//! way up.

use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder as _, ImageFormat};

/// The most the decoder may allocate, the raster included: compressed byte
/// size alone does not bound raster memory. A quarter turn needs a second
/// raster of the same size for a moment.
const MAX_DECODE_BYTES: u64 = 256 * 1024 * 1024;
/// The longest side of a picture, in pixels.
const MAX_SIDE: u32 = 16_384;

/// The picture `encoded` holds, turned as its EXIF orientation says, and the
/// format it was in.
pub fn decode(encoded: &[u8]) -> Result<(DynamicImage, ImageFormat), String> {
    let format =
        image::guess_format(encoded).map_err(|_| "not a recognized image format".to_string())?;
    decode_within_limits(encoded, format)
        .map(|picture| (picture, format))
        .map_err(|e| format!("decode: {e}"))
}

fn decode_within_limits(encoded: &[u8], format: ImageFormat) -> image::ImageResult<DynamicImage> {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(encoded), format);
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder()?;
    // `ImageReader::decode` counts the raster against the limit; a decoder
    // asked for by itself doesn't.
    limits.reserve(decoder.total_bytes())?;
    decoder.set_limits(limits)?;
    // A picture whose tag can't be read is still worth showing as it is stored.
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(orientation);
    Ok(picture)
}

/// Whether `encoded` goes on to where its picture ends, as far as its format
/// says it outside the picture's own data. The decoders fill in what a JPEG
/// lacks rather than fail.
pub fn is_whole(encoded: &[u8]) -> bool {
    if encoded.starts_with(b"\xff\xd8") {
        return jpeg_ends(encoded);
    }
    if let Some((head, _)) = encoded.split_first_chunk::<8>()
        && let [b'R', b'I', b'F', b'F', size @ ..] = head
    {
        let whole = u64::from(u32::from_le_bytes(*size)) + 8;
        return encoded.len() as u64 >= whole;
    }
    true
}

/// Whether a JPEG has its end marker. One in a thumbnail, which a segment
/// holds, isn't it.
fn jpeg_ends(jpeg: &[u8]) -> bool {
    const END: u8 = 0xd9;
    let mut at = 2;
    while let Some(rest) = jpeg.get(at..) {
        // In the picture's data 0xff is followed by 0 or by a restart marker.
        let marker = |two: &[u8]| two[0] == 0xff && !matches!(two[1], 0 | 0xff | 0xd0..=0xd7);
        let Some(found) = rest.windows(2).position(marker) else {
            return false;
        };
        if rest[found + 1] == END {
            return true;
        }
        let Some(&[high, low]) = rest.get(found + 2..found + 4) else {
            return false;
        };
        at += found + 2 + usize::from(u16::from_be_bytes([high, low]));
    }
    false
}

/// Made-up pictures with an EXIF orientation, for the tests of what shows and
/// copies them.
#[cfg(test)]
pub mod test_pictures {
    use image::{ImageEncoder, Rgb, RgbImage};

    /// The right way up: 48 by 32, its quarters red and green over blue and
    /// white.
    pub const UPRIGHT: (u32, u32) = (48, 32);
    pub const QUARTERS: [[u8; 3]; 4] = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255; 3]];

    /// The upright picture as a camera stores it for each EXIF `orientation`.
    /// The tag names the sides the first stored row and column show.
    pub fn stored(orientation: u16) -> RgbImage {
        let (w, h) = UPRIGHT;
        let sideways = (5..=8).contains(&orientation);
        let (cols, rows) = if sideways { (h, w) } else { (w, h) };
        RgbImage::from_fn(cols, rows, |col, row| {
            let (x, y) = match orientation {
                2 => (w - 1 - col, row),         // top, right
                3 => (w - 1 - col, h - 1 - row), // bottom, right
                4 => (col, h - 1 - row),         // bottom, left
                5 => (row, col),                 // left, top
                6 => (w - 1 - row, col),         // right, top
                7 => (w - 1 - row, h - 1 - col), // right, bottom
                8 => (row, h - 1 - col),         // left, bottom
                _ => (col, row),                 // top, left
            };
            Rgb(QUARTERS[(usize::from(y >= h / 2)) * 2 + usize::from(x >= w / 2)])
        })
    }

    /// An EXIF block whose one entry is this orientation.
    pub fn exif(orientation: u16) -> Vec<u8> {
        let mut block = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0".to_vec();
        block.extend_from_slice(&orientation.to_le_bytes());
        block.extend_from_slice(&[0; 6]);
        block
    }

    /// `stored(orientation)` as `encoder` writes it, with `exif` beside it.
    fn encoded<E: ImageEncoder>(mut encoder: E, orientation: u16, exif: Vec<u8>) {
        encoder.set_exif_metadata(exif).expect("a format with EXIF");
        stored(orientation).write_with_encoder(encoder).unwrap();
    }

    pub fn jpeg(orientation: u16, exif: Vec<u8>) -> Vec<u8> {
        let mut out = Vec::new();
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 95);
        encoded(encoder, orientation, exif);
        out
    }

    pub fn png(orientation: u16) -> Vec<u8> {
        let mut out = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new(&mut out);
        encoded(encoder, orientation, exif(orientation));
        out
    }

    pub fn webp(orientation: u16) -> Vec<u8> {
        let mut out = Vec::new();
        let encoder = image::codecs::webp::WebPEncoder::new_lossless(&mut out);
        encoded(encoder, orientation, exif(orientation));
        out
    }

    /// The colour in the middle of each quarter of `picture`, rounded to full
    /// or none, as JPEG shifts it a little.
    pub fn quarters(picture: &RgbImage) -> [[u8; 3]; 4] {
        let (w, h) = picture.dimensions();
        [(1, 1), (3, 1), (1, 3), (3, 3)].map(|(x, y)| {
            let Rgb(colour) = picture.get_pixel(w * x / 4, h * y / 4);
            colour.map(|part| if part > 127 { 255 } else { 0 })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::test_pictures::{QUARTERS, UPRIGHT, exif, jpeg, png, quarters, stored, webp};
    use super::*;

    /// #2484: a photo is stored as the sensor read it, with a tag for how the
    /// camera was held. Each of the tag's eight values comes out upright.
    #[test]
    fn a_photo_comes_out_the_right_way_up_whatever_its_orientation() {
        for orientation in 1..=8 {
            let (picture, format) = decode(&jpeg(orientation, exif(orientation))).unwrap();
            let picture = picture.to_rgb8();
            assert_eq!(format, ImageFormat::Jpeg);
            assert_eq!(picture.dimensions(), UPRIGHT, "orientation {orientation}");
            assert_eq!(quarters(&picture), QUARTERS, "orientation {orientation}");
        }
    }

    /// PNG and WebP files carry the same tag.
    #[test]
    fn a_png_and_a_webp_are_turned_by_their_tag_too() {
        for encoded in [png(6), webp(6)] {
            let (picture, format) = decode(&encoded).unwrap();
            let picture = picture.to_rgb8();
            assert_eq!(picture.dimensions(), UPRIGHT, "{format:?}");
            assert_eq!(quarters(&picture), QUARTERS, "{format:?}");
        }
    }

    /// A tag that means nothing, or a block cut short, leaves the picture as
    /// it is stored.
    #[test]
    fn a_broken_orientation_shows_the_picture_as_it_is_stored() {
        let mut cut = exif(6);
        cut.truncate(12);
        for broken in [exif(0), exif(9), exif(0x0601), cut, b"nonsense".to_vec()] {
            let (picture, _) = decode(&jpeg(6, broken.clone())).unwrap();
            let picture = picture.to_rgb8();
            assert_eq!(picture.dimensions(), stored(6).dimensions(), "{broken:?}");
            assert_eq!(quarters(&picture), quarters(&stored(6)), "{broken:?}");
        }
    }

    /// A WebP has its tag after the picture. One cut short there still has all
    /// of its picture, and shows it as it is stored.
    #[test]
    fn a_webp_cut_short_in_its_tag_is_still_shown() {
        let whole = webp(6);
        let (picture, _) = decode(&whole[..whole.len() - 10]).unwrap();
        let picture = picture.to_rgb8();
        assert_eq!(picture.dimensions(), stored(6).dimensions());
        assert_eq!(quarters(&picture), quarters(&stored(6)));
    }

    /// A JPEG or WebP cut anywhere in its picture is told from a whole one, and
    /// the end of a thumbnail in it from its own.
    #[test]
    fn a_picture_cut_short_is_told_from_a_whole_one() {
        let mut thumbnail = exif(1);
        thumbnail.extend_from_slice(&jpeg(1, exif(1)));
        let photo = jpeg(1, thumbnail);
        let mut more = photo.clone();
        more.extend_from_slice(b"what a phone puts after it");
        for whole in [&photo, &more, &webp(1), &png(1)] {
            assert!(is_whole(whole));
        }
        for cut in 2..photo.len() {
            assert!(!is_whole(&photo[..cut]), "a JPEG's first {cut} bytes");
        }
        let web = webp(1);
        for cut in 8..web.len() {
            assert!(!is_whole(&web[..cut]), "a WebP's first {cut} bytes");
        }
    }

    /// A side longer than the limit is refused, however few pixels there are.
    #[test]
    fn a_side_over_the_limit_is_refused() {
        for (w, h) in [(MAX_SIDE + 1, 1), (1, MAX_SIDE + 1), (MAX_SIDE, 1)] {
            let mut png = Vec::new();
            image::RgbImage::new(w, h)
                .write_with_encoder(image::codecs::png::PngEncoder::new(&mut png))
                .unwrap();
            let shown = decode(&png).is_ok();
            assert_eq!(shown, w.max(h) == MAX_SIDE, "{w} by {h}");
        }
    }

    /// A PNG whose header promises 16,384 by 16,384 RGBA, a 1 GiB raster, and
    /// holds nothing: refused by its size, before the raster is made.
    #[test]
    fn a_raster_over_the_limit_is_refused_from_its_header() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\x40\0\0\0\x40\0\x08\x06\0\0\0".to_vec();
        png.extend_from_slice(b"\xa9\xc8\x10\x84");
        png.extend_from_slice(b"\0\0\0\0IDAT\x35\xaf\x06\x1e\0\0\0\0IEND\xae\x42\x60\x82");
        let error = decode(&png).expect_err("over the limit");
        assert_eq!(error, "decode: Memory limit exceeded");
    }
}
