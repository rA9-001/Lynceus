//! The decoders that are part of Windows. They read ICO, TIFF and JPEG XR, and whatever a
//! codec from the Store or from a camera maker adds. They also write all files.

#![allow(non_upper_case_globals)]

use super::{
    Error, Exif, Picture, Pixels, Result, Turn, broken,
    colour::{Samples, Space, Values},
    room_for,
};
use std::path::Path;
use windows::{
    Win32::{
        Foundation::GENERIC_WRITE,
        Graphics::Imaging::*,
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                StructuredStorage::{PROPBAG2, PropVariantToUInt32WithDefault},
            },
            Variant::VARIANT,
        },
        UI::Shell::SHCreateMemStream,
    },
    core::{GUID, HSTRING, Interface, w},
};

impl From<windows::core::Error> for Error {
    fn from(error: windows::core::Error) -> Self {
        broken(error.message())
    }
}

fn factory() -> Result<IWICImagingFactory> {
    unsafe {
        // The thread may have done so already.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        Ok(CoCreateInstance(
            &CLSID_WICImagingFactory,
            None,
            CLSCTX_INPROC_SERVER,
        )?)
    }
}

pub fn read(data: &[u8], page: usize, format: &'static str) -> Result<Picture> {
    let factory = factory()?;
    // A mouse cursor is an icon with another number in front.
    let icon;
    let data = if data.starts_with(b"\0\0\x02\0") {
        icon = [b"\0\0\x01\0", &data[4..]].concat();
        &icon
    } else {
        data
    };
    unsafe {
        let stream = SHCreateMemStream(Some(data)).ok_or(Error::TooLarge)?;
        let cached = WICDecodeMetadataCacheOnDemand;
        let decoder = factory.CreateDecoderFromStream(&stream, std::ptr::null(), cached)?;
        let pages = decoder.GetFrameCount()?.max(1) as usize;
        let page = page.min(pages - 1);
        let mut index = page as u32;
        if matches!(format, "ICO" | "CUR") {
            // The largest one first. That is the one people want to see.
            let mut sizes = Vec::new();
            for index in 0..pages as u32 {
                let (mut width, mut height) = (0, 0);
                decoder.GetFrame(index)?.GetSize(&mut width, &mut height)?;
                sizes.push((std::cmp::Reverse(width * height), index));
            }
            sizes.sort();
            index = sizes[page].1;
        }
        let frame = decoder.GetFrame(index)?;
        let pixels = pixels(&factory, &frame)?;
        let name = match format {
            "" => container(&decoder),
            format => format,
        };
        let mut picture = Picture::new(name, pixels).turned(orientation(&frame));
        (picture.page, picture.pages) = (page, pages);
        // The directory of a photo in TIFF has the same structure as EXIF data.
        if format == "TIFF" {
            picture.exif = Exif::read(data);
        }
        Ok(picture)
    }
}

unsafe fn container(decoder: &IWICBitmapDecoder) -> &'static str {
    let format = unsafe { decoder.GetContainerFormat() }.unwrap_or_default();
    match format {
        GUID_ContainerFormatBmp => "BMP",
        GUID_ContainerFormatPng => "PNG",
        GUID_ContainerFormatIco => "ICO",
        GUID_ContainerFormatJpeg => "JPEG",
        GUID_ContainerFormatTiff => "TIFF",
        GUID_ContainerFormatGif => "GIF",
        GUID_ContainerFormatWmp => "JPEG XR",
        GUID_ContainerFormatHeif => "HEIF",
        GUID_ContainerFormatWebp => "WebP",
        GUID_ContainerFormatRaw => "RAW",
        _ => "Windows",
    }
}

fn orientation(frame: &IWICBitmapFrameDecode) -> Turn {
    // TIFF has it in the file itself, and all others in a part called EXIF.
    let places = [
        w!("/ifd/{ushort=274}"),
        w!("/app1/ifd/{ushort=274}"),
        w!("/ifd/exif/{ushort=274}"),
    ];
    let value = unsafe { frame.GetMetadataQueryReader() }
        .ok()
        .and_then(|reader| {
            places.iter().find_map(|&place| unsafe {
                let mut value = Default::default();
                reader.GetMetadataByName(place, &mut value).ok()?;
                Some(PropVariantToUInt32WithDefault(&value, 1))
            })
        });
    Turn::from_exif(value.unwrap_or(1))
}

