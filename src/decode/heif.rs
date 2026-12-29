//! HEIC, what iPhones take photos in, and AVIF.

use super::{
    Error, Frame, Frames, Picture, Pixels, Result, Turn,
    av1::{Decoder, Planes},
    be32,
    bmff::{self, Codes, Colours, Heif, colours, find},
    broken,
    colour::{Samples, Space, Values},
    cut_short, delay, room_for,
};
use rayon::prelude::*;
use std::sync::Arc;
use zune_heic::HeifDecoder;
use zune_jpeg::zune_core::{bytestream::ZCursor, options::DecoderOptions};

pub fn read(data: Vec<u8>) -> Result<Picture> {
    let data: Arc<[u8]> = data.into();
    let moves = bmff::tracks(&data)
        .iter()
        .any(|track| &track.kind == b"av01" && track.samples.len() > 1);
    if moves && let Some(first) = start(data.clone())?.next() {
        return Ok(Picture::new("AVIF", first.pixels).animated(data.to_vec(), start));
    }
    let heif = Heif::new(&data)?;
    let first = match &heif.kind(heif.primary) {
        b"grid" => *heif
            .references(heif.primary, b"dimg")
            .first()
            .ok_or(Error::Unknown)?,
        _ => heif.primary,
    };
    if &heif.kind(first) == b"av01" {
        return avif(&heif);
    }
    heic(&data, &heif)
}

/// What the file says about the colours of an item.
fn space(heif: &Heif, item: u32) -> (Option<Vec<u8>>, Option<Codes>) {
    let (mut profile, mut codes) = (None, None);
    let boxes = heif.properties(item).filter(|(name, _)| name == b"colr");
    for found in boxes.filter_map(|(_, content)| colours(content)) {
        match found {
            Colours::Profile(found) => profile = Some(found.to_vec()),
            Colours::Codes(found) => codes = Some(found),
        }
    }
    (profile, codes)
}

fn exif(heif: &Heif) -> Option<Vec<u8>> {
    let mut items = heif.referring(heif.primary, b"cdsc");
    let item = items.find(|&item| &heif.kind(item) == b"Exif")?;
    Some(heif.bytes(item).ok()?.into_owned())
}

fn heic(data: &[u8], heif: &Heif) -> Result<Picture> {
    let options = DecoderOptions::default()
        .set_max_width(65_535)
        .set_max_height(65_535)
        .set_hevc_max_mdat_size(data.len());
    let mut decoder = HeifDecoder::new_with_options(ZCursor::new(data), options);
    decoder.decode_headers().map_err(broken)?;
    let size = decoder.width().zip(decoder.height());
    let (width, height) = size.ok_or(Error::Unknown)?;
    room_for(width as u32, height as u32, 8)?;
    let values = decoder.decode().map_err(broken)?;
    let channels = values.len() / (width * height).max(1);
    let (profile, codes) = space(heif, heif.primary);
    let space = match (profile, codes) {
        (Some(profile), _) => Space::Icc(profile),
        (None, Some(codes)) => Space::Coded {
            primaries: codes.primaries,
            transfer: codes.transfer,
        },
        _ => Space::Srgb,
    };
    let values = Values::Bytes(values);
    let mut samples = Samples::new(width as u32, height as u32, channels, values, space);
    samples.premultiplied = channels == 4 && decoder.is_alpha_premultiplied();
    let picture = Picture::new("HEIC", samples.finish()?);
    Ok(picture.with_exif(exif(heif).as_deref()))
}

