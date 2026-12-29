//! Drawing programs that pack everything into a ZIP file put a finished picture into it.

use super::{Error, Picture, Result, broken, cut_short, png};

const FINISHED: &[(&str, &str)] = &[
    ("mergedimage.png", "OpenRaster"),
    ("preview.png", "Krita"),
    ("previews/preview.png", "Sketch"),
    ("QuickLook/Thumbnail.png", "Procreate"),
    ("Thumbnails/thumbnail.png", "OpenDocument"),
];

pub fn read(data: &[u8]) -> Result<Picture> {
    for &(name, mut format) in FINISHED {
        if let Some(content) = find(data, name)? {
            let krita = b"mimetypeapplication/x-krita";
            if data
                .windows(krita.len())
                .take(200)
                .any(|part| part == krita)
            {
                format = "Krita";
            }
            let mut picture = png::read(content)?;
            picture.format = format;
            return Ok(picture);
        }
    }
    Err(Error::Unknown)
}

fn le(data: &[u8], at: usize, bytes: usize) -> Option<usize> {
    let bytes = data.get(at..)?.get(..bytes)?;
    Some(
        bytes
            .iter()
            .rev()
            .fold(0, |all, &byte| all << 8 | byte as usize),
    )
}

/// Looks into the directory at the end of the file.
fn find(data: &[u8], wanted: &str) -> Result<Option<Vec<u8>>> {
    let last = data.len().saturating_sub(65_557);
    let end = data[last..]
        .windows(4)
        .rposition(|part| part == b"PK\x05\x06");
    let mut at = le(data, last + end.ok_or_else(cut_short)? + 16, 4).ok_or_else(cut_short)?;
    let mut entry = || {
        data.get(at..)?.strip_prefix(b"PK\x01\x02")?;
        let field = |offset, bytes| le(data, at + offset, bytes);
        let (method, size, full) = (field(10, 2)?, field(20, 4)?, field(24, 4)?);
        let (name, place) = (field(28, 2)?, field(42, 4)?);
        let title = data.get(at + 46..)?.get(..name)?;
        at += 46 + name + field(30, 2)? + field(32, 2)?;
        Some((title, method, size, full, place))
    };
    let found = std::iter::from_fn(&mut entry).find(|entry| entry.0 == wanted.as_bytes());
    let Some((_, method, size, full, place)) = found else {
        return Ok(None);
    };
    let content = || {
        // The lengths here can be others than in the directory.
        let skip = 30 + le(data, place + 26, 2)? + le(data, place + 28, 2)?;
        data.get(place + skip..)?.get(..size)
    };
    let content = content().ok_or_else(cut_short)?;
    match method {
        0 => Ok(Some(content.to_vec())),
        8 => {
            let limit = full.min(1 << 30);
            let content = miniz_oxide::inflate::decompress_to_vec_with_limit(content, limit);
            content.map(Some).map_err(broken)
        }
        _ => Err(Error::Damaged("unknown compression".into())),
    }
}
