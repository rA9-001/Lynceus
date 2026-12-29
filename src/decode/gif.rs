use super::{
    Frame, Frames, Picture, Pixels, Result, broken, colour::pack, cut_short, delay, stage,
};
use gif::{ColorOutput, DecodeOptions, Decoder, DisposalMethod, MemoryLimit};
use std::{io::Cursor, sync::Arc};

type Source = Cursor<Arc<[u8]>>;

pub fn read(data: Vec<u8>) -> Result<Picture> {
    let data: Arc<[u8]> = data.into();
    let mut frames = Reader::new(data.clone())?;
    let first = frames.next().ok_or_else(cut_short)?;
    let picture = Picture::new("GIF", first.pixels);
    // Only looks whether there is a second one.
    let moves = matches!(frames.decoder.next_frame_info(), Ok(Some(_)));
    Ok(if moves {
        picture.animated(data.to_vec(), start)
    } else {
        picture
    })
}

fn start(data: Arc<[u8]>) -> Result<Frames> {
    Ok(Box::new(Reader::new(data)?))
}

struct Reader {
    decoder: Decoder<Source>,
    stage: stage::Stage,
    colours: Option<[u32; 256]>,
}

impl Reader {
    fn new(data: Arc<[u8]>) -> Result<Self> {
        let mut options = DecodeOptions::new();
        options.set_color_output(ColorOutput::Indexed);
        options.set_memory_limit(MemoryLimit::Unlimited);
        options.allow_unknown_blocks(true);
        let decoder = options.read_info(Cursor::new(data)).map_err(broken)?;
        let (width, height) = (decoder.width() as u32, decoder.height() as u32);
        let colours = decoder.global_palette().map(colours);
        let stage = stage::Stage::new(width, height)?;
        Ok(Self {
            decoder,
            stage,
            colours,
        })
    }
}

fn colours(palette: &[u8]) -> [u32; 256] {
    let mut colours = [0xFF00_0000; 256];
    for (rgb, colour) in palette.as_chunks::<3>().0.iter().zip(&mut colours) {
        *colour = pack(rgb[0], rgb[1], rgb[2], 255);
    }
    colours
}

impl Iterator for Reader {
    type Item = Frame;

    fn next(&mut self) -> Option<Frame> {
        // A damaged frame is the end. The ones before it are still worth seeing.
        let frame = self.decoder.read_next_frame().ok()??;
        let mut colours = match &frame.palette {
            Some(palette) => colours(palette),
            None => self.colours?,
        };
        if let Some(index) = frame.transparent {
            colours[index as usize] = 0;
        }
        let pixels = Pixels {
            width: frame.width as u32,
            height: frame.height as u32,
            data: frame
                .buffer
                .iter()
                .map(|&index| colours[index as usize])
                .collect(),
            opaque: frame.transparent.is_none(),
        };
        if pixels.data.len() < (pixels.width * pixels.height) as usize {
            return None;
        }
        let afterwards = match frame.dispose {
            DisposalMethod::Background => stage::Afterwards::Clear,
            DisposalMethod::Previous => stage::Afterwards::Restore,
            _ => stage::Afterwards::Keep,
        };
        let (left, top) = (frame.left as u32, frame.top as u32);
        Some(Frame {
            pixels: self.stage.show(&pixels, left, top, true, afterwards),
            delay: delay(frame.delay as u64 * 10),
        })
    }
}
