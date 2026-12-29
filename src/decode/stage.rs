//! Puts the frames of an animation on top of each other. GIF and PNG do that in the same way.

use super::{Pixels, Result};

/// What happens to a frame before the next one is drawn.
#[derive(Clone, Copy, PartialEq)]
pub enum Afterwards {
    Keep,
    Clear,
    /// Back to what was there before.
    Restore,
}

type Area = (u32, u32, u32, u32);

pub struct Stage {
    pixels: Pixels,
    /// Has to happen before the next frame.
    pending: Option<(Area, Afterwards)>,
    before: Vec<u32>,
}

impl Stage {
    pub fn new(width: u32, height: u32) -> Result<Self> {
        Ok(Self {
            pixels: Pixels::new(width, height)?,
            pending: None,
            before: Vec::new(),
        })
    }

    /// Draws one frame and returns everything there is to see then. `blend` lets show through what
    /// is behind it, otherwise it is replaced.
    pub fn show(
        &mut self,
        frame: &Pixels,
        left: u32,
        top: u32,
        blend: bool,
        afterwards: Afterwards,
    ) -> Pixels {
        match self.pending.take() {
            Some((area, Afterwards::Clear)) => {
                self.lines(area, |line, _| line.fill(0));
            }
            Some((_, Afterwards::Restore)) => {
                std::mem::swap(&mut self.pixels.data, &mut self.before);
            }
            _ => {}
        }
        if afterwards == Afterwards::Restore {
            self.before.clone_from(&self.pixels.data);
        }
        // Damaged files have frames that reach over the edge.
        let width = frame.width.min(self.pixels.width.saturating_sub(left));
        let height = frame.height.min(self.pixels.height.saturating_sub(top));
        let area = (left, top, width, height);
        self.lines(area, |line, y| {
            let new = &frame.row(y)[..width as usize];
            if !blend || frame.opaque {
                return line.copy_from_slice(new);
            }
            for (below, &above) in line.iter_mut().zip(new) {
                *below = over(above, *below);
            }
        });
        self.pending = Some((area, afterwards));
        let mut shown = self.pixels.clone();
        shown.opaque = shown.is_opaque();
        shown
    }

    fn lines(&mut self, area: Area, mut work: impl FnMut(&mut [u32], u32)) {
        let (left, top, width, height) = area;
        if width == 0 {
            return;
        }
        let across = self.pixels.width as usize;
        for y in 0..height {
            let start = (top + y) as usize * across + left as usize;
            work(&mut self.pixels.data[start..][..width as usize], y);
        }
    }
}

/// Both are multiplied by alpha already.
fn over(above: u32, below: u32) -> u32 {
    match above >> 24 {
        255 => above,
        0 => below,
        alpha => {
            let left = 255 - alpha;
            let part = |shift: u32| {
                let t = (below >> shift & 0xFF) * left + 128;
                ((above >> shift & 0xFF) + ((t + (t >> 8)) >> 8)).min(255) << shift
            };
            part(24) | part(16) | part(8) | part(0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(width: u32, height: u32, colour: u32) -> Pixels {
        Pixels {
            width,
            height,
            data: vec![colour; (width * height) as usize],
            opaque: colour >> 24 == 255,
        }
    }

    const RED: u32 = 0xFFFF_0000;
    const BLUE: u32 = 0xFF00_00FF;

    #[test]
    fn frames_go_away_the_way_they_should() {
        let mut stage = Stage::new(2, 1).unwrap();
        let mut show = |colour, left, afterwards| {
            let frame = frame(1, 1, colour);
            stage.show(&frame, left, 0, true, afterwards).data
        };
        assert_eq!(show(RED, 0, Afterwards::Keep), [RED, 0]);
        assert_eq!(show(BLUE, 0, Afterwards::Restore), [BLUE, 0]);
        assert_eq!(show(BLUE, 1, Afterwards::Clear), [RED, BLUE]);
        assert_eq!(show(0, 0, Afterwards::Keep), [RED, 0]);
    }

    #[test]
    fn frames_over_the_edge_are_cut_off() {
        let mut stage = Stage::new(2, 2).unwrap();
        let big = frame(3, 3, RED);
        let shown = stage.show(&big, 1, 1, false, Afterwards::Clear);
        assert_eq!(shown.data, [0, 0, 0, RED]);
        assert!(!shown.opaque);
        let shown = stage.show(&big, 7, 7, true, Afterwards::Keep);
        assert_eq!(shown.data, [0; 4]);
        assert!(stage.show(&big, 0, 0, true, Afterwards::Keep).opaque);
    }

    #[test]
    fn half_transparent_frames_are_mixed() {
        assert_eq!(over(0x8080_0000, BLUE), 0xFF80_007F);
        assert_eq!(over(0, BLUE), BLUE);
        assert_eq!(over(RED, BLUE), RED);
    }
}
