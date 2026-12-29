//! Formats for which one call is enough.

use super::{
    Error, Picture, Result, broken,
    colour::{Samples, Space, Values},
    room_for,
};
use hayro_jpeg2000::{ColorSpace, DecodeSettings, DecoderContext, Image};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use image_extras::{otb, pcx, sgi, wbmp, xbm, xpm};
use std::io::Cursor;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Bmp,
    Exr,
    Farbfeld,
    FloatMap,
    Hdr,
    Otb,
    Pcx,
    Pnm,
    Qoi,
    Sgi,
    Tga,
    Wbmp,
    Xbm,
    Xpm,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Bmp => "BMP",
            Self::Exr => "OpenEXR",
            Self::Farbfeld => "Farbfeld",
            Self::FloatMap => "PFM",
            Self::Hdr => "Radiance HDR",
            Self::Otb => "OTB",
            Self::Pcx => "PCX",
            Self::Pnm => "PNM",
            Self::Qoi => "QOI",
            Self::Sgi => "SGI",
            Self::Tga => "TGA",
            Self::Wbmp => "WBMP",
            Self::Xbm => "XBM",
            Self::Xpm => "XPM",
        }
    }
}

pub fn sniff(data: &[u8], extension: &str) -> Option<Kind> {
    let starts = |magic: &[u8]| data.starts_with(magic);
    Some(match data {
        [b'P', b'1'..=b'7', b' ' | b'\t' | b'\r' | b'\n' | b'#', ..] => Kind::Pnm,
        [b'P', b'F' | b'f', b'\r' | b'\n', ..] => Kind::FloatMap,
        [0x0A, 0 | 2..=5, 1, 1 | 2 | 4 | 8, ..] => Kind::Pcx,
        [0x01, 0xDA, 0 | 1, 1 | 2, ..] => Kind::Sgi,
        _ if starts(b"\x76\x2F\x31\x01") => Kind::Exr,
        _ if starts(b"farbfeld") => Kind::Farbfeld,
        _ if starts(b"#?RADIANCE") || starts(b"#?RGBE") => Kind::Hdr,
        _ if starts(b"qoif") => Kind::Qoi,
        _ if starts(b"/* XPM */") => Kind::Xpm,
        _ if starts(b"BM") => Kind::Bmp,
        _ => match extension {
            "otb" => Kind::Otb,
            "wbmp" => Kind::Wbmp,
            "xbm" => Kind::Xbm,
            "xpm" => Kind::Xpm,
            _ => return None,
        },
    })
}

pub fn read(kind: Kind, data: &[u8]) -> Result<Picture> {
    let text;
    let data = match kind {
        // These are C code, and the decoders do not know the line ends of Windows.
        Kind::Xbm | Kind::Xpm => {
            let bytes = data.iter().copied().filter(|&byte| byte != b'\r');
            text = bytes.collect::<Vec<u8>>();
            &text
        }
        _ => data,
    };
    let cursor = Cursor::new(data);
    match kind {
        Kind::Bmp => with(kind, data, ImageFormat::Bmp),
        Kind::Exr => with(kind, data, ImageFormat::OpenExr),
        Kind::Farbfeld => with(kind, data, ImageFormat::Farbfeld),
        Kind::FloatMap => float_map(data),
        Kind::Hdr => with(kind, data, ImageFormat::Hdr),
        Kind::Otb => finish(kind, otb::OtbDecoder::new(cursor)),
        Kind::Pcx => finish(kind, pcx::PCXDecoder::new(cursor)),
        Kind::Pnm => with(kind, data, ImageFormat::Pnm),
        Kind::Qoi => with(kind, data, ImageFormat::Qoi),
        Kind::Sgi => finish(kind, sgi::SgiDecoder::new(cursor)),
        Kind::Tga => with(kind, data, ImageFormat::Tga),
        Kind::Wbmp => finish(kind, wbmp::WbmpDecoder::new(cursor)),
        Kind::Xbm => finish(kind, xbm::XbmDecoder::new(cursor)),
        Kind::Xpm => finish(kind, xpm::XpmDecoder::new(cursor)),
    }
}

/// For what Windows cannot read, such as TIFF files of more than 4 GB, or PNG with less than 32
/// bits in an icon.
pub fn second_try(name: &'static str, data: &[u8]) -> Result<Picture> {
    let format = match name {
        "TIFF" => ImageFormat::Tiff,
        "ICO" | "CUR" => ImageFormat::Ico,
        _ => return Err(Error::Unknown),
    };
    named(name, data, format)
}

fn with(kind: Kind, data: &[u8], format: ImageFormat) -> Result<Picture> {
    named(kind.name(), data, format)
}

fn named(name: &'static str, data: &[u8], format: ImageFormat) -> Result<Picture> {
    let size = ImageReader::with_format(Cursor::new(data), format).into_dimensions();
    let (width, height) = size.map_err(broken)?;
    room_for(width, height, 8)?;
    let mut reader = ImageReader::with_format(Cursor::new(data), format);
    reader.no_limits();
    convert(name, reader.decode().map_err(broken)?)
}

fn finish<D: ImageDecoder>(kind: Kind, decoder: image::ImageResult<D>) -> Result<Picture> {
    let decoder = decoder.map_err(broken)?;
    let (width, height) = decoder.dimensions();
    room_for(width, height, 8)?;
    convert(
        kind.name(),
        DynamicImage::from_decoder(decoder).map_err(broken)?,
    )
}

