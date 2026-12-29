//! Turns files into pixels.
//!
//! What a file is gets decided by its first bytes and not by its name, because a lot of pictures
//! have the wrong ending. Everything runs on threads of the loader, so nothing here may touch a
//! window.

mod av1;
mod bmff;
mod colour;
mod exif;
mod gif;
mod heif;
mod icns;
mod jpeg;
mod jxl;
mod metafile;
mod png;
mod psd;
mod raw;
mod simple;
mod stage;
mod svg;
mod webp;
mod wic;
mod zip;

pub use exif::Exif;
pub use svg::Drawing;
pub use wic::{SAVE_AS, save};

use rayon::prelude::*;
use std::{
    fmt, io,
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    sync::Arc,
    time::Duration,
};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    /// Nobody knows this format.
    Unknown,
    /// The file is not what it says it is, or it uses something that is not supported.
    Damaged(String),
    /// More pixels than there is memory for.
    TooLarge,
    File(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Unknown => f.write_str("unknown format"),
            Self::Damaged(why) => f.write_str(why),
            Self::TooLarge => f.write_str("too large"),
            Self::File(error) => error.fmt(f),
        }
    }
}

/// For the errors of the many decoders.
fn broken(error: impl fmt::Display) -> Error {
    Error::Damaged(error.to_string())
}

fn cut_short() -> Error {
    Error::Damaged("the file ends too early".into())
}

/// Blue, green, red and alpha in one number, multiplied by alpha: what Windows draws.
#[derive(Clone, Default)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u32>,
    pub opaque: bool,
}

impl Pixels {
    /// Transparent. Fails if there is not enough memory.
    pub fn new(width: u32, height: u32) -> Result<Self> {
        let length = room_for(width, height, 4)?;
        let mut data = Vec::new();
        // Comes from the system as zeros. Nothing is written until the decoder does it.
        if data.try_reserve_exact(length).is_ok() {
            data = vec![0; length];
        } else {
            return Err(Error::TooLarge);
        }
        Ok(Self {
            width,
            height,
            data,
            opaque: false,
        })
    }

    pub fn row(&self, y: u32) -> &[u32] {
        let width = self.width as usize;
        &self.data[y as usize * width..][..width]
    }

    pub fn bytes(&self) -> &[u8] {
        let length = self.data.len() * 4;
        unsafe { std::slice::from_raw_parts(self.data.as_ptr().cast(), length) }
    }

    pub fn bytes_mut(&mut self) -> &mut [u8] {
        let length = self.data.len() * 4;
        unsafe { std::slice::from_raw_parts_mut(self.data.as_mut_ptr().cast(), length) }
    }

    fn is_opaque(&self) -> bool {
        let opaque = |part: &[u32]| part.iter().fold(!0, |all, pixel| all & pixel) >> 24 == 255;
        self.data.par_chunks(65_536).all(opaque)
    }

    pub fn turned(&self, turn: Turn) -> Self {
        const BLOCK: usize = 64;
        if turn == Turn::default() {
            return self.clone();
        }
        let (width, height) = (self.width as usize, self.height as usize);
        let (out_width, out_height) = turn.size(self.width, self.height);
        let mut data = vec![0u32; self.data.len()];
        let columns = out_width.max(1) as usize;
        // Goes through the picture in blocks. One column after the other would leave the cache
        // at every pixel.
        let blocks = data.par_chunks_mut(columns * BLOCK).enumerate();
        blocks.for_each(|(block, rows)| {
            for left in (0..columns).step_by(BLOCK) {
                for (row, out) in rows.chunks_mut(columns).enumerate() {
                    let y = block * BLOCK + row;
                    let right = (left + BLOCK).min(columns);
                    // Where the first pixel comes from, and how far the next one is.
                    let (from_x, from_y, step) = match turn.quarters {
                        0 => (left, y, 1),
                        1 => (y, height - 1 - left, -(width as isize)),
                        2 => (width - 1 - left, height - 1 - y, -1),
                        _ => (width - 1 - y, left, width as isize),
                    };
                    let (from_x, step) = match turn.mirrored {
                        true if turn.quarters.is_multiple_of(2) => (width - 1 - from_x, -step),
                        true => (width - 1 - from_x, step),
                        false => (from_x, step),
                    };
                    let mut from = (from_y * width + from_x) as isize;
                    for out in &mut out[left..right] {
                        *out = self.data[from as usize];
                        from += step;
                    }
                }
            }
        });
        Self {
            width: out_width,
            height: out_height,
            data,
            opaque: self.opaque,
        }
    }

