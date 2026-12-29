//! What cameras record before they make a photo of it.
//!
//! Every camera puts its own photo into the file as well. It is there at once and looks the way
//! it did on the camera, so the sensor data is only developed if that photo is too small.

use super::{
    Error, Exif, Picture, Result, Turn, broken,
    colour::{Samples, Space, Values},
    jpeg,
};
use flashraw::{DecodeOptions, FlashRaw, OutputFormat};

pub fn is_raw(data: &[u8]) -> bool {
    flashraw::supports(data).is_some()
}

pub fn read(data: &[u8]) -> Result<Picture> {
    let raw = FlashRaw::open(data).map_err(broken)?;
    let details = raw.metadata();
    let (width, height) = (details.width, details.height);
    let exif = exif(&raw);

    let mut previews: Vec<_> = raw.previews().iter().collect();
    previews.sort_by_key(|preview| std::cmp::Reverse((preview.width, preview.length)));
    // The size is not always written down, and the longest one is the largest then.
    let preview = previews.iter().find_map(|preview| {
        let bytes = raw.preview_bytes(preview).ok()?;
        let mut picture = jpeg::read(bytes.starts_with(b"\xFF\xD8").then_some(bytes)?).ok()?;
        // Turned by what the photo itself says already, if it says something.
        let own = picture
            .exif
            .take()
            .is_some_and(|exif| exif.turn != Turn::default());
        let turn = Turn::from_exif(preview.orientation as u32);
        Some(if own { picture } else { picture.turned(turn) })
    });
    let enough = |picture: &Picture| {
        let long = picture.width.max(picture.height);
        long >= 1500 && long * 2 >= width.max(height) || long >= 3000
    };
    let mut picture = match preview {
        Some(picture) if enough(&picture) => picture,
        small => develop(&raw).or_else(|error| small.ok_or(error))?,
    };
    picture.format = "RAW";
    picture.exif = Some(exif);
    Ok(picture)
}

fn develop(raw: &FlashRaw) -> Result<Picture> {
    let options = DecodeOptions::new(OutputFormat::Rgba8);
    let frame = raw.decode(options).map_err(broken)?;
    let values = frame.as_u8().ok_or(Error::Unknown)?.to_vec();
    let (width, height) = (frame.width(), frame.height());
    let samples = Samples::new(width, height, 4, Values::Bytes(values), Space::Srgb);
    Ok(Picture::new("RAW", samples.finish()?))
}

fn exif(raw: &FlashRaw) -> Exif {
    let details = raw.metadata();
    let mut exif = raw.exif_bytes().and_then(Exif::read).unwrap_or_default();
    let name = |text: &String| Some(text.clone()).filter(|text| !text.is_empty());
    let camera = super::exif::camera(name(&details.make), name(&details.model));
    exif.camera = camera.or(exif.camera);
    // Some makers have their own places for these.
    let exposure = &details.exposure;
    exif.lens = exif.lens.or_else(|| details.lens.model.clone());
    exif.taken = exif.taken.or_else(|| details.capture_time.clone());
    exif.exposure = exif.exposure.or(exposure.exposure_time);
    exif.aperture = exif.aperture.or(exposure.f_number.map(f64::from));
    exif.iso = exif.iso.or(exposure.iso);
    exif.focal_length = exif.focal_length.or(exposure.focal_length.map(f64::from));
    exif
}
