//! Photoshop. The layers are not touched: the file has the finished picture at its end.

use super::{
    Error, Picture, Result, be16, be32, be64,
    colour::{Samples, Space, Values},
    cut_short, room_for,
};

pub fn read(data: &[u8]) -> Result<Picture> {
    parse(data).ok_or_else(cut_short)?
}

/// Cuts off a section that has its length in front.
fn section(data: &[u8], wide: bool) -> Option<(&[u8], &[u8])> {
    let (length, head) = match wide {
        true => (usize::try_from(be64(data, 0)?).ok()?, 8),
        false => (be32(data, 0)? as usize, 4),
    };
    data.get(head..)?.split_at_checked(length)
}

fn parse(data: &[u8]) -> Option<Result<Picture>> {
    // The same with larger numbers, for more than 30,000 pixels.
    let large = be16(data, 4)? == 2;
    let planes = be16(data, 12)? as usize;
    let (height, width) = (be32(data, 14)?, be32(data, 18)?);
    let (depth, mode) = (be16(data, 22)?, be16(data, 24)?);
    let (palette, rest) = section(data.get(26..)?, false)?;
    let (resources, rest) = section(rest, false)?;
    let (layers, rest) = section(rest, large)?;
    let pixels = match room_for(width, height, 4 + planes.min(5) as u64 * depth as u64 / 8) {
        Ok(pixels) => pixels,
        Err(error) => return Some(Err(error)),
    };
    let colours = match mode {
        0 | 1 | 2 | 8 => 1,
        3 | 9 => 3,
        4 => 4,
        // Several inks without a name.
        7 if planes >= 3 => 3,
        7 => 1,
        _ => return Some(Err(Error::Damaged(format!("colour mode {mode}")))),
    };
    if planes < colours {
        return None;
    }
    // A negative number of layers says that the next channel is alpha.
    let start = if large { 8 } else { 4 };
    let has_alpha = planes > colours
        && mode != 4
        && be16(layers, start).is_some_and(|count| (count as i16) < 0);
    let wanted = colours + has_alpha as usize;

    let line = (width as usize * depth as usize).div_ceil(8);
    let bytes = line * height as usize;
    let method = be16(rest, 0)?;
    let raw = unpack(rest.get(2..)?, method, large, planes, wanted, height, line)?;
    let plane = |index: usize| {
        raw.get(index * bytes..)
            .and_then(|plane| plane.get(..bytes))
    };
    let all: Vec<&[u8]> = (0..wanted).map_while(plane).collect();
    if all.len() < wanted {
        return None;
    }

    let mut profile = None;
    let mut left = resources;
    while left.starts_with(b"8BIM") {
        let id = be16(left, 4)?;
        let name = *left.get(6)? as usize + 1;
        let (content, _) = section(left.get(6 + name.next_multiple_of(2)..)?, false)?;
        if id == 1039 {
            profile = Some(content.to_vec());
        }
        let skip = 6 + name.next_multiple_of(2) + 4 + content.len().next_multiple_of(2);
        left = left.get(skip..).unwrap_or_default();
    }

    let mut channels = wanted;
    let mut space = profile.map_or(Space::Srgb, Space::Icc);
    let mut values = match (depth, mode) {
        // One bit for each pixel, and a set one is black.
        (1, _) => {
            let bit = |i: usize| {
                let (x, y) = (i % width as usize, i / width as usize);
                if all[0][y * line + x / 8] << (x % 8) & 0x80 == 0 {
                    255
                } else {
                    0
                }
            };
            Values::Bytes((0..pixels).map(bit).collect())
        }
        (8, 2) => {
            channels = 3;
            let colour = |&index: &u8| [0, 256, 512].map(|c| palette.get(c + index as usize));
            let found = all[0].iter().flat_map(colour);
            Values::Bytes(found.map(|value| value.copied().unwrap_or(0)).collect())
        }
        (8, _) => {
            let mut mixed = vec![0; pixels * wanted];
            for (index, plane) in all.iter().enumerate() {
                let to = mixed.iter_mut().skip(index).step_by(wanted);
                to.zip(*plane).for_each(|(to, &from)| *to = from);
            }
            Values::Bytes(mixed)
        }
        (16, _) => {
            let mut mixed = vec![0; pixels * wanted];
            for (index, plane) in all.iter().enumerate() {
                let to = mixed.iter_mut().skip(index).step_by(wanted);
                let from = plane.as_chunks::<2>().0.iter();
                to.zip(from)
                    .for_each(|(to, &from)| *to = u16::from_be_bytes(from));
            }
            Values::Words(mixed)
        }
        (32, _) => {
            space = Space::Linear;
            let mut mixed = vec![0.0; pixels * wanted];
            for (index, plane) in all.iter().enumerate() {
                let to = mixed.iter_mut().skip(index).step_by(wanted);
                let from = plane.as_chunks::<4>().0.iter();
                to.zip(from)
                    .for_each(|(to, &from)| *to = f32::from_be_bytes(from));
            }
            Values::Floats(mixed)
        }
        _ => return None,
    };
    if mode == 9 {
        values = lab(&values, channels);
        space = Space::Linear;
    }
    if has_alpha {
        remove_white(&mut values, channels);
    }
    let mut samples = Samples::new(width, height, channels, values, space);
    if mode == 4 {
        // Stored is how much light is left.
        samples.ink = true;
        match &mut samples.values {
            Values::Bytes(values) => values.iter_mut().for_each(|value| *value = !*value),
            Values::Words(values) => values.iter_mut().for_each(|value| *value = !*value),
            Values::Floats(_) => {}
        }
    }
    let format = if large { "PSB" } else { "PSD" };
    Some(samples.finish().map(|pixels| Picture::new(format, pixels)))
}

