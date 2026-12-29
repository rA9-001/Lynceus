//! Plays animations. The window only shows what this puts in front of it.

use crate::{
    decode::{Animation, Pixels},
    event::{Event, Post},
};
use std::{
    sync::{Arc, Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};

/// As long as all frames fit into this many bytes, they are kept and not decoded every time.
const KEEP: usize = 64 << 20;

#[derive(Default)]
struct State {
    paused: bool,
    /// The window cannot be seen.
    hidden: bool,
    /// How many frames to go on by while it is paused.
    steps: usize,
    stopped: bool,
    frame: Option<Arc<Pixels>>,
}

/// Stops when it is dropped.
pub struct Player {
    shared: Arc<(Mutex<State>, Condvar)>,
}

impl Player {
    /// Tells the window with this number whenever there is a new frame.
    pub fn start(animation: Animation, id: u64, post: Post) -> Self {
        let shared: Arc<(Mutex<State>, Condvar)> = Default::default();
        let theirs = shared.clone();
        let thread = thread::Builder::new().stack_size(16 << 20);
        let _ = thread.spawn(move || {
            // Otherwise, Windows wakes nobody more often than 64 times a second.
            unsafe { timeBeginPeriod(1) };
            play(&animation, &theirs, || post.send(Event::Frame(id)));
            unsafe { timeEndPeriod(1) };
        });
        Self { shared }
    }

    fn change<R>(&self, change: impl FnOnce(&mut State) -> R) -> R {
        let result = change(&mut self.shared.0.lock().unwrap());
        self.shared.1.notify_all();
        result
    }

    /// The latest frame, if there is one that has not been shown.
    pub fn frame(&self) -> Option<Arc<Pixels>> {
        self.shared.0.lock().unwrap().frame.take()
    }

    pub fn is_paused(&self) -> bool {
        self.shared.0.lock().unwrap().paused
    }

    pub fn pause(&self, paused: bool) {
        self.change(|state| (state.paused, state.steps) = (paused, 0));
    }

    /// Stops at the next frame.
    pub fn step(&self) {
        self.change(|state| {
            state.paused = true;
            state.steps += 1;
        });
    }

    pub fn hide(&self, hidden: bool) {
        self.change(|state| state.hidden = hidden);
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.change(|state| state.stopped = true);
    }
}

fn play(animation: &Animation, shared: &(Mutex<State>, Condvar), tell: impl Fn()) {
    let mut due = Instant::now();
    let mut kept: Vec<(Arc<Pixels>, Duration)> = Vec::new();
    let mut size = 0;
    let mut count = 0;
    for frame in animation.frames() {
        let pixels = Arc::new(frame.pixels);
        size += pixels.data.len() * 4;
        if size <= KEEP {
            kept.push((pixels.clone(), frame.delay));
        } else {
            kept = Vec::new();
        }
        count += 1;
        if !show(shared, pixels, frame.delay, &mut due, &tell) {
            return;
        }
    }
    // One frame is a picture.
    if count < 2 {
        return;
    }
    loop {
        if size <= KEEP {
            for (pixels, delay) in &kept {
                if !show(shared, pixels.clone(), *delay, &mut due, &tell) {
                    return;
                }
            }
        } else {
            for frame in animation.frames() {
                if !show(shared, Arc::new(frame.pixels), frame.delay, &mut due, &tell) {
                    return;
                }
            }
        }
    }
}

/// Waits until it is time for this frame. Returns whether to go on.
fn show(
    (state, changed): &(Mutex<State>, Condvar),
    pixels: Arc<Pixels>,
    delay: Duration,
    due: &mut Instant,
    tell: impl Fn(),
) -> bool {
    let mut now = state.lock().unwrap();
    loop {
        if now.stopped {
            return false;
        }
        if now.steps > 0 {
            now.steps -= 1;
            *due = Instant::now();
            break;
        }
        if now.paused || now.hidden {
            now = changed.wait(now).unwrap();
            *due = Instant::now();
            continue;
        }
        let left = due.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        now = changed.wait_timeout(now, left).unwrap().0;
    }
    now.frame = Some(pixels);
    drop(now);
    // What took too long is not made up for, or everything after it would rush by.
    *due = (*due).max(Instant::now() - delay / 2) + delay;
    tell();
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode;
    use std::{path::Path, sync::mpsc::channel};

    /// Two frames of one pixel, red and blue, for 20 ms each.
    const BLINK: &[u8] = b"GIF89a\x01\0\x01\0\x80\0\0\xFF\0\0\0\0\xFF\
        !\xF9\x04\0\x02\0\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0\
        !\xF9\x04\0\x02\0\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x02L\x01\0;";

    #[test]
    fn frames_come_one_after_the_other_until_somebody_stops_them() {
        let picture = decode::read(BLINK.to_vec(), Path::new("blink.gif"), 0, (9, 9)).unwrap();
        let (sender, events) = channel();
        let player = Player::start(picture.animation.unwrap(), 7, Post(sender));
        let next = || {
            let event = events.recv_timeout(Duration::from_secs(20)).unwrap();
            assert!(matches!(event, Event::Frame(7)));
            player.frame().map(|frame| frame.data[0])
        };
        let begin = Instant::now();
        let mut colours: Vec<u32> = (0..6).filter_map(|_| next()).collect();
        assert!(
            begin.elapsed() >= Duration::from_millis(90),
            "{:?}",
            begin.elapsed()
        );
        colours.dedup();
        assert!(colours.len() > 1 && colours.contains(&0xFFFF_0000));

        player.pause(true);
        thread::sleep(Duration::from_millis(50));
        while events.try_recv().is_ok() {}
        thread::sleep(Duration::from_millis(80));
        assert!(
            events.try_recv().is_err(),
            "nothing moves while it is paused"
        );
        player.step();
        assert!(next().is_some() && player.is_paused());
        drop(player);
        assert!(
            events.recv_timeout(Duration::from_secs(20)).is_err(),
            "the thread has ended"
        );
    }
}
