use super::{
    Error, Frame, Frames, Picture, Result, broken,
    colour::{Samples, Space, Values},
    cut_short, delay, room_for,
};
use jxl::api::{
    Endianness, Event, ExtraChannel, JxlAuxBoxType, JxlColorEncoding, JxlColorProfile,
    JxlColorType, JxlDataFormat, JxlDecoder, JxlDecoderOptions, JxlOutputBuffer, JxlParallelRunner,
    JxlParallelRunnerFun, JxlPixelFormat, JxlPrimaries, JxlTransferFunction, ProfileLevel,
};
use rayon::prelude::*;
use std::sync::Arc;

/// Works on all parts of a picture at once.
struct Everybody;

impl JxlParallelRunner for Everybody {
    fn run(&mut self, count: usize, work: &JxlParallelRunnerFun<'_>) -> jxl::error::Result<()> {
        (0..count).into_par_iter().try_for_each(work)
    }

    fn num_threads(&self) -> usize {
        rayon::current_num_threads()
    }
}

struct Reader {
    decoder: JxlDecoder,
    data: Arc<[u8]>,
    position: usize,
    width: u32,
    height: u32,
    channels: usize,
    wide: bool,
    premultiplied: bool,
    moves: bool,
}

impl Reader {
    fn new(data: Arc<[u8]>) -> Result<Self> {
        let mut options = JxlDecoderOptions::default();
        options.max_profile_level = ProfileLevel::Main10;
        options.request_aux_boxes = vec![JxlAuxBoxType::EXIF];
        let mut reader = Self {
            decoder: JxlDecoder::new(options),
            data,
            position: 0,
            width: 0,
            height: 0,
            channels: 3,
            wide: false,
            premultiplied: false,
            moves: false,
        };
        while !matches!(reader.step(None)?, Event::BasicInfo) {}
        reader.prepare()?;
        Ok(reader)
    }

    fn step(&mut self, buffer: Option<&mut [JxlOutputBuffer]>) -> Result<Event> {
        let mut input = &self.data[self.position..];
        let event = self
            .decoder
            .process(&mut input, buffer, Some(&mut Everybody));
        self.position = self.data.len() - input.len();
        match event.map_err(broken)? {
            Event::NeedMoreInput { .. } => Err(cut_short()),
            event => Ok(event),
        }
    }

    fn prepare(&mut self) -> Result<()> {
        let info = self.decoder.basic_info().ok_or(Error::Unknown)?;
        (self.width, self.height) = (info.size.0 as u32, info.size.1 as u32);
        self.moves = info.animation.is_some();
        let mut extra = info.extra_channels.iter();
        let alpha = extra.find(|channel| channel.ec_type == ExtraChannel::Alpha);
        self.premultiplied = alpha.is_some_and(|channel| channel.alpha_associated);
        self.wide = info.bit_depth.bits_per_sample() > 8;
        let count = info.extra_channels.len();
        let profile = self.decoder.embedded_color_profile();
        let grey = match profile {
            Some(JxlColorProfile::Simple(encoding)) => {
                matches!(encoding, JxlColorEncoding::GrayscaleColorSpace { .. })
            }
            _ => false,
        };
        let (color_type, channels) = match (grey, alpha.is_some()) {
            (true, false) => (JxlColorType::Grayscale, 1),
            (true, true) => (JxlColorType::GrayscaleAlpha, 2),
            (false, false) => (JxlColorType::Rgb, 3),
            (false, true) => (JxlColorType::Rgba, 4),
        };
        self.channels = channels;
        room_for(self.width, self.height, 4 + channels as u64 * 2)?;
        let format = if self.wide {
            JxlDataFormat::U16 {
                endianness: Endianness::LittleEndian,
                bit_depth: 16,
            }
        } else {
            JxlDataFormat::U8 { bit_depth: 8 }
        };
        let format = JxlPixelFormat {
            color_type,
            color_data_format: Some(format),
            extra_channel_format: vec![None; count],
        };
        self.decoder.set_pixel_format(format).map_err(broken)
    }