fn avif(heif: &Heif) -> Result<Picture> {
    let main = heif.primary;
    let planes = item(heif, main)?;
    let alpha = match alpha_of(heif, main) {
        Some(alpha) => Some(item(heif, alpha)?),
        // Every tile can have its own.
        None if &heif.kind(main) == b"grid" => {
            let tiles = heif.references(main, b"dimg").iter();
            let tiles: Option<Vec<u32>> = tiles.map(|&tile| alpha_of(heif, tile)).collect();
            tiles.map(|tiles| grid(heif, main, &tiles)).transpose()?
        }
        None => None,
    };
    let (profile, codes) = space(heif, main);
    let codes = codes.unwrap_or(planes.codes);
    let premultiplied = !heif.references(main, b"prem").is_empty();
    let mut pixels = convert(&planes, alpha.as_ref(), codes, profile, premultiplied)?;

    for (name, content) in heif.properties(main) {
        match &name {
            b"clap" => pixels = crop(pixels, content),
            b"irot" => {
                let quarters = content.first().unwrap_or(&0) & 3;
                pixels = pixels.turned(Turn::default().right(4 - quarters));
            }
            b"imir" => {
                let sideways = content.first().unwrap_or(&0) & 1 == 1;
                let turn = Turn::default().flipped();
                pixels = pixels.turned(if sideways { turn } else { turn.right(2) });
            }
            _ => {}
        }
    }
    Ok(Picture::new("AVIF", pixels).with_exif(exif(heif).as_deref()))
}

/// Width, height, and how far the middle is from the middle of the picture, all as fractions.
fn crop(pixels: Pixels, content: &[u8]) -> Pixels {
    let fraction = |index: usize| {
        let above = be32(content, index * 8)? as i32;
        let below = be32(content, index * 8 + 4)? as i32;
        (below != 0).then_some(above as f64 / below as f64)
    };
    let area = |size: u32, length: usize, offset: usize| {
        let length = fraction(length)?;
        let start = (size as f64 - length) / 2.0 + fraction(offset)?;
        let fits = start >= 0.0 && length >= 1.0 && start + length <= size as f64;
        fits.then_some((start as u32, length as u32))
    };
    let (across, down) = (area(pixels.width, 0, 2), area(pixels.height, 1, 3));
    match (across, down) {
        (Some((x, width)), Some((y, height))) => pixels.cropped(x, y, width, height),
        _ => pixels,
    }
}

/// Which item says how transparent this one is.
fn alpha_of(heif: &Heif, item: u32) -> Option<u32> {
    heif.referring(item, b"auxl").find(|&other| {
        let kind = heif.property(other, b"auxC").unwrap_or_default();
        kind.windows(5)
            .any(|part| part == b"alpha" || part == b"xid:1")
    })
}

fn item(heif: &Heif, item: u32) -> Result<Planes> {
    if &heif.kind(item) == b"grid" {
        return grid(heif, item, heif.references(item, b"dimg"));
    }
    Decoder::new(0)?.decode(&heif.bytes(item)?)
}

/// Large pictures are made of tiles. All of them are decoded at the same time.
fn grid(heif: &Heif, item: u32, tiles: &[u32]) -> Result<Planes> {
    let layout = heif.bytes(item)?;
    let (rows, columns) = match layout.get(..4) {
        Some(head) => (head[2] as usize + 1, head[3] as usize + 1),
        None => return Err(cut_short()),
    };
    let size = |index: usize| match layout[1] & 1 {
        0 => super::be16(&layout, 4 + index * 2).map(u32::from),
        _ => be32(&layout, 4 + index * 4),
    };
    let (width, height) = size(0).zip(size(1)).ok_or_else(cut_short)?;
    if tiles.len() < rows * columns {
        return Err(cut_short());
    }
    let decode = |&tile: &u32| Decoder::new(1)?.decode(&heif.bytes(tile)?);
    let tiles: Result<Vec<Planes>> = tiles[..rows * columns].par_iter().map(decode).collect();
    let tiles = tiles?;
    let mut whole = Planes::new(width as usize, height as usize, &tiles[0])?;
    let (across, down) = (tiles[0].width, tiles[0].height);
    for (index, tile) in tiles.iter().enumerate() {
        whole.place(tile, index % columns * across, index / columns * down);
    }
    Ok(whole)
}

