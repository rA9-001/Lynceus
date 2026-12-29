//! What the camera wrote about a photo.

use super::Turn;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Exif {
    pub turn: Turn,
    pub camera: Option<String>,
    pub lens: Option<String>,
    /// "2026:12:29 14:03:59", without a time zone.
    pub taken: Option<String>,
    /// In seconds.
    pub exposure: Option<f64>,
    pub aperture: Option<f64>,
    pub iso: Option<u32>,
    /// In millimetres.
    pub focal_length: Option<f64>,
    /// Degrees north and east.
    pub place: Option<(f64, f64)>,
    pub software: Option<String>,
}

struct Tiff<'a> {
    data: &'a [u8],
    little: bool,
}

/// One value of a directory: its type, how many there are, and where they are.
#[derive(Clone, Copy)]
struct Entry {
    kind: u16,
    count: usize,
    at: usize,
}

impl Tiff<'_> {
    fn u16(&self, at: usize) -> Option<u16> {
        let bytes = *self.data.get(at..)?.first_chunk()?;
        Some(match self.little {
            true => u16::from_le_bytes(bytes),
            false => u16::from_be_bytes(bytes),
        })
    }

    fn u32(&self, at: usize) -> Option<u32> {
        let bytes = *self.data.get(at..)?.first_chunk()?;
        Some(match self.little {
            true => u32::from_le_bytes(bytes),
            false => u32::from_be_bytes(bytes),
        })
    }

    fn find(&self, directory: usize, tag: u16) -> Option<Entry> {
        let count = self.u16(directory)? as usize;
        let entries = (0..count).map(|i| directory + 2 + i * 12);
        let at = { entries }.find(|&at| self.u16(at) == Some(tag))?;
        let (kind, count) = (self.u16(at + 2)?, self.u32(at + 4)? as usize);
        let size = match kind {
            3 | 8 => 2,
            4 | 9 | 11 => 4,
            5 | 10 | 12 => 8,
            _ => 1,
        };
        // Up to four bytes are written in the directory itself.
        let at = match count.checked_mul(size)? {
            0..=4 => at + 8,
            _ => self.u32(at + 8)? as usize,
        };
        Some(Entry { kind, count, at })
    }

    fn number(&self, directory: usize, tag: u16) -> Option<u32> {
        let entry = self.find(directory, tag)?;
        match entry.kind {
            3 => self.u16(entry.at).map(u32::from),
            4 | 13 => self.u32(entry.at),
            _ => None,
        }
    }

    fn fraction(&self, entry: Entry, index: usize) -> Option<f64> {
        if !matches!(entry.kind, 5 | 10) || index >= entry.count {
            return None;
        }
        let at = entry.at + index * 8;
        let (above, below) = (self.u32(at)?, self.u32(at + 4)?);
        let value = above as f64 / below as f64;
        value.is_finite().then_some(value)
    }

    fn text(&self, directory: usize, tag: u16) -> Option<String> {
        let entry = self.find(directory, tag)?;
        let bytes = self.data.get(entry.at..)?.get(..entry.count.min(200))?;
        let bytes = bytes.split(|&byte| byte == 0).next()?;
        let text = String::from_utf8_lossy(bytes);
        let text = text.trim();
        (!text.is_empty() && !text.contains(char::is_control)).then(|| text.to_owned())
    }

    /// Degrees, minutes and seconds.
    fn angle(&self, directory: usize, tag: u16, negative: &str) -> Option<f64> {
        let entry = self.find(directory, tag)?;
        let part = |index| self.fraction(entry, index).unwrap_or(0.0);
        let angle = self.fraction(entry, 0)? + part(1) / 60.0 + part(2) / 3600.0;
        let side = self.text(directory, tag - 1)?;
        Some(if side.eq_ignore_ascii_case(negative) {
            -angle
        } else {
            angle
        })
    }
}

