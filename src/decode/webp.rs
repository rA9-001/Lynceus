use super::{
    Error, Frame, Frames, Picture, Pixels, Result, broken,
    colour::{Samples, Space, Values},
    cut_short, delay, room_for,
};
use image_webp::WebPDecoder;
use std::{io::Cursor, sync::Arc};

type Decoder = WebPDecoder<Cursor<Arc<[u8]>>>;

fn open(data: Arc<[u8]>) -> Result<(Decoder, Vec<u8>)> {
    let mut decoder = WebPDecoder::new(Cursor::new(data)).map_err(broken)?;
    let (width, height) = decoder.dimensions();
    room_for(width, height, 8)?;
    decoder.set_memory_limit(usize::MAX);
    let size = decoder.output_buffer_size().ok_or(Error::TooLarge)?;
    Ok((decoder, vec![0; size]))
}

fn finish(decoder: &Decoder, bytes: Vec<u8>, profile: Option<Vec<u8>>) -> Result<Pixels> {
    let (width, height) = decoder.dimensions();
    let channels = if decoder.has_alpha() { 4 } else { 3 };
    let space = profile.map_or(Space::Srgb, Space::Icc);
    Samples::new(width, height, channels, Values::Bytes(bytes), space).finish()
}

pub fn read(data: Vec<u8>) -> Result<Picture> {
    let data: Arc<[u8]> = data.into();
    let (mut decoder, mut bytes) = open(data.clone())?;
    if decoder.is_animated() && decoder.num_frames() > 1 {
        let first = start(data.clone())?.next().ok_or_else(cut_short)?;
        return Ok(Picture::new("WebP", first.pixels).animated(data.to_vec(), start));
    }
    decoder.read_image(&mut bytes).map_err(broken)?;
    let profile = decoder.icc_profile().ok().flatten();
    let exif = decoder.exif_metadata().ok().flatten();
    let pixels = finish(&decoder, bytes, profile)?;
    Ok(Picture::new("WebP", pixels)
        .with_exif(exif.as_deref())
        .upright())
}

fn start(data: Arc<[u8]>) -> Result<Frames> {
    let (mut decoder, mut bytes) = open(data)?;
    let profile = decoder.icc_profile().ok().flatten();
    Ok(Box::new(std::iter::from_fn(move || {
        let time = decoder.read_frame(&mut bytes).ok()?;
        Some(Frame {
            pixels: finish(&decoder, bytes.clone(), profile.clone()).ok()?,
            delay: delay(time as u64),
        })
    })))
}