fn start(data: Arc<[u8]>) -> Result<Frames> {
    let tracks = bmff::tracks(&data);
    let wanted = |alpha: bool| {
        let right = |track: &&bmff::Track| &track.kind == b"av01" && track.is_alpha == alpha;
        let found = tracks.iter().find(right)?;
        Some(found.samples.clone().into_iter())
    };
    let mut colour = wanted(false).ok_or(Error::Unknown)?;
    let mut alpha = wanted(true);
    let details = tracks
        .iter()
        .find(|track| !track.is_alpha)
        .map(|track| track.details);
    let codes = details.and_then(|details| match colours(find(details, b"colr")?)? {
        Colours::Codes(codes) => Some(codes),
        Colours::Profile(_) => None,
    });
    let (mut decoder, mut second) = (Decoder::new(0)?, Decoder::new(0)?);
    let data = data.clone();
    Ok(Box::new(std::iter::from_fn(move || {
        let (start, size, time) = colour.next()?;
        let planes = decoder
            .decode(data.get(start..start.checked_add(size)?)?)
            .ok()?;
        let alpha = alpha.as_mut().and_then(|alpha| {
            let (start, size, _) = alpha.next()?;
            second
                .decode(data.get(start..start.checked_add(size)?)?)
                .ok()
        });
        let codes = codes.unwrap_or(planes.codes);
        Some(Frame {
            pixels: convert(&planes, alpha.as_ref(), codes, None, false).ok()?,
            delay: delay(time),
        })
    })))
}

/// By how much the two differences change red, green and blue.
type Matrix = [(f32, f32); 3];

fn matrix(codes: Codes) -> Matrix {
    let (red, blue) = match codes.matrix {
        1 => (0.2126, 0.0722),
        4 => (0.3, 0.11),
        7 => (0.212, 0.087),
        8 => return [(-1.0, 1.0), (1.0, 0.0), (-1.0, -1.0)],
        9 | 10 => (0.2627, 0.0593),
        // Follows from the primaries.
        12 | 13 if codes.primaries == 1 => (0.2126, 0.0722),
        12 | 13 if codes.primaries == 9 => (0.2627, 0.0593),
        _ => (0.299, 0.114),
    };
    let green = 1.0 - red - blue;
    let (v, u) = (2.0 * (1.0 - red), 2.0 * (1.0 - blue));
    [(0.0, v), (-blue / green * u, -red / green * v), (u, 0.0)]
}

fn convert(
    planes: &Planes,
    alpha: Option<&Planes>,
    codes: Codes,
    profile: Option<Vec<u8>>,
    premultiplied: bool,
) -> Result<Pixels> {
    let (width, height) = (planes.width, planes.height);
    let grey = planes.data.len() == 1;
    let channels = if grey { 1 } else { 3 } + alpha.is_some() as usize;
    let length = width * height * channels;
    let work = |out: &mut [f32], y: usize| row(planes, alpha, codes, y, channels, out);
    let values = if planes.depth == 8 {
        let mut values = vec![0u8; length];
        let rows = values
            .par_chunks_mut(width * channels)
            .enumerate()
            .with_min_len(8);
        rows.for_each_init(
            || vec![0f32; width * channels],
            |line, (y, out)| {
                work(line, y);
                let bytes = line.iter().map(|value| (value * 255.0 + 0.5) as u8);
                out.iter_mut()
                    .zip(bytes)
                    .for_each(|(out, byte)| *out = byte);
            },
        );
        Values::Bytes(values)
    } else {
        let mut values = vec![0u16; length];
        let rows = values
            .par_chunks_mut(width * channels)
            .enumerate()
            .with_min_len(8);
        rows.for_each_init(
            || vec![0f32; width * channels],
            |line, (y, out)| {
                work(line, y);
                let words = line.iter().map(|value| (value * 65535.0 + 0.5) as u16);
                out.iter_mut()
                    .zip(words)
                    .for_each(|(out, word)| *out = word);
            },
        );
        Values::Words(values)
    };
    let space = profile.map_or(
        Space::Coded {
            primaries: codes.primaries,
            transfer: codes.transfer,
        },
        Space::Icc,
    );
    let mut samples = Samples::new(width as u32, height as u32, channels, values, space);
    samples.premultiplied = premultiplied && alpha.is_some();
    samples.finish()
}

