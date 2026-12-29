//! What the threads in the background tell the window.

use crate::{
    decode::{self, Picture, Pixels},
    loader::{Page, Stamp},
};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicIsize, Ordering::*},
        mpsc::Sender,
    },
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::WindowsAndMessaging::{PostMessageW, WM_APP},
};

/// Tells the window to look at its events.
pub const WM_EVENT: u32 = WM_APP + 1;

pub enum Event {
    /// A picture was opened, or not.
    Loaded(Page, Stamp, decode::Result<Arc<Picture>>),
    /// The pictures next to this file, in the order of the Explorer, and the state it is in.
    Listed(PathBuf, Vec<PathBuf>, Stamp),
    /// The next frame of this animation is due.
    Frame(u64),
    /// The drawing with this number, in another size.
    Drawn(u64, Pixels),
    /// A file dialog was closed with this choice.
    Open(PathBuf),
    /// Something else did not work.
    Failed(String),
    /// A copy was written, or not.
    Saved(Result<PathBuf, String>),
    /// A file went to the recycle bin, or not.
    Deleted(PathBuf, Result<(), String>),
}

/// The window, once there is one. The first picture is opened before that.
static WINDOW: AtomicIsize = AtomicIsize::new(0);

pub fn set_window(window: HWND) {
    WINDOW.store(window.0 as isize, SeqCst);
    wake();
}

fn wake() {
    let window = WINDOW.load(SeqCst);
    if window != 0 {
        let window = Some(HWND(window as _));
        let _ = unsafe { PostMessageW(window, WM_EVENT, WPARAM(0), LPARAM(0)) };
    }
}

/// The way to the window. Any thread can have one.
#[derive(Clone)]
pub struct Post(pub Sender<Event>);

impl Post {
    pub fn send(&self, event: Event) {
        // The window closed in the meantime, and nobody needs the answer any more.
        if self.0.send(event).is_ok() {
            wake();
        }
    }
}
