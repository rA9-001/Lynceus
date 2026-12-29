//! Brings the visible part of a picture to the size it has on the screen.

use crate::{decode::Pixels, gfx::Color, view::Placement};
use fast_image_resize::{
    FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer,
    images::{Image, ImageRef},
};
use rayon::prelude::*;

/// From here on, one wants to see the pixels and not something smooth.
const PIXELS_FROM: f64 = 3.0;

#[derive(Default)]
pub struct Scaler {
    resizer: Resizer,
    /// What came out last, and of what.
    done: Option<(u64, Placement)>,
    pixels: Vec<u32>,
}

impl Scaler {
    /// The visible part, on squares if it is transparent. `id` changes with the picture. As long
    /// as nothing changes, this costs nothing.
    pub fn scale(
        &mut self,
        id: u64,
        picture: &Pixels,
        placement: Placement,
        squares: ([Color; 2], i32),
    ) -> &[u32] {
        if self.done != Some((id, placement)) {
            let seen = placement.seen;
            self.pixels.resize((seen.w() * seen.h()) as usize, 0);
            self.fill(picture, placement);
            if !picture.opaque {
                put_on_squares(&mut self.pixels, placement, squares);
            }
            self.done = Some((id, placement));
        }
        &self.pixels
    }

    fn fill(&mut self, picture: &Pixels, Placement { whole, seen, .. }: Placement) {
        let (left, top) = ((seen.l - whole.l) as usize, (seen.t - whole.t) as usize);
        let across = seen.w() as usize;
        let lines = self
            .pixels
            .par_chunks_mut(across)
            .enumerate()
            .with_min_len(16);
        if (whole.w() as u32, whole.h() as u32) == (picture.width, picture.height) {
            lines.for_each(|(y, line)| {
                line.copy_from_slice(&picture.row((top + y) as u32)[left..][..across]);
            });
            return;
        }
        // How many pixels of the picture lie on one of the screen.
        let step_x = picture.width as f64 / whole.w() as f64;
        let step_y = picture.height as f64 / whole.h() as f64;
        if step_x <= 1.0 / PIXELS_FROM && step_y <= 1.0 / PIXELS_FROM {
            let columns: Vec<usize> = (0..across)
                .map(|x| ((left + x) as f64 * step_x + step_x / 2.0) as usize)
                .map(|x| x.min(picture.width as usize - 1))
                .collect();
            lines.for_each(|(y, line)| {
                let y = ((top + y) as f64 * step_y + step_y / 2.0) as u32;
                let from = picture.row(y.min(picture.height - 1));
                line.iter_mut()
                    .zip(&columns)
                    .for_each(|(out, &x)| *out = from[x]);
            });
            return;
        }
        let kind = PixelType::U8x4;
        let from = ImageRef::new(picture.width, picture.height, picture.bytes(), kind);
        let (width, height) = (seen.w() as u32, seen.h() as u32);
        let out = self.pixels.as_mut_ptr().cast::<u8>();
        let out = unsafe { std::slice::from_raw_parts_mut(out, self.pixels.len() * 4) };
        let to = Image::from_slice_u8(width, height, out, kind);
        let options = ResizeOptions::new()
            .crop(
                left as f64 * step_x,
                top as f64 * step_y,
                (width as f64 * step_x).min(picture.width as f64 - left as f64 * step_x),
                (height as f64 * step_y).min(picture.height as f64 - top as f64 * step_y),
            )
            .resize_alg(ResizeAlg::Convolution(FilterType::CatmullRom))
            // All colours are multiplied by alpha already.
            .use_alpha(false);
        if let (Ok(from), Ok(mut to)) = (from, to) {
            let _ = self.resizer.resize(&from, &mut to, &options);
        }
        if !picture.opaque {
            // A sharp filter goes a little too far at edges, and no colour can be stronger than
            // its alpha.
            self.pixels
                .par_iter_mut()
                .with_min_len(16_384)
                .for_each(|pixel| {
                    let alpha = *pixel >> 24;
                    let part = |shift: u32| (*pixel >> shift & 0xFF).min(alpha) << shift;
                    *pixel = alpha << 24 | part(16) | part(8) | part(0);
                });
        }
    }
}