    fn cropped(&self, x: u32, y: u32, width: u32, height: u32) -> Self {
        let rows = (y..y + height).map(|y| &self.row(y)[x as usize..][..width as usize]);
        Self {
            width,
            height,
            data: rows.flatten().copied().collect(),
            opaque: self.opaque,
        }
    }
}

/// How many pixels that is, if so many can be held with that number of bytes for each.
fn room_for(width: u32, height: u32, bytes: u64) -> Result<usize> {
    let pixels = width as u64 * height as u64;
    if pixels == 0 {
        return Err(Error::Damaged("the picture has no pixels".into()));
    }
    // The decoder needs as much again, and the PC needs some to stay usable.
    let small = pixels
        .checked_mul(bytes)
        .is_some_and(|size| size <= 1 << 28 || size < crate::memory::available() / 5 * 2);
    if small {
        Ok(pixels as usize)
    } else {
        Err(Error::TooLarge)
    }
}

/// First mirrored from left to right if at all, and then turned clockwise.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Turn {
    pub quarters: u8,
    pub mirrored: bool,
}

impl Turn {
    /// The orientation as it is written in EXIF.
    pub fn from_exif(orientation: u32) -> Self {
        let (quarters, mirrored) = match orientation {
            2 => (0, true),
            3 => (2, false),
            4 => (2, true),
            5 => (3, true),
            6 => (1, false),
            7 => (1, true),
            8 => (3, false),
            _ => (0, false),
        };
        Self { quarters, mirrored }
    }

    pub fn right(self, quarters: u8) -> Self {
        let quarters = (self.quarters + quarters) % 4;
        Self { quarters, ..self }
    }

    /// Mirrors what is seen now, from left to right.
    pub fn flipped(self) -> Self {
        Self {
            quarters: (4 - self.quarters) % 4,
            mirrored: !self.mirrored,
        }
    }

    pub fn size(self, width: u32, height: u32) -> (u32, u32) {
        if self.quarters % 2 == 1 {
            (height, width)
        } else {
            (width, height)
        }
    }
}

pub struct Frame {
    pub pixels: Pixels,
    pub delay: Duration,
}

/// Ends after the last frame.
pub type Frames = Box<dyn Iterator<Item = Frame>>;

/// Something that moves. Can be started from the beginning as often as needed.
#[derive(Clone)]
pub struct Animation {
    data: Arc<[u8]>,
    start: fn(Arc<[u8]>) -> Result<Frames>,
}

impl Animation {
    pub fn frames(&self) -> Frames {
        let frames = (self.start)(self.data.clone());
        frames.unwrap_or_else(|_| Box::new(std::iter::empty()))
    }

    /// How much memory the file takes.
    pub fn size(&self) -> usize {
        self.data.len()
    }
}

/// How long a frame stays. Browsers do the same, and everybody made their GIFs for browsers.
fn delay(milliseconds: u64) -> Duration {
    Duration::from_millis(if milliseconds <= 10 {
        100
    } else {
        milliseconds
    })
}

/// Everything there is to know about an opened file.
pub struct Picture {
    pub pixels: Arc<Pixels>,
    /// What 100 % means. A drawing has more pixels than that if it was enlarged.
    pub width: u32,
    pub height: u32,
    pub format: &'static str,
    /// Which of them this is, and how many there are.
    pub page: usize,
    pub pages: usize,
    pub exif: Option<Exif>,
    pub animation: Option<Animation>,
    pub drawing: Option<Arc<Drawing>>,
}

impl Picture {
    fn new(format: &'static str, pixels: Pixels) -> Self {
        Self {
            width: pixels.width,
            height: pixels.height,
            pixels: Arc::new(pixels),
            format,
            page: 0,
            pages: 1,
            exif: None,
            animation: None,
            drawing: None,
        }
    }

    fn with_exif(mut self, exif: Option<&[u8]>) -> Self {
        self.exif = exif.and_then(Exif::read);
        self
    }

    /// The camera was held like that.
    fn turned(mut self, turn: Turn) -> Self {
        if turn != Turn::default() {
            let pixels = self.pixels.turned(turn);
            (self.width, self.height) = turn.size(self.width, self.height);
            self.pixels = Arc::new(pixels);
        }
        self
    }

    /// As it says in the EXIF data.
    fn upright(self) -> Self {
        let turn = self.exif.as_ref().map(|exif| exif.turn);
        self.turned(turn.unwrap_or_default())
    }