    fn frame(&mut self) -> Result<Option<Frame>> {
        loop {
            match self.step(None)? {
                Event::FrameHeader => break,
                Event::Complete => return Ok(None),
                _ => {}
            }
        }
        let time = self
            .decoder
            .frame_header()
            .and_then(|header| header.duration);
        let size = if self.wide { 2 } else { 1 };
        let line = self.width as usize * self.channels * size;
        let height = self.height as usize;
        // The decoder wants numbers of two bytes where such numbers may be.
        let mut words = vec![0u16; (line * height).div_ceil(2)];
        let bytes = unsafe {
            std::slice::from_raw_parts_mut(words.as_mut_ptr().cast::<u8>(), words.len() * 2)
        };
        let mut buffer = [JxlOutputBuffer::new(bytes, height, line)];
        let last = loop {
            match self.step(Some(&mut buffer)) {
                Ok(Event::FrameComplete { .. }) => break Ok(()),
                Ok(Event::Complete) => return Ok(None),
                Ok(_) => {}
                Err(error) => {
                    // Shows how far it got.
                    let some = self.decoder.flush_pixels(&mut buffer, Some(&mut Everybody));
                    break if some.is_ok_and(|some| some) {
                        Ok(())
                    } else {
                        Err(error)
                    };
                }
            }
        };
        last?;
        let values = if self.wide {
            Values::Words(words)
        } else {
            let mut bytes = Vec::with_capacity(line * height);
            words
                .iter()
                .for_each(|word| bytes.extend(word.to_ne_bytes()));
            Values::Bytes(bytes)
        };
        let space = self.space();
        let mut samples = Samples::new(self.width, self.height, self.channels, values, space);
        samples.premultiplied = self.premultiplied;
        Ok(Some(Frame {
            pixels: samples.finish()?,
            delay: delay(time.unwrap_or(0.0) as u64),
        }))
    }

    fn space(&self) -> Space {
        let Some(profile) = self.decoder.output_color_profile() else {
            return Space::Srgb;
        };
        let encoding = match profile {
            JxlColorProfile::Simple(encoding) => encoding,
            JxlColorProfile::Icc(profile) => return Space::Icc(profile.clone()),
        };
        let (primaries, transfer) = match encoding {
            JxlColorEncoding::RgbColorSpace {
                primaries,
                transfer_function,
                ..
            } => (Some(primaries), transfer_function),
            JxlColorEncoding::GrayscaleColorSpace {
                transfer_function, ..
            } => (None, transfer_function),
            JxlColorEncoding::XYB { .. } => return Space::Srgb,
        };
        let transfer = match transfer {
            JxlTransferFunction::SRGB | JxlTransferFunction::BT709 => 13,
            JxlTransferFunction::Linear => 8,
            JxlTransferFunction::PQ => 16,
            JxlTransferFunction::HLG => 18,
            _ => 0,
        };
        let primaries = match primaries {
            None | Some(JxlPrimaries::SRGB) => 1,
            Some(JxlPrimaries::BT2100) => 9,
            Some(JxlPrimaries::P3) => 12,
            _ => 0,
        };
        if transfer > 0 && primaries > 0 {
            return Space::Coded {
                primaries,
                transfer,
            };
        }
        let icc = profile.try_as_icc().map(|profile| profile.into_owned());
        icc.map_or(Space::Srgb, Space::Icc)
    }
}

pub fn read(data: Vec<u8>) -> Result<Picture> {
    let data: Arc<[u8]> = data.into();
    let mut reader = Reader::new(data.clone())?;
    let first = reader.frame()?.ok_or_else(cut_short)?;
    let mut exif = None;
    if let Some(found) = reader.decoder.aux_boxes(JxlAuxBoxType::EXIF).first() {
        exif = Some(found.raw_data().to_vec());
    }
    // The decoder has turned it already, and what EXIF says about that does not count.
    let mut picture = Picture::new("JPEG XL", first.pixels).with_exif(exif.as_deref());
    if reader.moves {
        picture = picture.animated(data.to_vec(), start);
    }
    Ok(picture)
}

fn start(data: Arc<[u8]>) -> Result<Frames> {
    let mut reader = Reader::new(data)?;
    let frames = std::iter::from_fn(move || reader.frame().ok().flatten());
    Ok(Box::new(frames))
}