impl Exif {
    pub fn read(data: &[u8]) -> Option<Self> {
        // Some files have the name in front that JPEG needs, or the four bytes of HEIF.
        let start = data
            .windows(4)
            .take(16)
            .position(|w| w == b"II*\0" || w == b"MM\0*")?;
        let data = &data[start..];
        let little = data[0] == b'I';
        let tiff = Tiff { data, little };
        let main = tiff.u32(4)? as usize;
        let directory = |tag| tiff.number(main, tag).map(|at| at as usize);
        // Points at nothing if there is none, and nothing is found there.
        let detail = directory(0x8769).unwrap_or(usize::MAX / 2);
        let gps = directory(0x8825).unwrap_or(usize::MAX / 2);
        let fraction = |tag| {
            tiff.fraction(tiff.find(detail, tag)?, 0)
                .filter(|&v| v > 0.0)
        };
        let (make, model) = (tiff.text(main, 0x010F), tiff.text(main, 0x0110));
        Some(Self {
            turn: Turn::from_exif(tiff.number(main, 0x0112).unwrap_or(1)),
            camera: camera(make, model),
            lens: tiff.text(detail, 0xA434),
            taken: tiff
                .text(detail, 0x9003)
                .or_else(|| tiff.text(main, 0x0132)),
            exposure: fraction(0x829A),
            aperture: fraction(0x829D),
            iso: tiff.number(detail, 0x8827).filter(|&iso| iso > 0),
            focal_length: fraction(0x920A),
            place: tiff
                .angle(gps, 2, "S")
                .zip(tiff.angle(gps, 4, "W"))
                .filter(|&place| place != (0.0, 0.0)),
            software: tiff.text(main, 0x0131),
        })
    }
}

/// "Canon" and "Canon EOS R5" should not become "Canon Canon EOS R5".
pub fn camera(make: Option<String>, model: Option<String>) -> Option<String> {
    let (Some(make), Some(model)) = (&make, &model) else {
        return model.or(make);
    };
    let first = |text: &str| text.split(' ').next().unwrap_or_default().to_lowercase();
    if first(make) == first(model) {
        return Some(model.clone());
    }
    Some(format!("{make} {model}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A main directory with an orientation, a model and a directory for details with an exposure
    /// time.
    fn example() -> Vec<u8> {
        let mut data = b"Exif\0\0MM\0*\0\0\0\x08".to_vec();
        data.extend(b"\0\x03");
        data.extend(b"\x01\x10\0\x02\0\0\0\x07\0\0\0\x32");
        data.extend(b"\x01\x12\0\x03\0\0\0\x01\0\x06\0\0");
        data.extend(b"\x87\x69\0\x04\0\0\0\x01\0\0\0\x3A");
        data.extend(b"\0\0\0\0");
        data.extend(b"PENTAX\0\0");
        data.extend(b"\0\x01\x82\x9A\0\x05\0\0\0\x01\0\0\0\x4C\0\0\0\0");
        data.extend(b"\0\0\0\x01\0\0\0\xFA");
        data
    }

    #[test]
    fn values_are_found() {
        let exif = Exif::read(&example()).unwrap();
        assert_eq!(exif.turn, Turn::from_exif(6));
        assert_eq!(exif.camera.as_deref(), Some("PENTAX"));
        assert_eq!(exif.exposure, Some(0.004));
        assert_eq!((exif.iso, exif.place), (None, None));
    }

    #[test]
    fn damaged_data_is_survived() {
        let whole = example();
        for end in 0..whole.len() {
            Exif::read(&whole[..end]);
        }
        for at in 0..whole.len() {
            let mut data = whole.clone();
            data[at] = 0xFF;
            Exif::read(&data);
        }
    }

    #[test]
    fn the_maker_is_named_once() {
        let name = |make: &str, model: &str| camera(Some(make.into()), Some(model.into()));
        assert_eq!(name("Canon", "Canon EOS R5").unwrap(), "Canon EOS R5");
        assert_eq!(name("NIKON CORPORATION", "NIKON Z 8").unwrap(), "NIKON Z 8");
        assert_eq!(name("SONY", "ILCE-7M4").unwrap(), "SONY ILCE-7M4");
        assert_eq!(camera(None, Some("X".into())).unwrap(), "X");
    }
}
