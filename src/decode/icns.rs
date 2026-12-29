//! Icons of macOS: the same picture in many sizes, and in one of three ways to store it.

use super::{Error, Picture, Pixels, Result, be32, bmff::Name, colour::pack, png, simple};

pub fn read(data: &[u8], page: usize) -> Result<Picture> {
    let mut entries = Vec::new();
    let mut rest = data.get(8..).unwrap_or_default();
    while let Some(length) = be32(rest, 4).map(|length| length as usize) {
        let name: Name = rest[..4].try_into().unwrap();
        let Some(content) = rest.get(8..length.min(rest.len())) else {
            break;
        };
        entries.push((name, content));
        rest = &rest[length.min(rest.len())..];
    }
    let mut pictures: Vec<_> = entries
        .iter()
        .filter_map(|&(name, content)| Some((size(&name)?, name, content)))
        .collect();
    // The largest one first. That is the one people want to see.
    pictures.sort_by_key(|&(size, name, _)| (std::cmp::Reverse(size), name));
    let pages = pictures.len();
    let page = page.min(pages.saturating_sub(1));
    let &(size, name, content) = pictures.get(page).ok_or(Error::Unknown)?;

    let mut picture = if content.starts_with(b"\x89PNG") {
        png::read(content.to_vec())?
    } else if content.starts_with(b"\0\0\0\x0CjP  ") || content.starts_with(b"\xFF\x4F") {
        simple::jpeg2000(content)?
    } else {
        let mask = match &name {
            b"is32" => b"s8mk",
            b"il32" => b"l8mk",
            b"ih32" => b"h8mk",
            _ => b"t8mk",
        };
        let mask = entries.iter().find(|(name, _)| name == mask);
        Picture::new(
            "",
            packed(size, &name, content, mask.map(|(_, mask)| *mask))?,
        )
    };
    picture.format = "ICNS";
    picture.exif = None;
    (picture.page, picture.pages) = (page, pages);
    Ok(picture)
}

fn size(name: &Name) -> Option<u32> {
    Some(match name {
        b"is32" | b"icp4" | b"ic04" => 16,
        b"il32" | b"icp5" | b"ic05" | b"ic11" => 32,
        b"ih32" => 48,
        b"icp6" | b"ic12" => 64,
        b"it32" | b"ic07" => 128,
        b"ic08" | b"ic13" => 256,
        b"ic09" | b"ic14" => 512,
        b"ic10" => 1024,
        _ => return None,
    })
}

/// Runs of the same byte, one colour after the other.
fn packed(size: u32, name: &Name, content: &[u8], mask: Option<&[u8]>) -> Result<Pixels> {
    let mut pixels = Pixels::new(size, size)?;
    let count = pixels.data.len();
    let (mut data, planes) = match name {
        b"ic04" | b"ic05" => (content.strip_prefix(b"ARGB").ok_or(Error::Unknown)?, 4),
        // Starts with four zeros for no known reason.
        b"it32" => (content.get(4..).unwrap_or_default(), 3),
        _ => (content, 3),
    };
    let mut bytes = Vec::with_capacity(count * planes);
    if data.len() == count * 4 {
        // Small ones are sometimes not packed.
        (1..4).for_each(|c| bytes.extend(data.iter().skip(c).step_by(4)));
    } else {
        while bytes.len() < count * planes
            && let Some((&head, rest)) = data.split_first()
        {
            if head < 128 {
                let length = (head as usize + 1).min(rest.len());
                bytes.extend(&rest[..length]);
                data = &rest[length..];
            } else {
                let Some((&byte, rest)) = rest.split_first() else {
                    break;
                };
                bytes.resize(bytes.len() + head as usize - 125, byte);
                data = rest;
            }
        }
    }
    bytes.resize(count * planes, 0);
    let at = |plane: usize, i: usize| bytes[plane * count + i];
    for (i, pixel) in pixels.data.iter_mut().enumerate() {
        *pixel = if planes == 4 {
            pack(at(1, i), at(2, i), at(3, i), at(0, i))
        } else {
            let alpha = mask.and_then(|mask| mask.get(i)).copied().unwrap_or(255);
            pack(at(0, i), at(1, i), at(2, i), alpha)
        };
    }
    Ok(pixels)
}