fn put_on_squares(
    pixels: &mut [u32],
    Placement { seen, whole, .. }: Placement,
    squares: ([Color; 2], i32),
) {
    let ([one, other], size) = squares;
    let lines = pixels
        .par_chunks_mut(seen.w() as usize)
        .enumerate()
        .with_min_len(16);
    lines.for_each(|(y, line)| {
        let row = (seen.t - whole.t + y as i32) / size;
        for (x, pixel) in line.iter_mut().enumerate() {
            let alpha = *pixel >> 24;
            if alpha == 255 {
                continue;
            }
            let column = (seen.l - whole.l + x as i32) / size;
            let below = if (row + column) % 2 == 0 { one } else { other };
            let part = |shift: u32| {
                let t = (below >> shift & 0xFF) * (255 - alpha) + 128;
                ((*pixel >> shift & 0xFF) + ((t + (t >> 8)) >> 8)).min(255) << shift
            };
            *pixel = 0xFF00_0000 | part(16) | part(8) | part(0);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        gfx::Rect,
        view::{View, Zoom},
    };

    const SQUARES: ([Color; 2], i32) = ([0xFF10_1010, 0xFF20_2020], 1);

    fn picture(width: u32, height: u32, colour: impl Fn(u32, u32) -> u32) -> Pixels {
        let all = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
        let data: Vec<u32> = all.map(|(x, y)| colour(x, y)).collect();
        let opaque = data.iter().all(|pixel| pixel >> 24 == 255);
        Pixels {
            width,
            height,
            data,
            opaque,
        }
    }

    fn show(picture: &Pixels, zoom: Zoom, area: Rect) -> Vec<u32> {
        let placement = View::new(zoom).place((picture.width, picture.height), area);
        Scaler::default()
            .scale(1, picture, placement, SQUARES)
            .to_vec()
    }

    #[test]
    fn at_full_size_nothing_changes() {
        let photo = picture(40, 30, |x, y| 0xFF00_0000 | x << 8 | y);
        let shown = show(&photo, Zoom::Fixed(1.0), Rect::new(0, 0, 10, 10));
        assert_eq!(shown[0], 0xFF00_0F0A);
        assert_eq!(shown[99], 0xFF00_1813);
        assert_eq!(show(&photo, Zoom::Fit, Rect::new(0, 0, 90, 90)), photo.data);
    }

    #[test]
    fn enlarged_pixels_have_sharp_edges() {
        let two = picture(2, 1, |x, _| if x == 0 { 0xFFFF_FFFF } else { 0xFF00_0000 });
        let shown = show(&two, Zoom::Fill, Rect::new(0, 0, 20, 10));
        for line in shown.chunks(20) {
            assert!(line[..10].iter().all(|&pixel| pixel == 0xFFFF_FFFF));
            assert!(line[10..].iter().all(|&pixel| pixel == 0xFF00_0000));
        }
    }

    #[test]
    fn a_plain_colour_stays_that_colour_in_every_size() {
        let plain = picture(301, 203, |_, _| 0xFF12_AB56);
        for zoom in [0.01, 0.1, 0.33, 0.9, 1.0, 1.3, 2.0, 2.99, 3.0, 17.0, 64.0] {
            let shown = show(&plain, Zoom::Fixed(zoom), Rect::new(3, 5, 200, 150));
            assert!(shown.iter().all(|&pixel| pixel == 0xFF12_AB56), "{zoom}");
        }
    }

    #[test]
    fn transparent_pictures_lie_on_squares() {
        let glass = picture(2, 2, |_, _| 0);
        assert_eq!(
            show(&glass, Zoom::Fit, Rect::new(0, 0, 9, 9)),
            [0xFF10_1010, 0xFF20_2020, 0xFF20_2020, 0xFF10_1010]
        );
        let edge = picture(64, 64, |x, _| if x % 8 < 4 { 0 } else { 0xFFFF_FFFF });
        for zoom in [0.4, 0.7, 1.5] {
            let shown = show(&edge, Zoom::Fixed(zoom), Rect::new(0, 0, 100, 100));
            assert!(shown.iter().all(|pixel| pixel >> 24 == 255), "{zoom}");
        }
    }
}