/// All rows of the wanted channels, one channel after the other.
fn unpack(
    data: &[u8],
    method: u16,
    large: bool,
    planes: usize,
    wanted: usize,
    height: u32,
    line: usize,
) -> Option<Vec<u8>> {
    let size = line * height as usize * wanted;
    match method {
        0 => Some(data.get(..size)?.to_vec()),
        1 => {
            // First come the lengths of all rows.
            let number = if large { 4 } else { 2 };
            let rows = height as usize * planes;
            let mut data = data.get(rows * number..)?;
            let mut out = Vec::with_capacity(size);
            while out.len() < size && !data.is_empty() {
                let (count, rest) = data.split_first()?;
                data = rest;
                match *count as i8 {
                    -128 => {}
                    count @ 0.. => {
                        let (bytes, rest) = data.split_at_checked(count as usize + 1)?;
                        out.extend_from_slice(bytes);
                        data = rest;
                    }
                    count => {
                        let (&byte, rest) = data.split_first()?;
                        out.resize(out.len() + 1 + count.unsigned_abs() as usize, byte);
                        data = rest;
                    }
                }
            }
            out.resize(size, 0);
            Some(out)
        }
        _ => None,
    }
}

/// The finished picture lies on white where it is transparent. This takes the white away.
fn remove_white(values: &mut Values, channels: usize) {
    fn each<T: Copy>(values: &mut [T], channels: usize, change: impl Fn(T, T) -> T) {
        for pixel in values.chunks_exact_mut(channels) {
            let alpha = pixel[channels - 1];
            for value in &mut pixel[..channels - 1] {
                *value = change(*value, alpha);
            }
        }
    }
    match values {
        Values::Bytes(values) => each(values, channels, |value, alpha| {
            let colour = (value as u32 + alpha as u32).saturating_sub(255);
            (colour * 255)
                .checked_div(alpha as u32)
                .unwrap_or(0)
                .min(255) as u8
        }),
        Values::Words(values) => each(values, channels, |value, alpha| {
            let colour = (value as u64 + alpha as u64).saturating_sub(65535);
            (colour * 65535)
                .checked_div(alpha as u64)
                .unwrap_or(0)
                .min(65535) as u16
        }),
        Values::Floats(_) => {}
    }
}