    fn animated(mut self, data: Vec<u8>, start: fn(Arc<[u8]>) -> Result<Frames>) -> Self {
        let data = data.into();
        self.animation = Some(Animation { data, start });
        self
    }

    /// How much memory it takes.
    pub fn size(&self) -> usize {
        let animation = self.animation.as_ref().map_or(0, Animation::size);
        self.pixels.data.len() * 4 + animation
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Jpeg,
    Png,
    Gif,
    WebP,
    Jxl,
    Heif,
    Svg,
    Raw,
    Jpeg2000,
    Dds,
    Psd,
    Icns,
    Zip,
    Metafile,
    Simple(simple::Kind),
    /// Windows knows how.
    Windows(&'static str),
}

/// What cameras write. Most of it looks like a TIFF from the outside.
pub const RAW: &[&str] = &[
    "3fr", "arw", "cr2", "cr3", "crw", "dcr", "dng", "erf", "fff", "iiq", "kdc", "mef", "mos",
    "mrw", "nef", "nrw", "orf", "pef", "raf", "raw", "rw2", "rwl", "sr2", "srf", "srw", "x3f",
];

/// All the others.
pub const OTHERS: &[&str] = &[
    "apng", "avif", "avifs", "bmp", "bw", "cur", "dds", "dib", "emf", "exr", "ff", "gif", "hdp",
    "hdr", "heic", "heics", "heif", "heifs", "hif", "icns", "ico", "iris", "j2c", "j2k", "jfif",
    "jp2", "jpc", "jpe", "jpeg", "jpf", "jpg", "jph", "jpx", "jxl", "jxr", "kra", "ora", "otb",
    "pam", "pbm", "pcx", "pfm", "pgm", "png", "pnm", "ppm", "psb", "psd", "qoi", "rgb", "rgba",
    "rle", "sgi", "svg", "svgz", "tga", "tif", "tiff", "wbmp", "wdp", "webp", "wmf", "xbm", "xpm",
];

/// Whether the name of a file says that it is a picture.
pub fn is_picture(name: &Path) -> bool {
    let extension = extension(name);
    let extension = extension.as_str();
    OTHERS.binary_search(&extension).is_ok() || RAW.binary_search(&extension).is_ok()
}

fn extension(name: &Path) -> String {
    let extension = name.extension().unwrap_or_default();
    extension.to_string_lossy().to_ascii_lowercase()
}

fn sniff(data: &[u8], extension: &str) -> Option<Kind> {
    let at = |offset: usize, magic: &[u8]| data.get(offset..).is_some_and(|d| d.starts_with(magic));
    let starts = |magic: &[u8]| data.starts_with(magic);
    if starts(b"\xFF\xD8\xFF") {
        return Some(Kind::Jpeg);
    }
    if starts(b"\x89PNG\r\n\x1A\n") {
        return Some(Kind::Png);
    }
    if starts(b"GIF8") {
        return Some(Kind::Gif);
    }
    if starts(b"RIFF") && at(8, b"WEBP") {
        return Some(Kind::WebP);
    }
    if starts(b"\xFF\x0A") || starts(b"\0\0\0\x0CJXL ") {
        return Some(Kind::Jxl);
    }
    if starts(b"\0\0\0\x0CjP  ") || starts(b"\xFF\x4F\xFF\x51") {
        return Some(Kind::Jpeg2000);
    }
    if at(4, b"ftyp") && !at(8, b"crx ") {
        return Some(Kind::Heif);
    }
    if starts(b"8BPS") {
        return Some(Kind::Psd);
    }
    if starts(b"DDS ") {
        return Some(Kind::Dds);
    }
    if starts(b"icns") {
        return Some(Kind::Icns);
    }
    if starts(b"PK\x03\x04") {
        return Some(Kind::Zip);
    }
    if starts(b"\xD7\xCD\xC6\x9A") || starts(b"\x01\0\x09\0\0\x03") || at(40, b" EMF") {
        return Some(Kind::Metafile);
    }
    if starts(b"II\xBC") {
        return Some(Kind::Windows("JPEG XR"));
    }
    let is_tiff = [b"II*\0", b"MM\0*", b"II+\0", b"MM\0+"]
        .iter()
        .any(|magic| starts(*magic));
    if is_tiff && !RAW.contains(&extension) {
        return Some(Kind::Windows("TIFF"));
    }
    if let Some(kind) = simple::sniff(data, extension) {
        return Some(Kind::Simple(kind));
    }
    if is_tiff || raw::is_raw(data) {
        return Some(Kind::Raw);
    }
    if starts(b"\0\0\x01\0") {
        return Some(Kind::Windows("ICO"));
    }
    if starts(b"\0\0\x02\0") && extension != "tga" {
        return Some(Kind::Windows("CUR"));
    }
    if svg::is_svg(data, extension) {
        return Some(Kind::Svg);
    }
    // Has no beginning to recognise it by.
    if extension == "tga" || data.ends_with(b"TRUEVISION-XFILE.\0") {
        return Some(Kind::Simple(simple::Kind::Tga));
    }
    None
}

/// Opens one page of a file. `fit` is how much there is room for, for everything that can be had
/// in more than one size.
pub fn open(path: &Path, page: usize, fit: (u32, u32)) -> Result<Picture> {
    let data = std::fs::read(path).map_err(Error::File)?;
    read(data, path, page, fit)
}

pub fn read(data: Vec<u8>, name: &Path, page: usize, fit: (u32, u32)) -> Result<Picture> {
    let extension = extension(name);
    let kind = sniff(&data, &extension);
    // Windows gets a try at whatever fails or is unknown. It may have a codec for it, and its
    // decoders forgive other mistakes. An animation is worth no second reading.
    let second = match kind {
        Some(Kind::Windows(_) | Kind::Svg | Kind::Metafile) => None,
        _ if data.len() > 200 << 20 => None,
        _ => Some(data.clone()),
    };
    let first = match kind {
        Some(kind) => guard(|| decode(kind, data, name, page, fit)),
        None => Err(Error::Unknown),
    };
    let error = match first {
        Err(error) if !matches!(error, Error::TooLarge) => error,
        done => return done,
    };
    let format = kind.map_or("", |kind| kind.name());
    let second = second.and_then(|data| wic::read(&data, page, format).ok());
    second.ok_or(error)
}

/// A decoder that panics has met a damaged file. That must not end the program.
fn guard<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    let result = catch_unwind(AssertUnwindSafe(work));
    result.unwrap_or_else(|_| Err(Error::Damaged("the file is damaged".into())))
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Jpeg => "JPEG",
            Self::Png => "PNG",
            Self::Gif => "GIF",
            Self::WebP => "WebP",
            Self::Jxl => "JPEG XL",
            Self::Heif => "HEIF",
            Self::Svg => "SVG",
            Self::Raw => "RAW",
            Self::Jpeg2000 => "JPEG 2000",
            Self::Dds => "DDS",
            Self::Psd => "PSD",
            Self::Icns => "ICNS",
            Self::Zip => "ZIP",
            Self::Metafile => "WMF",
            Self::Simple(kind) => kind.name(),
            Self::Windows(name) => name,
        }
    }
}

