//! One picture of AV1, through the interface that `rav1d` has in common with `dav1d`.

use super::{Error, Result, bmff::Codes, room_for};
use rav1d::{
    include::dav1d::{
        data::Dav1dData,
        dav1d::{Dav1dContext, Dav1dSettings},
        headers::{DAV1D_PIXEL_LAYOUT_I400, DAV1D_PIXEL_LAYOUT_I420, DAV1D_PIXEL_LAYOUT_I422},
        picture::Dav1dPicture,
    },
    src::lib::{
        dav1d_close, dav1d_data_create, dav1d_data_unref, dav1d_default_settings,
        dav1d_get_picture, dav1d_open, dav1d_picture_unref, dav1d_send_data,
    },
};
use rayon::prelude::*;
use std::{mem::MaybeUninit, ptr::NonNull};

/// Brightness and two differences of colour, or brightness alone.
pub struct Planes {
    pub width: usize,
    pub height: usize,
    /// Bits.
    pub depth: u32,
    /// By how much the colours are smaller, as a power of two.
    pub halved: (usize, usize),
    pub data: Vec<Vec<u16>>,
    pub codes: Codes,
}

impl Planes {
    pub fn new(width: usize, height: usize, like: &Self) -> Result<Self> {
        room_for(width as u32, height as u32, 12)?;
        let mut planes = Self {
            width,
            height,
            depth: like.depth,
            halved: like.halved,
            data: Vec::new(),
            codes: like.codes,
        };
        for plane in 0..like.data.len() {
            let (width, height) = planes.size(plane);
            planes.data.push(vec![0; width * height]);
        }
        Ok(planes)
    }

    pub fn size(&self, plane: usize) -> (usize, usize) {
        if plane == 0 {
            return (self.width, self.height);
        }
        let (x, y) = self.halved;
        ((self.width + x) >> x, (self.height + y) >> y)
    }

    /// Puts one tile of a large picture in its place.
    pub fn place(&mut self, tile: &Self, left: usize, top: usize) {
        if tile.halved != self.halved || tile.data.len() != self.data.len() {
            return;
        }
        for plane in 0..self.data.len() {
            let (x, y) = if plane == 0 { (0, 0) } else { self.halved };
            let (left, top) = (left >> x, top >> y);
            let (width, height) = self.size(plane);
            let (across, down) = tile.size(plane);
            let across = across.min(width.saturating_sub(left));
            for row in 0..down.min(height.saturating_sub(top)) {
                let from = &tile.data[plane][row * tile.size(plane).0..][..across];
                self.data[plane][(top + row) * width + left..][..across].copy_from_slice(from);
            }
        }
    }
}

pub struct Decoder(Option<Dav1dContext>);

// One thread at a time uses it.
unsafe impl Send for Decoder {}

struct Decoded(Dav1dPicture);

impl Drop for Decoded {
    fn drop(&mut self) {
        unsafe { dav1d_picture_unref(Some(NonNull::from(&mut self.0))) };
    }
}

impl Decoder {
    /// Zero threads are as many as the PC has.
    pub fn new(threads: i32) -> Result<Self> {
        let mut settings = MaybeUninit::<Dav1dSettings>::uninit();
        let mut context = None;
        let result = unsafe {
            dav1d_default_settings(NonNull::from(&mut settings).cast());
            let settings = settings.assume_init_mut();
            settings.n_threads = threads;
            // Every picture has to come out right after it went in.
            settings.max_frame_delay = 1;
            dav1d_open(
                Some(NonNull::from(&mut context)),
                Some(NonNull::from(settings)),
            )
        };
        check(result.0)?;
        Ok(Self(context))
    }

    pub fn decode(&mut self, data: &[u8]) -> Result<Planes> {
        let context = self.0;
        let next = || {
            let mut picture = Decoded(Dav1dPicture::default());
            let to = Some(NonNull::from(&mut picture.0));
            (unsafe { dav1d_get_picture(context, to) }.0 == 0).then_some(picture)
        };
        let mut last = None;
        let mut input = Dav1dData::default();
        let result = unsafe {
            let buffer = dav1d_data_create(Some(NonNull::from(&mut input)), data.len());
            if buffer.is_null() {
                return Err(Error::TooLarge);
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), buffer, data.len());
            loop {
                let result = dav1d_send_data(context, Some(NonNull::from(&mut input))).0;
                if result == 0 && input.sz == 0 {
                    break 0;
                }
                // It takes no more until it got rid of a picture.
                match next() {
                    Some(picture) => last = Some(picture),
                    None => break result,
                }
            }
        };
        unsafe { dav1d_data_unref(Some(NonNull::from(&mut input))) };
        check(result)?;
        // There can be coarse versions before the real one.
        while let Some(picture) = next() {
            last = Some(picture);
        }
        copy(&last.ok_or(Error::Damaged("no picture inside".into()))?.0)
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { dav1d_close(Some(NonNull::from(&mut self.0))) };
    }
}

fn check(result: i32) -> Result<()> {
    match result {
        0 => Ok(()),
        code => Err(Error::Damaged(format!("AV1 error {code}"))),
    }
}

fn copy(picture: &Dav1dPicture) -> Result<Planes> {
    let (count, halved) = match picture.p.layout {
        DAV1D_PIXEL_LAYOUT_I400 => (1, (0, 0)),
        DAV1D_PIXEL_LAYOUT_I420 => (3, (1, 1)),
        DAV1D_PIXEL_LAYOUT_I422 => (3, (1, 0)),
        _ => (3, (0, 0)),
    };
    let header = picture.seq_hdr.map(|header| unsafe { header.as_ref() });
    let mut planes = Planes {
        width: picture.p.w as usize,
        height: picture.p.h as usize,
        depth: picture.p.bpc as u32,
        halved,
        data: Vec::new(),
        codes: header.map_or(Codes::default(), |header| Codes {
            primaries: header.pri as u8,
            transfer: header.trc as u8,
            matrix: header.mtrx as u8,
            full: header.color_range != 0,
        }),
    };
    room_for(planes.width as u32, planes.height as u32, 12)?;
    for index in 0..count {
        let start = picture.data[index].ok_or(Error::Unknown)?;
        let start = start.as_ptr().cast::<u8>() as usize;
        let stride = picture.stride[index.min(1)];
        let (width, height) = planes.size(index);
        let mut plane = vec![0u16; width * height];
        let wide = planes.depth > 8;
        let rows = plane
            .par_chunks_mut(width.max(1))
            .enumerate()
            .with_min_len(64);
        rows.for_each(|(y, row)| {
            // The picture stays where it is as long as it is borrowed here, and it has that many
            // rows of that length.
            let from = start.wrapping_add_signed(stride * y as isize);
            if wide {
                let from = unsafe { std::slice::from_raw_parts(from as *const u16, width) };
                row.copy_from_slice(from);
            } else {
                let from = unsafe { std::slice::from_raw_parts(from as *const u8, width) };
                row.iter_mut()
                    .zip(from)
                    .for_each(|(to, &from)| *to = from as u16);
            }
        });
        planes.data.push(plane);
    }
    Ok(planes)
}