/// From how colours look to how much light of each there is.
fn lab(values: &Values, channels: usize) -> Values {
    let convert = |pixel: [f32; 3]| {
        let [l, a, b] = pixel;
        let y = (l * 100.0 + 16.0) / 116.0;
        let part = |t: f32| {
            if t > 6.0 / 29.0 {
                t.powi(3)
            } else {
                (t - 4.0 / 29.0) * 0.128_418_55
            }
        };
        let x = part(y + (a * 255.0 - 128.0) / 500.0) * 0.9642;
        let z = part(y - (b * 255.0 - 128.0) / 200.0) * 0.8249;
        let y = part(y);
        [
            3.133_856 * x - 1.616_867 * y - 0.490_615 * z,
            -0.978_768 * x + 1.916_142 * y + 0.033_454 * z,
            0.071_945 * x - 0.228_991 * y + 1.405_243 * z,
        ]
    };
    let all: Vec<f32> = match values {
        Values::Bytes(values) => values.iter().map(|&v| v as f32 / 255.0).collect(),
        Values::Words(values) => values.iter().map(|&v| v as f32 / 65535.0).collect(),
        Values::Floats(values) => values.clone(),
    };
    let pixels = all.chunks_exact(channels).flat_map(|pixel| {
        let light = convert([pixel[0], pixel[1], pixel[2]]);
        light
            .map(|light| light.clamp(0.0, 1.0))
            .into_iter()
            .chain(pixel[3..].iter().copied())
    });
    Values::Floats(pixels.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(mode: u16, planes: &[&[u8]], packed: bool) -> Vec<u8> {
        let mut data = b"8BPS\0\x01\0\0\0\0\0\0".to_vec();
        data.extend((planes.len() as u16).to_be_bytes());
        data.extend(b"\0\0\0\x01\0\0\0\x03\0\x08");
        data.extend(mode.to_be_bytes());
        data.extend([0; 12]);
        data.extend([0, packed as u8]);
        if packed {
            planes.iter().for_each(|_| data.extend([0, 2]));
        }
        planes.iter().for_each(|plane| data.extend(*plane));
        data
    }

    #[test]
    fn planes_become_pixels() {
        let open = |data: &[u8]| read(data).unwrap().pixels.data.clone();
        let plain = file(3, &[&[1, 2, 3], &[4, 5, 6], &[7, 8, 9]], false);
        assert_eq!(open(&plain), [0xFF01_0407, 0xFF02_0508, 0xFF03_0609]);
        // Three times the same, and three different ones.
        let packed = file(3, &[&[0xFE, 9], &[2, 1, 2, 3], &[0xFE, 0]], true);
        assert_eq!(open(&packed), [0xFF09_0100, 0xFF09_0200, 0xFF09_0300]);
        let grey = file(1, &[&[0, 128, 255]], false);
        assert_eq!(open(&grey), [0xFF00_0000, 0xFF80_8080, 0xFFFF_FFFF]);
        let ink = file(4, &[&[255; 3], &[255; 3], &[255; 3], &[255, 0, 255]], false);
        assert_eq!(open(&ink), [0xFFFF_FFFF, 0xFF00_0000, 0xFFFF_FFFF]);
        for end in 0..plain.len() {
            assert!(read(&plain[..end]).is_err());
        }
    }

    #[test]
    fn white_is_white_in_every_mode() {
        let white = file(9, &[&[255, 0, 136], &[128; 3], &[128; 3]], false);
        let pixels = read(&white).unwrap().pixels.data.clone();
        assert_eq!(pixels[0], 0xFFFF_FFFF);
        assert_eq!(pixels[1], 0xFF00_0000);
    }
}
