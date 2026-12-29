//! What mouse and keyboard do.

use super::{
    App, CURSOR_TIMER, Hit, Later,
    command::{Command, Held},
    frame,
};
use windows::Win32::{
    Foundation::*,
    Graphics::Gdi::{ClientToScreen, ScreenToClient},
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

pub enum Press {
    /// On a button. It counts if the mouse is still there when it is released.
    Button(Hit),
    /// The picture moves with the mouse, which was here.
    Drag(i32, i32),
}

fn is_held(key: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(key.0 as i32) < 0 }
}

/// Windows says when the mouse leaves, but only once, and only if it is asked.
pub fn track(window: HWND, frame: bool) {
    let mut track = TRACKMOUSEEVENT {
        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: if frame {
            TME_LEAVE | TME_NONCLIENT
        } else {
            TME_LEAVE
        },
        hwndTrack: window,
        dwHoverTime: 0,
    };
    let _ = unsafe { TrackMouseEvent(&mut track) };
}

impl App {
    pub fn set_hot(&mut self, hot: Option<Hit>, near: Option<Command>) {
        if (self.hot, self.near) != (hot, near) {
            (self.hot, self.near) = (hot, near);
            self.redraw();
        }
    }

    pub fn mouse_left(&mut self) {
        self.bar = false;
        self.set_hot(None, None);
    }

    pub fn mouse_moved(&mut self, x: i32, y: i32) {
        track(self.window, false);
        if let Some(Press::Drag(from_x, from_y)) = self.press {
            if (from_x, from_y) != (x, y) {
                self.press = Some(Press::Drag(x, y));
                self.zoom(|view, size, area| view.pan(x - from_x, y - from_y, size, area));
            }
            return;
        }
        self.hide_cursor_soon();
        if frame::is_full() {
            let bar = y < if self.bar { self.px(56) } else { 2 };
            if self.bar != bar {
                self.bar = bar;
                self.arrange();
                self.redraw();
            }
        }
        self.set_hot(self.hit(x, y), self.arrow_near(x, y));
    }

    /// In full screen, a mouse that does not move is only in the way.
    pub fn hide_cursor_soon(&self) {
        if frame::is_full() {
            self.timer(CURSOR_TIMER, 2000);
        }
    }

    /// Returns whether the cursor is not the normal one.
    pub fn set_cursor(&self) -> bool {
        let drags = matches!(self.press, Some(Press::Drag(..)));
        if drags {
            unsafe {
                if let Ok(cursor) = LoadCursorW(None, IDC_SIZEALL) {
                    SetCursor(Some(cursor));
                }
            }
        }
        drags
    }

    pub fn mouse_down(&mut self, x: i32, y: i32) {
        self.press = Some(match self.hit(x, y) {
            // In full screen, there is no window to move.
            Some(Hit::Title) => return,
            Some(hit) => Press::Button(hit),
            None if self
                .placement()
                .is_some_and(|place| place.whole != place.seen) =>
            {
                Press::Drag(x, y)
            }
            None => return,
        });
        unsafe { SetCapture(self.window) };
        self.set_cursor();
    }

    pub fn mouse_up(&mut self, x: i32, y: i32) {
        let press = self.press.take();
        let _ = unsafe { ReleaseCapture() };
        let Some(Press::Button(hit)) = press else {
            return;
        };
        if self.hit(x, y) != Some(hit) {
            return;
        }
        match hit {
            Hit::Title => {}
            Hit::Do(command) => self.run(command),
            Hit::Menu => {
                let area = self.layout.buttons.iter().find(|(other, _)| *other == hit);
                if let Some(area) = area.map(|(_, area)| *area) {
                    self.open_menu(area.l, area.b);
                }
            }
            Hit::Minimise => self.later.push(Later::Minimise),
            Hit::Maximise => self.later.push(Later::Maximise),
            Hit::Close => self.later.push(Later::Close),
        }
    }

    pub fn double_click(&mut self, x: i32, y: i32) {
        match self.hit(x, y) {
            None => self.toggle_zoom((x, y)),
            // Two quick clicks on a button are two clicks.
            Some(_) => self.mouse_down(x, y),
        }
    }

    pub fn right_click(&mut self, x: i32, y: i32) {
        self.open_menu(x, y);
    }

    fn open_menu(&mut self, x: i32, y: i32) {
        let mut at = POINT { x, y };
        let _ = unsafe { ClientToScreen(self.window, &mut at) };
        self.later.push(Later::Menu(at));
    }

    pub fn menu_by_key(&mut self) {
        let area = self.layout.picture;
        self.open_menu(area.l + self.px(20), area.t + self.px(20));
    }

    /// Zooms at the mouse, or goes through the folder while Shift is held.
    pub fn wheel(&mut self, delta: i32, (x, y): (i32, i32)) {
        if is_held(VK_SHIFT) {
            return self.run(if delta > 0 {
                Command::Previous
            } else {
                Command::Next
            });
        }
        let mut at = POINT { x, y };
        let _ = unsafe { ScreenToClient(self.window, &mut at) };
        // A touchpad sends many small steps.
        let notches = delta as f64 / WHEEL_DELTA as f64;
        self.zoom(|view, size, area| view.zoom_by(notches, size, area, (at.x, at.y)));
    }

    /// Returns whether the key means anything.
    pub fn key(&mut self, key: u16, again: bool) -> bool {
        let held = Held {
            ctrl: is_held(VK_CONTROL),
            shift: is_held(VK_SHIFT),
        };
        let Some(command) = Command::of_key(key, held) else {
            return false;
        };
        // While a key is held down, every picture is seen, even if opening them takes longer than
        // the keyboard waits.
        let skip = again && (!command.repeats() || self.is_waiting());
        if !skip {
            self.run(command);
        }
        true
    }
}
