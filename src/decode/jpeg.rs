use super::{
    Error, Picture, Pixels, Result, broken,
    colour::{Samples, Space, Values, matters},
    room_for,
};
use zune_jpeg::{
    JpegDecoder,
    zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
};

pub fn read(data: &[u8]) -> Result<Picture> {
    let options = DecoderOptions::new_fast()
        .set_strict_mode(false)
        .set_max_width(65_535)
        .set_max_height(65_535);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(data), options);
    decoder.decode_headers().map_err(broken)?;
    let info = decoder.info().ok_or(Error::Unknown)?;
    let (width, height) = (info.width as u32, info.height as u32);
    room_for(width, height, 4)?;
    let profile = decoder.icc_profile();
    let from = decoder.input_colorspace();
    let (to, channels) = match from {
        Some(ColorSpace::Luma) => (ColorSpace::Luma, 1),
        Some(ColorSpace::CMYK | ColorSpace::YCCK) => (ColorSpace::CMYK, 4),
        // The usual case goes straight to the screen, without any conversion of colours.
        _ if !profile.as_deref().is_some_and(matters) => (ColorSpace::BGRA, 0),
        _ => (ColorSpace::RGB, 3),
    };
    decoder.set_options(options.jpeg_set_out_colorspace(to));

    let pixels = if channels == 0 {
        let mut pixels = Pixels::new(width, height)?;
        decoder.decode_into(pixels.bytes_mut()).map_err(broken)?;
        pixels.opaque = true;
        pixels
    } else {
        let mut values = decoder.decode().map_err(broken)?;
        // Programs by Adobe write how much light is left, and all others do as they do.
        if from == Some(ColorSpace::CMYK) {
            values.iter_mut().for_each(|value| *value = !*value);
        }
        let space = profile.map_or(Space::Srgb, Space::Icc);
        let mut samples = Samples::new(width, height, channels, Values::Bytes(values), space);
        samples.ink = channels == 4;
        samples.finish()?
    };
    let exif = decoder.exif().map(Vec::as_slice);
    Ok(Picture::new("JPEG", pixels).with_exif(exif).upright())
}