fn pixels(factory: &IWICImagingFactory, frame: &IWICBitmapFrameDecode) -> Result<Pixels> {
    unsafe {
        let (mut width, mut height) = (0, 0);
        frame.GetSize(&mut width, &mut height)?;
        room_for(width, height, 12)?;
        let format = frame.GetPixelFormat()?;
        let info: IWICPixelFormatInfo2 = factory.CreateComponentInfo(&format)?.cast()?;
        let channels = info.GetChannelCount()?;
        let bits = info.GetBitsPerPixel()? / channels.max(1);
        let light = info.GetNumericRepresentation()?;
        let is_light = light == WICPixelFormatNumericRepresentationFloat
            || light == WICPixelFormatNumericRepresentationFixed;
        let space = profile(factory, frame).map_or(Space::Srgb, Space::Icc);

        // Windows would convert the inks without looking at the profile.
        let inks = [GUID_WICPixelFormat32bppCMYK, GUID_WICPixelFormat64bppCMYK];
        let (to, size) = if inks.contains(&format) {
            (format, bits as usize / 8)
        } else if is_light {
            (GUID_WICPixelFormat128bppRGBAFloat, 4)
        } else if bits > 8 {
            (GUID_WICPixelFormat64bppRGBA, 2)
        } else {
            (GUID_WICPixelFormat32bppRGBA, 1)
        };
        let source = WICConvertBitmapSource(&to, frame)?;
        let stride = width * 4 * size as u32;
        let count = width as usize * height as usize * 4;
        // Windows takes no buffer of 4 GB or more at once.
        let copy = |buffer: *mut u8| -> Result<()> {
            let rows = ((1 << 30) / stride).max(1);
            for top in (0..height).step_by(rows as usize) {
                let rows = rows.min(height - top);
                let area = WICRect {
                    X: 0,
                    Y: top as i32,
                    Width: width as i32,
                    Height: rows as i32,
                };
                let start = buffer.add(top as usize * stride as usize);
                let part = std::slice::from_raw_parts_mut(start, rows as usize * stride as usize);
                source.CopyPixels(&area, stride, part)?;
            }
            Ok(())
        };
        let (values, space) = match size {
            1 => {
                let mut values = vec![0u8; count];
                copy(values.as_mut_ptr())?;
                (Values::Bytes(values), space)
            }
            2 => {
                let mut values = vec![0u16; count];
                copy(values.as_mut_ptr().cast())?;
                (Values::Words(values), space)
            }
            _ => {
                let mut values = vec![0f32; count];
                copy(values.as_mut_ptr().cast())?;
                (Values::Floats(values), Space::Linear)
            }
        };
        let mut samples = Samples::new(width, height, 4, values, space);
        samples.ink = inks.contains(&format);
        samples.finish()
    }
}

fn profile(factory: &IWICImagingFactory, frame: &IWICBitmapFrameDecode) -> Option<Vec<u8>> {
    unsafe {
        let mut count = 0;
        frame.GetColorContexts(&mut [], &mut count).ok()?;
        let contexts: Option<Vec<_>> = (0..count)
            .map(|_| factory.CreateColorContext().ok().map(Some))
            .collect();
        let mut contexts = contexts?;
        frame.GetColorContexts(&mut contexts, &mut count).ok()?;
        contexts.into_iter().flatten().find_map(|context| {
            if context.GetType().ok()? != WICColorContextProfile {
                return None;
            }
            let mut size = 0;
            // Fails and says how much it needs.
            let _ = context.GetProfileBytes(&mut [], &mut size);
            let mut bytes = vec![0; size as usize];
            context.GetProfileBytes(&mut bytes, &mut size).ok()?;
            Some(bytes)
        })
    }
}

/// What a copy can be saved as.
pub const SAVE_AS: &[(&str, &str)] = &[
    ("PNG", "png"),
    ("JPEG", "jpg"),
    ("TIFF", "tif"),
    ("BMP", "bmp"),
];

/// Writes the pixels into a new file. Which format that is follows from the ending.
pub fn save(pixels: &Pixels, path: &Path) -> Result<()> {
    let extension = super::extension(path);
    let format: GUID = match extension.as_str() {
        "jpg" | "jpeg" => GUID_ContainerFormatJpeg,
        "tif" | "tiff" => GUID_ContainerFormatTiff,
        "bmp" => GUID_ContainerFormatBmp,
        _ => GUID_ContainerFormatPng,
    };
    let factory = factory()?;
    unsafe {
        let premultiplied = factory.CreateBitmapFromMemory(
            pixels.width,
            pixels.height,
            &GUID_WICPixelFormat32bppPBGRA,
            pixels.width * 4,
            pixels.bytes(),
        )?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromFilename(&HSTRING::from(path), GENERIC_WRITE.0)?;
        let encoder = factory.CreateEncoder(&format, std::ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let (mut frame, mut options) = (None, None);
        encoder.CreateNewFrame(&mut frame, &mut options)?;
        let frame = frame.ok_or(Error::Unknown)?;
        if format == GUID_ContainerFormatJpeg
            && let Some(options) = &options
        {
            let mut name = windows::core::HSTRING::from("ImageQuality").to_vec();
            name.push(0);
            let option = PROPBAG2 {
                pstrName: windows::core::PWSTR(name.as_mut_ptr()),
                ..Default::default()
            };
            options.Write(1, &option, &VARIANT::from(0.92f32))?;
        }
        frame.Initialize(options.as_ref())?;
        frame.SetSize(pixels.width, pixels.height)?;
        // Not every format has alpha, and the encoder says what it would rather have.
        let mut wanted = match format {
            GUID_ContainerFormatJpeg | GUID_ContainerFormatBmp => GUID_WICPixelFormat24bppBGR,
            _ if pixels.opaque => GUID_WICPixelFormat24bppBGR,
            _ => GUID_WICPixelFormat32bppBGRA,
        };
        frame.SetPixelFormat(&mut wanted)?;
        let source: IWICBitmapSource = premultiplied.cast()?;
        let source = WICConvertBitmapSource(&wanted, &source)?;
        frame.WriteSource(&source, std::ptr::null())?;
        frame.Commit()?;
        encoder.Commit()?;
    }
    Ok(())
}
