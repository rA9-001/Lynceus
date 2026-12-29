//! What the window looks like.

use super::{App, Content, Hit, command::Command, frame};
use crate::{
    decode::{Exif, Picture},
    format,
    gfx::{Align, Canvas, Color, Font, Rect},
    loc::{Key, t, tf},
    theme::Theme,
};
use windows::Win32::{Graphics::Gdi::HDC, UI::WindowsAndMessaging::IsZoomed};

const MINIMISE: u16 = 0xE921;
const MAXIMISE: u16 = 0xE922;
const RESTORE: u16 = 0xE923;
const CLOSE: u16 = 0xE8BB;
const MORE: u16 = 0xE712;
const FULL_SCREEN: u16 = 0xE740;
const WINDOWED: u16 = 0xE73F;
const INFO: u16 = 0xE946;
const ROTATE: u16 = 0xE7AD;
const LEFT: u16 = 0xE76B;
const RIGHT: u16 = 0xE76C;
const PICTURE: u16 = 0xE8B9;
const WARNING: u16 = 0xE7BA;

/// The red every program has there.
const CLOSE_RED: Color = 0xFFC4_2B1C;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

impl App {
    pub fn paint(&mut self, target: HDC, area: Rect) {
        self.arrange();
        let Some(mut canvas) = self.canvas.take() else {
            return;
        };
        let size = (self.layout.width, self.layout.height);
        canvas.paint(target, size, area, |canvas| self.draw(canvas));
        self.canvas = Some(canvas);
    }

    fn draw(&mut self, canvas: &mut Canvas) {
        self.draw_picture(canvas);
        if self.shown.is_none() && self.wanted.is_none() {
            self.draw_empty(canvas);
        }
        self.draw_arrows(canvas);
        self.draw_panel(canvas);
        self.draw_notice(canvas);
        self.draw_title(canvas);
    }

    fn page_color(&self) -> Color {
        // Nothing but the picture.
        if frame::is_full() {
            0xFF00_0000
        } else {
            self.theme.page
        }
    }

    /// For what is written there. Full screen is black, even if Windows is light.
    fn page_theme(&self) -> Theme {
        if frame::is_full() {
            Theme::on_black()
        } else {
            self.theme
        }
    }

    fn draw_picture(&mut self, canvas: &mut Canvas) {
        let area = self.layout.picture;
        let page = self.page_color();
        if !canvas.sees(area) {
            return;
        }
        let seen = match self.placement() {
            Some(placement) => placement.seen,
            None => Rect::new(area.l, area.t, area.l, area.t),
        };
        if !seen.is_empty()
            && let (Some(placement), Some(shown)) = (self.placement(), &self.shown)
        {
            let squares = (self.theme.squares, self.px(8));
            let pixels = self
                .scaler
                .scale(shown.version, &shown.pixels, placement, squares);
            canvas.pixels(pixels, seen);
        }
        // Around it.
        canvas.fill(Rect::new(area.l, area.t, area.r, seen.t), page);
        canvas.fill(Rect::new(area.l, seen.b, area.r, area.b), page);
        canvas.fill(Rect::new(area.l, seen.t, seen.l, seen.b), page);
        canvas.fill(Rect::new(seen.r, seen.t, area.r, seen.b), page);
        if let Some(Content::Broken(why)) = self.shown.as_ref().map(|shown| &shown.content) {
            let why = wide(why);
            self.draw_message(canvas, WARNING, t(Key::CannotShow), &why);
        } else if self.shown.is_none() && self.is_waiting() {
            let line = area.middle(area.w(), self.px(30));
            canvas.text(
                Font::Body,
                &wide(t(Key::Opening)),
                line,
                self.page_theme().dim,
                Align::Centre,
            );
        }
    }

    fn draw_empty(&self, canvas: &mut Canvas) {
        let keys = format!("{}+O", t(Key::Ctrl));
        let hint = wide(&tf(Key::EmptyHint, &[&keys]));
        self.draw_message(canvas, PICTURE, t(Key::Empty), &hint);
    }

    /// A sign with a line below it, and a smaller one.
    fn draw_message(&self, canvas: &mut Canvas, sign: u16, text: &str, more: &[u16]) {
        let theme = self.page_theme();
        let mut area = self.layout.picture.inset(self.px(24), 0);
        let height = self.px(150);
        area = area.middle(area.w(), height);
        let hot = self.hot == Some(Hit::Do(Command::Open)) && self.shown.is_none();
        let colour = if hot { theme.amber } else { theme.faint };
        canvas.glyph(Font::Sign, sign, area.cut_top(self.px(64)), colour);
        area.cut_top(self.px(10));
        let line = area.cut_top(canvas.line(Font::Large) + self.px(6));
        canvas.text(Font::Large, &wide(text), line, theme.text, Align::Centre);
        let line = area.cut_top(canvas.line(Font::Body) + self.px(6));
        canvas.text(Font::Body, more, line, theme.dim, Align::Centre);
    }

