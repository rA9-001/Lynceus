//! Pictures and files on the clipboard, in the forms other programs understand.

use crate::decode::{self, Pixels};
use rayon::prelude::*;
use std::{
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::{BI_BITFIELDS, BITMAPINFOHEADER, BITMAPV5HEADER, LCS_GM_IMAGES},
        System::{DataExchange::*, Memory::*, Ole::*},
        UI::Shell::{DROPFILES, DragQueryFileW, HDROP},
    },
    core::{Result, w},
};

struct Open;

impl Open {
    fn new(window: HWND) -> Result<Self> {
        // Another program may be looking at the clipboard right now.
        for _ in 0..10 {
            if unsafe { OpenClipboard(Some(window)) }.is_ok() {
                return Ok(Self);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        Err(windows::core::Error::from_thread())
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

/// Lets `fill` write the bytes, so that a large picture is not copied twice.
fn put(format: u32, length: usize, fill: impl FnOnce(&mut [u8])) -> Result<()> {
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, length)?;
        fill(std::slice::from_raw_parts_mut(
            GlobalLock(memory).cast(),
            length,
        ));
        let _ = GlobalUnlock(memory);
        // From here on, the memory belongs to the clipboard.
        SetClipboardData(format, Some(HANDLE(memory.0))).map(drop)
    }
}

fn put_bytes(format: u32, bytes: &[u8]) -> Result<()> {
    put(format, bytes.len(), |to| to.copy_from_slice(bytes))
}

fn bytes_of<T>(value: &T) -> &[u8] {
    unsafe { std::slice::from_raw_parts((&raw const *value).cast(), size_of::<T>()) }
}

/// The file list as Windows wants it: a header, the paths, and an empty one at the end.
fn drop_files(path: &Path) -> Vec<u8> {
    let header = DROPFILES {
        pFiles: size_of::<DROPFILES>() as u32,
        fWide: true.into(),
        ..Default::default()
    };
    let name = path.as_os_str().encode_wide().chain([0, 0]);
    let mut bytes = bytes_of(&header).to_vec();
    bytes.extend(name.flat_map(u16::to_le_bytes));
    bytes
}

/// Puts a picture on the clipboard, and the file it is in for programs that would rather have
/// that.
pub fn set_picture(window: HWND, pixels: &Pixels, file: Option<&Path>) -> Result<()> {
    let header = BITMAPV5HEADER {
        bV5Size: size_of::<BITMAPV5HEADER>() as u32,
        bV5Width: pixels.width as i32,
        bV5Height: pixels.height as i32,
        bV5Planes: 1,
        bV5BitCount: 32,
        bV5Compression: BI_BITFIELDS,
        bV5SizeImage: pixels.data.len() as u32 * 4,
        bV5RedMask: 0xFF_0000,
        bV5GreenMask: 0xFF00,
        bV5BlueMask: 0xFF,
        bV5AlphaMask: 0xFF00_0000,
        // "sRGB"
        bV5CSType: 0x7352_4742,
        bV5Intent: LCS_GM_IMAGES as u32,
        ..Default::default()
    };
    let _open = Open::new(window)?;
    unsafe { EmptyClipboard()? };
    if let Some(file) = file {
        put_bytes(CF_HDROP.0 as u32, &drop_files(file))?;
        let effect = RegisteredFormat::Effect.number();
        put_bytes(effect, &DROPEFFECT_COPY.0.to_le_bytes())?;
    }
    let start = size_of::<BITMAPV5HEADER>();
    put(CF_DIBV5.0 as u32, start + pixels.data.len() * 4, |bytes| {
        let (head, rest) = bytes.split_at_mut(start);
        head.copy_from_slice(bytes_of(&header));
        // The last line comes first.
        let lines = rest.par_chunks_mut(pixels.width as usize * 4).enumerate();
        lines.for_each(|(y, out)| {
            let row = pixels.row(pixels.height - 1 - y as u32);
            for (out, &pixel) in out.as_chunks_mut::<4>().0.iter_mut().zip(row) {
                *out = straight(pixel).to_le_bytes();
            }
        });
    })
}

/// Without alpha in the colours, as everybody else has it.
fn straight(pixel: u32) -> u32 {
    let alpha = pixel >> 24;
    if matches!(alpha, 0 | 255) {
        return pixel;
    }
    let part = |shift: u32| {
        let value = pixel >> shift & 0xFF;
        ((value * 255 + alpha / 2) / alpha).min(255) << shift
    };
    alpha << 24 | part(16) | part(8) | part(0)
}

pub fn set_text(window: HWND, text: &str) -> Result<()> {
    let _open = Open::new(window)?;
    unsafe { EmptyClipboard()? };
    let text = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes);
    put_bytes(CF_UNICODETEXT.0 as u32, &text.collect::<Vec<u8>>())
}

enum RegisteredFormat {
    Effect,
    Png,
}

impl RegisteredFormat {
    fn number(self) -> u32 {
        unsafe {
            RegisterClipboardFormatW(match self {
                Self::Effect => w!("Preferred DropEffect"),
                Self::Png => w!("PNG"),
            })
        }
    }
}

pub enum Found {
    Files(Vec<PathBuf>),
    /// The same as in a file, with the ending such a file would have.
    Picture(Vec<u8>, &'static str),
}

pub fn get(window: HWND) -> Option<Found> {
    let _open = Open::new(window).ok()?;
    let bytes = |format: u32| unsafe {
        let memory = HGLOBAL(GetClipboardData(format).ok()?.0);
        let start = GlobalLock(memory).cast::<u8>();
        if start.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(start, GlobalSize(memory)).to_vec();
        let _ = GlobalUnlock(memory);
        Some(bytes)
    };
    if let Ok(list) = unsafe { GetClipboardData(CF_HDROP.0 as u32) } {
        let files = paths(HDROP(list.0));
        if !files.is_empty() {
            return Some(Found::Files(files));
        }
    }
    // Browsers put this next to the bitmap, because not everybody reads alpha from a bitmap.
    if let Some(png) = bytes(RegisteredFormat::Png.number()) {
        return Some(Found::Picture(png, "png"));
    }
    let bitmap = bytes(CF_DIB.0 as u32)?;
    Some(Found::Picture(with_file_header(&bitmap)?, "bmp"))
}

/// What is on the clipboard is a bitmap file without its first 14 bytes.
fn with_file_header(bitmap: &[u8]) -> Option<Vec<u8>> {
    let number = |at: usize| Some(u32::from_le_bytes(*bitmap.get(at..)?.first_chunk()?));
    let (header, compression, colours) = (number(0)?, number(16)?, number(32)?);
    let bits = number(12)? >> 16;
    let short = header == size_of::<BITMAPINFOHEADER>() as u32;
    let masks = if short && compression == BI_BITFIELDS.0 {
        12
    } else {
        0
    };
    let palette = match (colours, bits) {
        (0, 1..=8) => 1 << bits,
        (colours, _) => colours.min(256),
    };
    let start = 14 + header + masks + palette * 4;
    let mut file = b"BM".to_vec();
    file.extend((bitmap.len() as u32 + 14).to_le_bytes());
    file.extend([0; 4]);
    file.extend(start.to_le_bytes());
    file.extend(bitmap);
    Some(file)
}

pub fn paths(list: HDROP) -> Vec<PathBuf> {
    let count = unsafe { DragQueryFileW(list, u32::MAX, None) };
    let path = |i| {
        let mut buffer = vec![0u16; unsafe { DragQueryFileW(list, i, None) } as usize + 1];
        let length = unsafe { DragQueryFileW(list, i, Some(&mut buffer)) };
        OsString::from_wide(&buffer[..length as usize]).into()
    };
    (0..count).map(path).collect()
}

/// The first of these files that looks like a picture, or just the first.
pub fn best(files: Vec<PathBuf>) -> Option<PathBuf> {
    let picture = files.iter().position(|path| decode::is_picture(path));
    files.into_iter().nth(picture.unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bitmap_becomes_a_file_again() {
        let header = BITMAPINFOHEADER {
            biSize: 40,
            biWidth: 2,
            biHeight: 1,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let mut bitmap = bytes_of(&header).to_vec();
        bitmap.extend([1, 2, 3, 0, 4, 5, 6, 0]);
        let file = with_file_header(&bitmap).unwrap();
        let picture = decode::read(file, Path::new("x.bmp"), 0, (9, 9)).unwrap();
        assert_eq!(picture.pixels.data, [0xFF03_0201, 0xFF06_0504]);
        assert_eq!(with_file_header(&bitmap[..20]), None);
    }

    #[test]
    fn alpha_is_taken_out_of_the_colours() {
        assert_eq!(straight(0xFF12_3456), 0xFF12_3456);
        assert_eq!(straight(0x8080_4000), 0x80FF_8000);
        assert_eq!(straight(0), 0);
    }

    #[test]
    fn pictures_are_preferred() {
        let files = ["notes.txt", "a.png", "b.jpg"].map(PathBuf::from).to_vec();
        assert_eq!(best(files).unwrap(), Path::new("a.png"));
        assert_eq!(best(vec!["x".into()]).unwrap(), Path::new("x"));
        assert_eq!(best(Vec::new()), None);
    }
}
