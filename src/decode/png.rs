use super::{
    Error, Frame, Frames, Picture, Pixels, Result, broken,
    colour::{Samples, Space, Values},
    delay, room_for, stage,
};
use png::{BitDepth, BlendOp, DecodeOptions, Decoder, DisposeOp, Limits, Transformations};
use std::{io::Cursor, sync::Arc};

type Reader = png::Reader<Cursor<Arc<[u8]>>>;

fn open(data: Arc<[u8]>) -> Result<Reader> {
    let mut options = DecodeOptions::default();
    // A photo with one wrong bit is still a photo.
    options.set_ignore_checksums(true);
    options.set_skip_ancillary_crc_failures(true);
    options.set_ignore_text_chunk(true);
    let mut decoder = Decoder::new_with_options(Cursor::new(data), options);
    decoder.set_limits(Limits { bytes: usize::MAX });
    decoder.set_transformations(Transformations::EXPAND);
    decoder.read_info().map_err(broken)
}

pub fn read(data: Vec<u8>) -> Result<Picture> {
    let data: Arc<[u8]> = data.into();
    let mut reader = open(data.clone())?;
    let info = reader.info();
    let (width, height) = (info.width, info.height);
    let moves = info
        .animation_control
        .is_some_and(|control| control.num_frames > 1);
    let exif = info.exif_metadata.as_ref().map(|exif| exif.to_vec());
    if moves
        && let Ok(mut frames) = start(data.clone())
        && let Some(first) = frames.next()
    {
        return Ok(Picture::new("APNG", first.pixels).animated(data.to_vec(), start));
    }
    let pixels = next(&mut reader, width, height)?;
    Ok(Picture::new("PNG", pixels)
        .with_exif(exif.as_deref())
        .upright())
}

/// Reads what comes next, a frame or the only picture.
fn next(reader: &mut Reader, width: u32, height: u32) -> Result<Pixels> {
    let (colour, depth) = reader.output_color_type();
    let channels = colour.samples();
    let wide = depth == BitDepth::Sixteen;
    room_for(width, height, 4 + channels as u64)?;
    let size = reader.output_buffer_size().ok_or(Error::TooLarge)?;
    let mut bytes = vec![0; size];
    // What is missing at the end stays transparent.
    match reader.next_frame(&mut bytes) {
        Ok(_) => {}
        Err(png::DecodingError::IoError(_)) if bytes.iter().any(|&byte| byte != 0) => {}
        Err(error) => return Err(broken(error)),
    }
    let values = if wide {
        let words = bytes.as_chunks::<2>().0.iter();
        Values::Words(words.map(|&word| u16::from_be_bytes(word)).collect())
    } else {
        Values::Bytes(bytes)
    };
    let info = reader.info();
    let space = if let Some(coded) = info.coding_independent_code_points {
        Space::Coded {
            primaries: coded.color_primaries,
            transfer: coded.transfer_function,
        }
    } else if let Some(profile) = &info.icc_profile {
        Space::Icc(profile.to_vec())
    } else {
        Space::Srgb
    };
    Samples::new(width, height, channels, values, space).finish()
}

fn start(data: Arc<[u8]>) -> Result<Frames> {
    let mut reader = open(data)?;
    let info = reader.info();
    let control = info.animation_control.ok_or(Error::Unknown)?;
    let mut stage = stage::Stage::new(info.width, info.height)?;
    // A picture for programs that do not know about animations.
    if info.frame_control.is_none() {
        let (width, height) = (info.width, info.height);
        next(&mut reader, width, height)?;
    }
    let mut number = 0;
    Ok(Box::new(std::iter::from_fn(move || {
        if number == control.num_frames {
            return None;
        }
        if number > 0 {
            reader.next_frame_info().ok()?;
        }
        number += 1;
        let frame = *reader.info().frame_control.as_ref()?;
        let pixels = next(&mut reader, frame.width, frame.height).ok()?;
        let afterwards = match frame.dispose_op {
            DisposeOp::None => stage::Afterwards::Keep,
            DisposeOp::Previous if number > 1 => stage::Afterwards::Restore,
            _ => stage::Afterwards::Clear,
        };
        let blend = frame.blend_op == BlendOp::Over;
        let (left, top) = (frame.x_offset, frame.y_offset);
        // Zero stands for 100 here.
        let parts = if frame.delay_den == 0 {
            100
        } else {
            frame.delay_den as u64
        };
        Some(Frame {
            pixels: stage.show(&pixels, left, top, blend, afterwards),
            delay: delay(frame.delay_num as u64 * 1000 / parts),
        })
    })))
}