    fn draw_arrows(&self, canvas: &mut Canvas) {
        for (hit, area) in &self.layout.buttons {
            let (command, sign) = match hit {
                Hit::Do(command @ Command::Previous) => (command, LEFT),
                Hit::Do(command @ Command::Next) => (command, RIGHT),
                _ => continue,
            };
            // Only when the mouse is on that side. They would be in the way of the picture.
            if self.near != Some(*command) || !canvas.sees(*area) {
                continue;
            }
            let hot = self.hot == Some(*hit);
            let (back, front) = if hot {
                (self.theme.amber, 0xFF14_1410)
            } else {
                (0xB014_1410, 0xFFF4_F3EE)
            };
            canvas.round(*area, area.w() / 2, back);
            canvas.glyph(Font::Icon, sign, *area, front);
        }
    }

    fn draw_notice(&self, canvas: &mut Canvas) {
        let Some(notice) = &self.notice else {
            return;
        };
        let text = wide(notice);
        let area = self.layout.picture;
        let width = canvas.measure(Font::Body, &text) + self.px(36);
        let height = self.px(38);
        let mut line = area;
        let line = line
            .cut_bottom(self.px(28) + height)
            .middle(width.min(area.w()), height);
        if canvas.sees(line) {
            canvas.round(line, height / 2, self.theme.field);
            canvas.outline(line, height / 2, 1, self.theme.line);
            let inner = line.inset(self.px(17), 0);
            canvas.text(Font::Body, &text, inner, self.theme.text, Align::Centre);
        }
    }

    fn draw_title(&self, canvas: &mut Canvas) {
        let theme = &self.theme;
        let bar = self.layout.title;
        if bar.is_empty() || !canvas.sees(bar) {
            return;
        }
        canvas.fill(bar, theme.frame);
        let zoomed = unsafe { IsZoomed(self.window) }.as_bool();
        for (hit, area) in &self.layout.buttons {
            let (font, sign) = match hit {
                Hit::Close => (Font::SmallIcon, CLOSE),
                Hit::Maximise if zoomed => (Font::SmallIcon, RESTORE),
                Hit::Maximise => (Font::SmallIcon, MAXIMISE),
                Hit::Minimise => (Font::SmallIcon, MINIMISE),
                Hit::Menu => (Font::Icon, MORE),
                Hit::Do(Command::FullScreen) if frame::is_full() => (Font::Icon, WINDOWED),
                Hit::Do(Command::FullScreen) => (Font::Icon, FULL_SCREEN),
                Hit::Do(Command::Info) => (Font::Icon, INFO),
                Hit::Do(Command::RotateRight) => (Font::Icon, ROTATE),
                Hit::Do(Command::ToggleZoom) => (Font::Small, 0),
                _ => continue,
            };
            let hot = self.hot == Some(*hit);
            let own = matches!(hit, Hit::Menu | Hit::Do(_));
            if hot && own {
                let inner = area.inset(self.px(2), self.px(5));
                canvas.round(inner, self.px(5), theme.hover);
            } else if hot {
                let colour = if *hit == Hit::Close {
                    CLOSE_RED
                } else {
                    theme.hover
                };
                canvas.fill(*area, colour);
            }
            let colour = match hit {
                Hit::Close if hot => 0xFFFF_FFFF,
                Hit::Do(Command::Info) if self.settings.info => theme.amber,
                _ if !self.focused && !hot => theme.faint,
                _ if hot => theme.text,
                _ => theme.dim,
            };
            if sign == 0 {
                let zoom = self
                    .placement()
                    .map(|placement| format::percent(placement.zoom));
                let zoom = wide(&zoom.unwrap_or_default());
                canvas.text(Font::Small, &zoom, *area, colour, Align::Centre);
            } else {
                canvas.glyph(font, sign, *area, colour);
            }
        }
        self.draw_label(canvas);
    }