/// One row, with values from 0 to 1.
fn row(
    planes: &Planes,
    alpha: Option<&Planes>,
    codes: Codes,
    y: usize,
    channels: usize,
    out: &mut [f32],
) {
    let width = planes.width;
    let most = ((1u32 << planes.depth) - 1) as f32;
    let step = (1u32 << (planes.depth - 8)) as f32;
    // Video leaves room at both ends.
    let (black, light, colour) = match codes.full {
        true => (0.0, 1.0 / most, 1.0 / most),
        false => (16.0 * step, 1.0 / (219.0 * step), 1.0 / (224.0 * step)),
    };
    let bright = &planes.data[0][y * width..][..width];
    let bright = bright.iter().map(|&value| (value as f32 - black) * light);
    if planes.data.len() == 1 {
        for (out, value) in out.chunks_exact_mut(channels).zip(bright) {
            out[0] = value;
        }
    } else {
        let (u, v) = (spread(planes, 1, y), spread(planes, 2, y));
        let middle = 128.0 * step;
        let pixels = out
            .chunks_exact_mut(channels)
            .zip(bright)
            .zip(u.iter().zip(&v));
        if codes.matrix == 0 {
            for ((out, green), (&blue, &red)) in pixels {
                out[0] = (red - black) * light;
                out[1] = green;
                out[2] = (blue - black) * light;
            }
        } else {
            let [red, green, blue] = matrix(codes);
            for ((out, bright), (&u, &v)) in pixels {
                let (u, v) = ((u - middle) * colour, (v - middle) * colour);
                out[0] = bright + red.0 * u + red.1 * v;
                out[1] = bright + green.0 * u + green.1 * v;
                out[2] = bright + blue.0 * u + blue.1 * v;
            }
        }
    }
    let Some(alpha) = alpha else {
        return;
    };
    let most = ((1u32 << alpha.depth) - 1) as f32;
    let (black, light) = match alpha.codes.full {
        true => (0.0, 1.0 / most),
        false => (16.0 * most / 255.0, 255.0 / (219.0 * most)),
    };
    let from = &alpha.data[0][y * alpha.height / planes.height * alpha.width..][..alpha.width];
    for (x, out) in out.chunks_exact_mut(channels).enumerate() {
        let value = from[x * alpha.width / width] as f32;
        out[channels - 1] = ((value - black) * light).clamp(0.0, 1.0);
    }
}

/// One row of a colour in full width. It is often stored with half as many pixels, and then
/// every pixel gets most of the nearest one and some of the next.
fn spread(planes: &Planes, plane: usize, y: usize) -> Vec<f32> {
    let (width, height) = planes.size(plane);
    let data = &planes.data[plane];
    let line = |y: usize| data[y * width..][..width].iter().map(|&value| value as f32);
    let (x_halved, y_halved) = planes.halved;
    let row: Vec<f32> = if y_halved == 0 {
        line(y).collect()
    } else {
        let near = y / 2;
        let far = if y.is_multiple_of(2) {
            near.saturating_sub(1)
        } else {
            (near + 1).min(height - 1)
        };
        line(near)
            .zip(line(far))
            .map(|(near, far)| near * 0.75 + far * 0.25)
            .collect()
    };
    if x_halved == 0 {
        return row;
    }
    let mut wide = Vec::with_capacity(width * 2);
    for x in 0..width {
        let near = row[x] * 0.75;
        wide.push(near + row[x.saturating_sub(1)] * 0.25);
        wide.push(near + row[(x + 1).min(width - 1)] * 0.25);
    }
    wide
}
