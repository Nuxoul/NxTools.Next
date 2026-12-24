use super::{
    Arc, AtomicBool, INVALID, Image, ImageFormat, Loaded, TOO_LARGE, UNSUPPORTED, current, svg,
};
use image::codecs::{gif::GifDecoder, webp::WebPDecoder};
use image::{
    AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat as Format, ImageReader, Limits,
};
use std::io::Cursor;

const MAX_AXIS: u32 = 8192;
const MAX_DECODED: u64 = 64 * 1024 * 1024;
pub(super) const MAX_FRAMES: usize = 256;

pub(super) fn validate(
    bytes: Vec<u8>,
    local: bool,
    cancelled: &AtomicBool,
) -> Result<Loaded, &'static str> {
    current(cancelled)?;
    let input = Cursor::new(bytes.as_slice());
    let (format, (width, height, decoded_bytes)) = match image::guess_format(&bytes) {
        Ok(Format::Gif) => {
            let decoder = GifDecoder::new(input).map_err(decode_error)?;
            (ImageFormat::Gif, animation(decoder, cancelled)?)
        }
        Ok(Format::WebP) => {
            let mut decoder = WebPDecoder::new(input).map_err(decode_error)?;
            let size = if decoder.has_animation() {
                animation(decoder, cancelled)?
            } else {
                decoder.set_limits(limits()).map_err(decode_error)?;
                still(decoder)?
            };
            (ImageFormat::Webp, size)
        }
        Ok(format @ (Format::Png | Format::Jpeg | Format::Bmp)) => {
            let mut reader = ImageReader::with_format(input, format);
            reader.limits(limits());
            let decoder = reader.into_decoder().map_err(decode_error)?;
            let format = match format {
                Format::Png => ImageFormat::Png,
                Format::Jpeg => ImageFormat::Jpeg,
                _ => ImageFormat::Bmp,
            };
            (format, still(decoder)?)
        }
        Err(_) if local => {
            let (width, height) = svg::validate(&bytes)?;
            (
                ImageFormat::Svg,
                (width, height, u64::from(width) * u64::from(height) * 16),
            )
        }
        _ => return Err(UNSUPPORTED),
    };
    current(cancelled)?;
    let image = Arc::new(Image::from_bytes(format, bytes.clone()));
    Ok(Loaded {
        bytes: Arc::new(bytes),
        mime: format.mime_type(),
        width,
        height,
        decoded_bytes,
        image,
    })
}

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_AXIS);
    limits.max_image_height = Some(MAX_AXIS);
    limits.max_alloc = Some(MAX_DECODED);
    limits
}

pub(super) fn canvas(width: u32, height: u32) -> Result<u64, &'static str> {
    if width == 0 || height == 0 {
        return Err(INVALID);
    }
    let pixels = u64::from(width) * u64::from(height);
    if width > MAX_AXIS || height > MAX_AXIS || pixels > MAX_DECODED / 4 {
        return Err(TOO_LARGE);
    }
    Ok(pixels * 4)
}

fn still(mut decoder: impl ImageDecoder) -> Result<(u32, u32, u64), &'static str> {
    let (width, height) = decoder.dimensions();
    let decoded_bytes = canvas(width, height)?;
    if decoder.total_bytes() > MAX_DECODED {
        return Err(TOO_LARGE);
    }
    let orientation = decoder.orientation().map_err(decode_error)?;
    let mut decoded = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    decoded.apply_orientation(orientation);
    Ok((decoded.width(), decoded.height(), decoded_bytes))
}

// GPUI retains every composited GIF/WebP frame. Validate incrementally without collecting them.
fn animation<'a>(
    mut decoder: impl ImageDecoder + AnimationDecoder<'a>,
    cancelled: &AtomicBool,
) -> Result<(u32, u32, u64), &'static str> {
    let (width, height) = decoder.dimensions();
    let frame_bytes = canvas(width, height)?;
    decoder.set_limits(limits()).map_err(decode_error)?;
    let mut count = 0;
    for frame in decoder.into_frames() {
        current(cancelled)?;
        count += 1;
        if count > MAX_FRAMES || count as u64 * frame_bytes > MAX_DECODED {
            return Err(TOO_LARGE);
        }
        if frame.map_err(decode_error)?.buffer().dimensions() != (width, height) {
            return Err(INVALID);
        }
    }
    if count == 0 {
        return Err(INVALID);
    }
    Ok((width, height, frame_bytes * count as u64))
}

fn decode_error(error: image::ImageError) -> &'static str {
    match error {
        image::ImageError::Limits(_) => TOO_LARGE,
        _ => INVALID,
    }
}