    /// The name of the file, and what there is to say about it in a few words.
    fn draw_label(&self, canvas: &mut Canvas) {
        let theme = &self.theme;
        let mut area = self.layout.label;
        let gap = self.px(14);
        if let Some((position, count)) = self.position() {
            let text = wide(&format!("{position} / {count}"));
            let width = canvas.measure(Font::Small, &text) + gap;
            if width < area.w() / 3 {
                let area = area.cut_right(width);
                canvas.text(Font::Small, &text, area, theme.dim, Align::Left);
            }
        }
        let colour = if self.focused { theme.text } else { theme.dim };
        let name = wide(&self.name());
        let end = canvas.text(Font::Strong, &name, area, colour, Align::Left);
        area.l = end + gap;
        if self.is_waiting() {
            // The old picture is there until the new one is.
            let text = wide(t(Key::Opening));
            canvas.text(Font::Small, &text, area, theme.dim, Align::Left);
            return;
        }
        let Some(picture) = self.picture() else {
            return;
        };
        let mut parts = vec![dimensions(picture), picture.format.to_owned()];
        if let Some((_, size)) = self.shown.as_ref().and_then(|shown| shown.stamp) {
            parts.push(format::size(size));
        }
        if picture.pages > 1 {
            let (page, pages) = (picture.page + 1, picture.pages);
            parts.push(tf(Key::Page, &[&page.to_string(), &pages.to_string()]));
        }
        for part in parts {
            let part = wide(&part);
            let width = canvas.measure(Font::Small, &part);
            if width > area.w() {
                break;
            }
            canvas.text(
                Font::Small,
                &part,
                area.cut_left(width + gap),
                theme.dim,
                Align::Left,
            );
        }
    }

    // ---------- Information ----------

    fn draw_panel(&self, canvas: &mut Canvas) {
        let panel = self.layout.panel;
        if panel.is_empty() || !canvas.sees(panel) {
            return;
        }
        let theme = &self.theme;
        canvas.fill(panel, theme.field);
        canvas.fill(
            Rect::new(panel.l, panel.t, panel.l + 1, panel.b),
            theme.line,
        );
        let mut area = panel.inset(self.px(18), self.px(14));
        let small = canvas.line(Font::Small) + self.px(1);
        let body = canvas.line(Font::Body) + self.px(1);
        for (label, values) in self.facts() {
            let needed = small + body * values.len() as i32;
            if needed > area.h() {
                break;
            }
            let label = wide(label);
            canvas.text(
                Font::Small,
                &label,
                area.cut_top(small),
                theme.faint,
                Align::Left,
            );
            for value in values {
                let line = area.cut_top(body);
                canvas.text(Font::Body, &wide(&value), line, theme.text, Align::Left);
            }
            area.cut_top(self.px(11));
        }
    }

    fn facts(&self) -> Vec<(&'static str, Vec<String>)> {
        let mut facts = Vec::new();
        let mut add = |label: Key, values: Vec<String>| facts.push((t(label), values));
        let Some(shown) = &self.shown else {
            return facts;
        };
        if let Some(page) = &shown.page
            && let Some(folder) = page.path.parent()
        {
            add(Key::Folder, vec![folder.display().to_string()]);
        }
        if let Some(picture) = self.picture() {
            let pixels = picture.width as f64 * picture.height as f64 / 1e6;
            let digits = if pixels < 9.95 { 1 } else { 0 };
            let mut size = vec![dimensions(picture)];
            if pixels >= 0.1 {
                size.push(tf(Key::Megapixels, &[&format::decimal(pixels, digits)]));
            }
            add(Key::Dimensions, size);
            add(Key::Format, vec![picture.format.into()]);
        }
        if let Some((changed, size)) = shown.stamp {
            add(Key::FileSize, vec![format::size(size)]);
            add(Key::Changed, format::date(changed).into_iter().collect());
        }
        if let Some(exif) = self.picture().and_then(|picture| picture.exif.as_ref()) {
            photo_facts(exif, add);
        }
        facts.retain(|(_, values)| !values.is_empty());
        facts
    }
}

fn photo_facts(exif: &Exif, mut add: impl FnMut(Key, Vec<String>)) {
    let taken = exif.taken.as_deref().and_then(format::taken);
    add(Key::Taken, taken.into_iter().collect());
    add(Key::Camera, exif.camera.clone().into_iter().collect());
    add(Key::Lens, exif.lens.clone().into_iter().collect());
    let aperture = exif
        .aperture
        .map(|value| format!("f/{}", format::decimal(value, 1)));
    let light = [
        exif.exposure.map(format::exposure),
        aperture,
        exif.iso.map(|value| format!("ISO {value}")),
    ];
    let light: Vec<String> = light.into_iter().flatten().collect();
    if !light.is_empty() {
        add(Key::Exposure, vec![light.join("   ")]);
    }
    let length = exif.focal_length.map(|value| {
        let digits = if value.fract() < 0.05 { 0 } else { 1 };
        format!("{} mm", format::decimal(value, digits))
    });
    add(Key::FocalLength, length.into_iter().collect());
    add(
        Key::Place,
        exif.place.map(format::place).into_iter().collect(),
    );
    add(Key::Software, exif.software.clone().into_iter().collect());
}

fn dimensions(picture: &Picture) -> String {
    format!("{} × {}", picture.width, picture.height)
}
