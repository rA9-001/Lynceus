//! Which part of the picture is seen, and how large.

use crate::gfx::Rect;

/// Pixels of the screen for every pixel of the picture, at most.
const LARGEST: f64 = 64.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Zoom {
    /// As large as the window allows, but not larger than the picture is.
    Fit,
    /// As large as the window allows.
    Fill,
    Fixed(f64),
}

#[derive(Clone, Copy, Debug)]
pub struct View {
    pub zoom: Zoom,
    /// The point of the picture that is in the middle of the window, as a part of its size.
    middle: (f64, f64),
}

/// Where the picture lies in the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    /// All of it, which may be much larger than the window.
    pub whole: Rect,
    /// What there is to see of it.
    pub seen: Rect,
    pub zoom: f64,
}

impl Default for View {
    fn default() -> Self {
        Self::new(Zoom::Fit)
    }
}

impl View {
    pub fn new(zoom: Zoom) -> Self {
        Self {
            zoom,
            middle: (0.5, 0.5),
        }
    }

    pub fn scale(&self, (width, height): (u32, u32), area: Rect) -> f64 {
        let across = area.w().max(1) as f64 / width.max(1) as f64;
        let down = area.h().max(1) as f64 / height.max(1) as f64;
        match self.zoom {
            Zoom::Fit => across.min(down).min(1.0),
            Zoom::Fill => across.min(down).min(LARGEST),
            Zoom::Fixed(zoom) => zoom,
        }
    }

    pub fn place(&self, size: (u32, u32), area: Rect) -> Placement {
        let zoom = self.scale(size, area);
        // Whole pixels, or lines of one pixel would become soft at 100 %.
        let length = |size: u32| ((size as f64 * zoom).round() as i32).max(1);
        let start = |length: i32, from: i32, room: i32, middle: f64| {
            if length <= room {
                return from + (room - length) / 2;
            }
            let start = from as f64 + room as f64 / 2.0 - length as f64 * middle;
            (start.round() as i32).clamp(from + room - length, from)
        };
        let (width, height) = (length(size.0), length(size.1));
        let whole = Rect::sized(
            start(width, area.l, area.w(), self.middle.0),
            start(height, area.t, area.h(), self.middle.1),
            width,
            height,
        );
        Placement {
            whole,
            seen: whole.and(area),
            zoom,
        }
    }

    /// Changes the zoom, and keeps that point of the window where it is in the picture.
    pub fn zoom_to(&mut self, zoom: f64, size: (u32, u32), area: Rect, at: (i32, i32)) {
        let smallest = Self::new(Zoom::Fit).scale(size, area).min(0.1) / 2.0;
        let zoom = zoom.clamp(smallest.max(0.001), LARGEST);
        let whole = self.place(size, area).whole;
        // Outside of the picture, there is no point to keep.
        let x = (at.0.clamp(whole.l, whole.r) - whole.l) as f64 / whole.w() as f64;
        let y = (at.1.clamp(whole.t, whole.b) - whole.t) as f64 / whole.h() as f64;
        self.zoom = Zoom::Fixed(zoom);
        let (width, height) = (size.0 as f64 * zoom, size.1 as f64 * zoom);
        self.middle = (
            x + (area.l as f64 + area.w() as f64 / 2.0 - at.0 as f64) / width,
            y + (area.t as f64 + area.h() as f64 / 2.0 - at.1 as f64) / height,
        );
        self.settle(size, area);
    }

    /// One step larger or smaller for every notch of the wheel. Stops at 100 % on the way.
    pub fn zoom_by(&mut self, notches: f64, size: (u32, u32), area: Rect, at: (i32, i32)) {
        let before = self.scale(size, area);
        let mut zoom = before * 1.25f64.powf(notches);
        if (before < 0.999 && zoom > 1.0) || (before > 1.001 && zoom < 1.0) {
            zoom = 1.0;
        }
        self.zoom_to(zoom, size, area, at);
    }

    /// Moves the picture as far as there is something to see on the other side.
    pub fn pan(&mut self, x: i32, y: i32, size: (u32, u32), area: Rect) {
        let whole = self.place(size, area).whole;
        self.settle(size, area);
        self.middle.0 -= x as f64 / whole.w() as f64;
        self.middle.1 -= y as f64 / whole.h() as f64;
        self.settle(size, area);
    }

    /// The middle can only be where the picture covers the window. Otherwise, dragging would
    /// first have to make up for what went too far before.
    fn settle(&mut self, size: (u32, u32), area: Rect) {
        let zoom = self.scale(size, area);
        let limit = |middle: f64, size: u32, room: i32| {
            let half = room as f64 / 2.0 / (size as f64 * zoom);
            if half >= 0.5 {
                0.5
            } else {
                middle.clamp(half, 1.0 - half)
            }
        };
        self.middle = (
            limit(self.middle.0, size.0, area.w()),
            limit(self.middle.1, size.1, area.h()),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect::new(0, 40, 1000, 840);

    #[test]
    fn pictures_fit_and_small_ones_keep_their_size() {
        let place = |size| View::default().place(size, AREA);
        assert_eq!(place((4000, 2000)).whole, Rect::new(0, 190, 1000, 690));
        assert_eq!(place((100, 100)).whole, Rect::new(450, 390, 550, 490));
        assert_eq!(place((100, 100)).zoom, 1.0);
        let fill = View::new(Zoom::Fill).place((100, 100), AREA);
        assert_eq!(fill.whole, Rect::new(100, 40, 900, 840));
        assert_eq!(place((50_000, 1)).whole.h(), 1);
    }

    #[test]
    fn the_point_under_the_mouse_stays() {
        let size = (4000, 3000);
        let mut view = View::default();
        let at = (700, 500);
        let point = |view: &View| {
            let placement = view.place(size, AREA);
            let x = (at.0 - placement.whole.l) as f64 / placement.zoom;
            let y = (at.1 - placement.whole.t) as f64 / placement.zoom;
            (x, y)
        };
        let before = point(&view);
        for _ in 0..12 {
            view.zoom_by(1.0, size, AREA, at);
            let now = point(&view);
            assert!((now.0 - before.0).abs() < 4.0 && (now.1 - before.1).abs() < 4.0);
        }
        view.zoom_by(-100.0, size, AREA, at);
        assert_eq!(view.zoom, Zoom::Fixed(1.0), "stops at 100 % on the way");
        view.zoom_by(-100.0, size, AREA, at);
        let whole = view.place(size, AREA).whole;
        assert!(whole.w() >= 1 && whole.contains(500, 440));
    }

    #[test]
    fn nobody_can_push_a_picture_out_of_the_window() {
        let size = (4000, 3000);
        let mut view = View::new(Zoom::Fixed(1.0));
        view.pan(99_999, 99_999, size, AREA);
        assert_eq!(view.place(size, AREA).whole, Rect::new(0, 40, 4000, 3040));
        // Goes back at once.
        view.pan(-10, -20, size, AREA);
        assert_eq!(view.place(size, AREA).whole, Rect::new(-10, 20, 3990, 3020));
        let mut fits = View::default();
        fits.pan(50, 50, size, AREA);
        assert_eq!(fits.place(size, AREA), View::default().place(size, AREA));
    }

    #[test]
    fn at_full_size_every_pixel_is_a_pixel() {
        let view = View::new(Zoom::Fixed(1.0));
        let placement = view.place((1201, 999), AREA);
        assert_eq!((placement.whole.w(), placement.whole.h()), (1201, 999));
        assert_eq!(placement.seen, AREA);
    }
}
