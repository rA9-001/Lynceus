//! Lists of drawing commands for Windows itself. Windows draws them.

use super::{Error, Picture, Pixels, Result, cut_short};
use windows::Win32::{
    Foundation::RECT,
    Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
        DeleteDC, DeleteEnhMetaFile, DeleteObject, ENHMETAHEADER, GdiFlush, GetEnhMetaFileHeader,
        HENHMETAFILE, MM_ANISOTROPIC, PlayEnhMetaFile, SelectObject, SetEnhMetaFileBits,
    },
    System::DataExchange::{METAFILEPICT, SetWinMetaFileBits},
};

struct Metafile(HENHMETAFILE);

impl Drop for Metafile {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteEnhMetaFile(Some(self.0));
        }
    }
}

pub fn read(data: &[u8], fit: (u32, u32)) -> Result<Picture> {
    let modern = data.get(40..44) == Some(b" EMF");
    let file = if modern {
        unsafe { SetEnhMetaFileBits(data) }
    } else {
        old(data).ok_or_else(cut_short)?
    };
    if file.is_invalid() {
        return Err(Error::Damaged("no metafile".into()));
    }
    let file = Metafile(file);
    let mut header = ENHMETAHEADER::default();
    let length = size_of::<ENHMETAHEADER>() as u32;
    unsafe { GetEnhMetaFileHeader(file.0, length, Some(&mut header)) };
    // In hundredths of a millimetre, and Windows has 96 pixels to an inch.
    let size = |start: i32, end: i32| ((end - start).abs() as f64 / 2540.0 * 96.0).max(1.0);
    let frame = header.rclFrame;
    let (width, height) = (size(frame.left, frame.right), size(frame.top, frame.bottom));
    // Lines stay sharp in every size, so it may as well fill the window.
    let zoom = (fit.0 as f64 / width)
        .min(fit.1 as f64 / height)
        .clamp(0.01, 8.0);
    let across = (width * zoom).round().max(1.0) as u32;
    let down = (height * zoom).round().max(1.0) as u32;

    let mut pixels = Pixels::new(across, down)?;
    draw(&file, &mut pixels).ok_or(Error::TooLarge)?;
    let mut picture = Picture::new(if modern { "EMF" } else { "WMF" }, pixels);
    picture.width = width.round() as u32;
    picture.height = height.round() as u32;
    Ok(picture)
}

/// Turns one from the time before 1993 into a modern one.
fn old(data: &[u8]) -> Option<HENHMETAFILE> {
    let word = |at: usize| Some(i16::from_le_bytes(*data.get(at..)?.first_chunk()?) as i32);
    let mut picture = METAFILEPICT {
        mm: MM_ANISOTROPIC.0,
        ..Default::default()
    };
    let content = if data.starts_with(b"\xD7\xCD\xC6\x9A") {
        // Has its size in front, and how many of those units make an inch.
        let inch = word(14)?.max(1);
        picture.xExt = (word(10)? - word(6)?).abs() * 2540 / inch;
        picture.yExt = (word(12)? - word(8)?).abs() * 2540 / inch;
        data.get(22..)?
    } else {
        data
    };
    Some(unsafe { SetWinMetaFileBits(content, None, Some(&picture)) })
}

fn draw(file: &Metafile, pixels: &mut Pixels) -> Option<()> {
    let (width, height) = (pixels.width as i32, pixels.height as i32);
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let context = CreateCompatibleDC(None);
        let before = SelectObject(context, bitmap.into());
        let drawn = std::slice::from_raw_parts_mut(bits.cast::<u32>(), pixels.data.len());
        // It was made for paper.
        drawn.fill(0xFFFF_FFFF);
        let whole = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        let _ = PlayEnhMetaFile(context, file.0, &whole);
        let _ = GdiFlush();
        for (to, from) in pixels.data.iter_mut().zip(drawn) {
            *to = *from | 0xFF00_0000;
        }
        SelectObject(context, before);
        let _ = DeleteDC(context);
        let _ = DeleteObject(bitmap.into());
    }
    pixels.opaque = true;
    Some(())
}
