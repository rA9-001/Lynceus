//! Where everything is in the window.

use super::{App, command::Command, frame};
use crate::gfx::Rect;

/// Something the mouse can be on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    /// Moves the window.
    Title,
    Do(Command),
    Menu,
    Minimise,
    Maximise,
    Close,
}

#[derive(Default)]
pub struct Layout {
    pub width: i32,
    pub height: i32,
    pub title: Rect,
    /// What the buttons leave of it.
    pub label: Rect,
    /// Everything the picture has.
    pub picture: Rect,
    pub buttons: Vec<(Hit, Rect)>,
    /// The panel with information.
    pub panel: Rect,
}

impl App {
    /// Pixels for a length at 96 dots per inch.
    pub fn px(&self, length: i32) -> i32 {
        (length * self.dpi as i32 + 48) / 96
    }

    pub fn arrange(&mut self) {
        let (width, height) = self.size();
        let mut rest = Rect::new(0, 0, width, height);
        let mut layout = Layout {
            width,
            height,
            picture: rest,
            ..Default::default()
        };
        let full = frame::is_full();
        if !full || self.bar {
            layout.title = rest.cut_top(self.px(40));
            // In full screen, the title is on top of the picture.
            if !full {
                layout.picture = rest;
            }
            let mut bar = layout.title;
            let mut add = |hit: Hit, width: i32| {
                let area = bar.cut_right(width);
                layout.buttons.push((hit, area));
            };
            let (wide, small) = (self.px(46), self.px(38));
            add(Hit::Close, wide);
            if !full {
                add(Hit::Maximise, wide);
                add(Hit::Minimise, wide);
            }
            // On a small window, the name is more important.
            if width > self.px(420) {
                add(Hit::Menu, small);
            }
            if self.picture().is_some() && width > self.px(560) {
                add(Hit::Do(Command::FullScreen), small);
                add(Hit::Do(Command::Info), small);
                add(Hit::Do(Command::RotateRight), small);
                add(Hit::Do(Command::ToggleZoom), self.px(64));
            }
            bar.cut_left(self.px(14));
            layout.label = bar;
        }
        if self.settings.info && self.shown.is_some() {
            layout.panel = rest.cut_right(self.px(300).min(width / 2));
            if !full {
                layout.picture.r = layout.panel.l;
            }
        }
        if self.wanted.is_none() && self.shown.is_none() {
            layout
                .buttons
                .push((Hit::Do(Command::Open), layout.picture));
        } else if self.folder.files.len() > 1 {
            let (size, edge) = (self.px(44), self.px(14));
            let mut area = layout.picture;
            let left = area.cut_left(size + 2 * edge).middle(size, size);
            let right = area.cut_right(size + 2 * edge).middle(size, size);
            layout.buttons.push((Hit::Do(Command::Previous), left));
            layout.buttons.push((Hit::Do(Command::Next), right));
        }
        self.layout = layout;
    }

    /// `None` is the picture itself.
    pub fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        let layout = &self.layout;
        let button = layout.buttons.iter().find(|(_, area)| area.contains(x, y));
        if let Some((hit, _)) = button {
            return Some(*hit);
        }
        layout.title.contains(x, y).then_some(Hit::Title)
    }

    /// The arrow on the side of the window that this point belongs to.
    pub fn arrow_near(&self, x: i32, y: i32) -> Option<Command> {
        let area = self.layout.picture;
        if !area.contains(x, y) || self.layout.title.contains(x, y) {
            return None;
        }
        let near = (area.w() / 4).min(self.px(180));
        if x < area.l + near {
            Some(Command::Previous)
        } else if x >= area.r - near {
            Some(Command::Next)
        } else {
            None
        }
    }
}