fn decode(kind: Kind, data: Vec<u8>, name: &Path, page: usize, fit: (u32, u32)) -> Result<Picture> {
    match kind {
        Kind::Jpeg => jpeg::read(&data),
        Kind::Png => png::read(data),
        Kind::Gif => gif::read(data),
        Kind::WebP => webp::read(data),
        Kind::Jxl => jxl::read(data),
        Kind::Heif => heif::read(data),
        Kind::Svg => svg::read(&data, name, fit),
        Kind::Raw => raw::read(&data),
        Kind::Jpeg2000 => simple::jpeg2000(&data),
        Kind::Dds => simple::dds(&data),
        Kind::Psd => psd::read(&data),
        Kind::Icns => icns::read(&data, page),
        Kind::Zip => zip::read(&data),
        Kind::Metafile => metafile::read(&data, fit),
        Kind::Simple(kind) => simple::read(kind, &data),
        Kind::Windows(format) => wic::read(&data, page, format)
            .or_else(|error| simple::second_try(format, &data).map_err(|_| error)),
    }
}

/// Numbers with the largest byte first, as most formats have them.
fn be16(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(*data.get(at..)?.first_chunk()?))
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*data.get(at..)?.first_chunk()?))
}

fn be64(data: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(*data.get(at..)?.first_chunk()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three pixels wide and two high, numbered from the top left.
    fn six() -> Pixels {
        Pixels {
            width: 3,
            height: 2,
            data: (1..=6).collect(),
            opaque: false,
        }
    }

    #[test]
    fn the_lists_of_endings_are_sorted() {
        assert!(RAW.is_sorted() && OTHERS.is_sorted());
        assert!(is_picture(Path::new("Holiday.JPG")) && is_picture(Path::new("x.cr3")));
        assert!(!is_picture(Path::new("notes.txt")) && !is_picture(Path::new("jpg")));
    }

    #[test]
    fn all_eight_ways_to_hold_a_camera() {
        let seen = |orientation| six().turned(Turn::from_exif(orientation)).data;
        assert_eq!(seen(1), [1, 2, 3, 4, 5, 6]);
        assert_eq!(seen(2), [3, 2, 1, 6, 5, 4]);
        assert_eq!(seen(3), [6, 5, 4, 3, 2, 1]);
        assert_eq!(seen(4), [4, 5, 6, 1, 2, 3]);
        assert_eq!(seen(5), [1, 4, 2, 5, 3, 6]);
        assert_eq!(seen(6), [4, 1, 5, 2, 6, 3]);
        assert_eq!(seen(7), [6, 3, 5, 2, 4, 1]);
        assert_eq!(seen(8), [3, 6, 2, 5, 1, 4]);
    }

    #[test]
    fn turning_and_flipping_follow_what_is_seen() {
        for orientation in 1..=8 {
            let turn = Turn::from_exif(orientation);
            let seen = six().turned(turn);
            let right = seen.turned(Turn::default().right(1));
            assert_eq!(six().turned(turn.right(1)).data, right.data);
            let flipped = seen.turned(Turn::default().flipped());
            assert_eq!(six().turned(turn.flipped()).data, flipped.data);
            assert_eq!(turn.flipped().flipped(), turn);
        }
    }

    #[test]
    fn a_large_picture_is_turned_like_a_small_one() {
        let pixels = Pixels {
            width: 300,
            height: 170,
            data: (0..300 * 170).collect(),
            opaque: false,
        };
        let turned = pixels.turned(Turn::default().right(1));
        assert_eq!((turned.width, turned.height), (170, 300));
        for (x, y) in [(0, 0), (169, 299), (64, 128), (100, 63)] {
            assert_eq!(turned.row(y)[x as usize], pixels.row(169 - x)[y as usize]);
        }
    }

    #[test]
    fn nothing_makes_it_crash() {
        let beginnings: &[&[u8]] = &[
            b"\xFF\xD8\xFF\xE0",
            b"\x89PNG\r\n\x1A\n",
            b"GIF89a",
            b"RIFF\0\0\0\0WEBPVP8 ",
            b"\xFF\x0A",
            b"\0\0\0\x0CjP  ",
            b"\0\0\0\x10ftypavif\0\0\0\0",
            b"8BPS\0\x01",
            b"DDS ",
            b"icns",
            b"PK\x03\x04",
            b"\xD7\xCD\xC6\x9A",
            b"II\xBC\x01",
            b"II*\0\x08\0\0\0",
            b"P6 9 9 ",
            b"qoif",
            b"BM",
            b"\0\0\x01\0\x01\0",
            b"<svg",
            b"/* XPM */",
            b"\x76\x2F\x31\x01",
        ];
        for beginning in beginnings {
            for filler in [0u8, 1, 0x7F, 0xFF] {
                let mut data = beginning.to_vec();
                data.resize(400, filler);
                for length in [beginning.len(), 60, 400] {
                    let part = data[..length.max(beginning.len())].to_vec();
                    let _ = read(part, Path::new("x.dat"), 0, (100, 100));
                }
            }
        }
        assert!(read(Vec::new(), Path::new("x.jpg"), 0, (100, 100)).is_err());
    }

    #[test]
    fn what_is_saved_can_be_opened_again() {
        let mut pixels = Pixels::new(5, 3).unwrap();
        pixels.data.fill(0xFF20_4080);
        pixels.opaque = true;
        for (_, extension) in SAVE_AS {
            let name = format!("lynceus-save-{}.{extension}", std::process::id());
            let path = std::env::temp_dir().join(name);
            save(&pixels, &path).unwrap();
            let picture = open(&path, 0, (100, 100)).unwrap();
            std::fs::remove_file(&path).unwrap();
            assert_eq!((picture.width, picture.height), (5, 3), "{extension}");
            let near = |shift: u32| {
                let part = |pixel: u32| (pixel >> shift & 0xFF) as u8;
                part(picture.pixels.data[7]).abs_diff(part(0xFF20_4080)) < 4
            };
            assert!(near(24) && near(16) && near(8) && near(0), "{extension}");
        }
    }
}