fn convert(name: &'static str, image: DynamicImage) -> Result<Picture> {
    use DynamicImage::*;
    let (width, height) = (image.width(), image.height());
    let channels = image.color().channel_count() as usize;
    let values = match image {
        ImageLuma8(image) => Values::Bytes(image.into_raw()),
        ImageLumaA8(image) => Values::Bytes(image.into_raw()),
        ImageRgb8(image) => Values::Bytes(image.into_raw()),
        ImageRgba8(image) => Values::Bytes(image.into_raw()),
        ImageLuma16(image) => Values::Words(image.into_raw()),
        ImageLumaA16(image) => Values::Words(image.into_raw()),
        ImageRgb16(image) => Values::Words(image.into_raw()),
        ImageRgba16(image) => Values::Words(image.into_raw()),
        ImageRgb32F(image) => Values::Floats(image.into_raw()),
        ImageRgba32F(image) => Values::Floats(image.into_raw()),
        _ => return Err(Error::Unknown),
    };
    let floats = matches!(values, Values::Floats(_));
    let space = if floats { Space::Linear } else { Space::Srgb };
    let mut samples = Samples::new(width, height, channels, values, space);
    samples.premultiplied = floats && channels == 4;
    Ok(Picture::new(name, samples.finish()?))
}

/// The simplest of all formats for light: three lines of text and then the numbers, starting at
/// the bottom.
fn float_map(data: &[u8]) -> Result<Picture> {
    let mut rest = data;
    let mut word = || {
        let start = rest.iter().position(|byte| !byte.is_ascii_whitespace())?;
        let end = start + rest[start..].iter().position(u8::is_ascii_whitespace)?;
        let word = std::str::from_utf8(&rest[start..end]).ok()?;
        rest = &rest[end + 1..];
        Some(word)
    };
    let mut head = || {
        Some((
            word()?,
            word()?.parse().ok()?,
            word()?.parse().ok()?,
            word()?,
        ))
    };
    let (kind, width, height, scale) = head().ok_or(Error::Unknown)?;
    room_for(width, height, 16)?;
    let little = scale.starts_with('-');
    let channels = if kind == "PF" { 3 } else { 1 };
    let numbers = rest.as_chunks::<4>().0.iter().map(|&bytes| match little {
        true => f32::from_le_bytes(bytes),
        false => f32::from_be_bytes(bytes),
    });
    let numbers: Vec<f32> = numbers.collect();
    let rows = numbers
        .chunks_exact(width as usize * channels)
        .take(height as usize)
        .rev();
    let values = Values::Floats(rows.flatten().copied().collect());
    let samples = Samples::new(width, height, channels, values, Space::Linear);
    Ok(Picture::new("PFM", samples.finish()?))
}

pub fn jpeg2000(data: &[u8]) -> Result<Picture> {
    let image = Image::new(data, &DecodeSettings::default()).map_err(broken)?;
    room_for(image.width(), image.height(), 20)?;
    let mut context = DecoderContext::default();
    let decoded = image.decode(&mut context).map_err(broken)?;
    let values = Values::Bytes(decoded.data_u8().map_err(broken)?);
    let (mut ink, mut space) = (false, Space::Srgb);
    match image.color_space() {
        ColorSpace::CMYK => ink = true,
        ColorSpace::Icc {
            profile,
            num_channels,
        } => {
            ink = *num_channels == 4;
            space = Space::Icc(profile.clone());
        }
        _ => {}
    }
    let (width, height) = (image.width(), image.height());
    let Values::Bytes(bytes) = &values else {
        unreachable!()
    };
    let channels = bytes.len() / (width as usize * height as usize);
    if !(1..=4).contains(&channels) {
        return Err(Error::Damaged(format!("{channels} channels")));
    }
    let mut samples = Samples::new(width, height, channels, values, space);
    samples.ink = ink;
    Ok(Picture::new("JPEG 2000", samples.finish()?))
}

/// Pictures the way graphics cards want them.
pub fn dds(data: &[u8]) -> Result<Picture> {
    let mut decoder = dds::Decoder::new(Cursor::new(data)).map_err(broken)?;
    let size = decoder.main_size();
    let pixels = room_for(size.width, size.height, 8)?;
    let floats = decoder.native_color().precision == dds::Precision::F32;
    let (values, space) = if floats {
        let mut values = vec![0f32; pixels * 4];
        let length = values.len() * 4;
        let bytes =
            unsafe { std::slice::from_raw_parts_mut(values.as_mut_ptr().cast::<u8>(), length) };
        let view = dds::ImageViewMut::new(bytes, size, dds::ColorFormat::RGBA_F32);
        decoder
            .read_surface(view.ok_or(Error::Unknown)?)
            .map_err(broken)?;
        (Values::Floats(values), Space::Linear)
    } else {
        let mut values = vec![0; pixels * 4];
        let view = dds::ImageViewMut::new(&mut values, size, dds::ColorFormat::RGBA_U8);
        decoder
            .read_surface(view.ok_or(Error::Unknown)?)
            .map_err(broken)?;
        (Values::Bytes(values), Space::Srgb)
    };
    let samples = Samples::new(size.width, size.height, 4, values, space);
    Ok(Picture::new("DDS", samples.finish()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn float_maps_start_at_the_bottom() {
        let mut data = b"Pf\n1 2\n-1.0\n".to_vec();
        data.extend(1f32.to_le_bytes());
        data.extend(0f32.to_le_bytes());
        let picture = read(Kind::FloatMap, &data).unwrap();
        assert_eq!(picture.pixels.data, [0xFF00_0000, 0xFFFF_FFFF]);
        assert!(read(Kind::FloatMap, &data[..14]).is_err());
        assert!(read(Kind::FloatMap, b"PF\n").is_err());
    }
}
