//! Decoding a picture's bytes, for the screen and for the clipboard.

use image::{DynamicImage, ImageDecoder as _, ImageFormat};

/// The most the decoder may allocate, the raster included: compressed byte
/// size alone does not bound raster memory.
const MAX_DECODE_BYTES: u64 = 256 * 1024 * 1024;
/// The longest side of a picture, in pixels.
const MAX_SIDE: u32 = 16_384;

/// The picture `encoded` holds, and the format it was in.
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
    DynamicImage::from_decoder(decoder)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PNG whose header promises 16,384 by 16,384 RGBA, a 1 GiB raster, and
    /// holds nothing: refused by its size, before the raster is made.
    #[test]
    fn a_raster_over_the_limit_is_refused_from_its_header() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\x40\0\0\0\x40\0\x08\x06\0\0\0".to_vec();
        png.extend_from_slice(b"\xa9\xc8\x10\x84");
        png.extend_from_slice(b"\0\0\0\0IDAT\x35\xaf\x06\x1e\0\0\0\0IEND\xae\x42\x60\x82");
        let error = decode(&png).err().expect("over the limit");
        assert_eq!(error, "decode: Memory limit exceeded");
    }
}
