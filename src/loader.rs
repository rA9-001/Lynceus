//! Opens pictures in the background, so that the window never waits for a file.
//!
//! What is wanted can change faster than files can be opened. That is why there is no line to
//! stand in: every request replaces the one before, and only what has begun is finished.

use crate::{
    decode,
    event::{Event, Post},
    folder::same,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    thread,
    time::SystemTime,
};

/// One of the pictures in a file. Most files have only one.
#[derive(Clone, Debug)]
pub struct Page {
    pub path: PathBuf,
    pub number: usize,
}

impl Page {
    pub fn first(path: PathBuf) -> Self {
        Self { path, number: 0 }
    }
}

impl PartialEq for Page {
    fn eq(&self, other: &Self) -> bool {
        self.number == other.number && same(&self.path, &other.path)
    }
}

/// Changes when somebody writes to the file.
pub type Stamp = Option<(SystemTime, u64)>;

pub fn stamp(path: &Path) -> Stamp {
    let data = std::fs::metadata(path).ok()?;
    Some((data.modified().ok()?, data.len()))
}

/// The one that is wanted, and the ones before and after it.
const WORKERS: usize = 3;
/// Some decoders call themselves for every level of a file.
const STACK: usize = 16 << 20;

#[derive(Default)]
struct State {
    wanted: Vec<Page>,
    busy: Vec<Page>,
    fit: (u32, u32),
}

pub struct Loader {
    shared: Arc<(Mutex<State>, Condvar)>,
}

impl Loader {
    pub fn new(post: Post) -> Self {
        let shared: Arc<(Mutex<State>, Condvar)> = Default::default();
        for _ in 0..WORKERS {
            let (shared, post) = (shared.clone(), post.clone());
            let worker = thread::Builder::new().stack_size(STACK);
            let _ = worker.spawn(move || work(&shared, &post));
        }
        Self { shared }
    }

    /// Opens these, the most important one first, and forgets what was wanted before. `fit` is
    /// how much room there is, for files without a size of their own.
    pub fn want(&self, pages: Vec<Page>, fit: (u32, u32)) {
        let (state, changed) = &*self.shared;
        let mut state = state.lock().unwrap();
        state.wanted = pages;
        state.fit = fit;
        changed.notify_all();
    }
}

fn work(shared: &(Mutex<State>, Condvar), post: &Post) {
    let (state, changed) = shared;
    loop {
        let mut now = state.lock().unwrap();
        let (page, fit) = loop {
            let State { wanted, busy, fit } = &mut *now;
            wanted.retain(|page| !busy.contains(page));
            if !wanted.is_empty() {
                let page = wanted.remove(0);
                busy.push(page.clone());
                break (page, *fit);
            }
            now = changed.wait(now).unwrap();
        };
        drop(now);
        // Before it is read. If it changes while that happens, it is read again later.
        let stamp = stamp(&page.path);
        let result = decode::open(&page.path, page.number, fit).map(Arc::new);
        state.lock().unwrap().busy.retain(|busy| *busy != page);
        post.send(Event::Loaded(page, stamp, result));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc::channel, time::Duration};

    #[test]
    fn everything_wanted_arrives_even_what_cannot_be_opened() {
        let place = std::env::temp_dir().join(format!("lynceus-loader-{}", std::process::id()));
        std::fs::create_dir_all(&place).unwrap();
        let good = place.join("good.ppm");
        std::fs::write(&good, b"P6 1 1 255 \x01\x02\x03").unwrap();
        let (sender, events) = channel();
        let loader = Loader::new(Post(sender));
        let pages = [good.clone(), place.join("gone.png")].map(Page::first);
        loader.want(pages.to_vec(), (100, 100));
        for _ in 0..2 {
            let Ok(Event::Loaded(page, stamp, result)) =
                events.recv_timeout(Duration::from_secs(20))
            else {
                panic!("nothing came");
            };
            let is_good = page == pages[0];
            assert_eq!((stamp.is_some(), result.is_ok()), (is_good, is_good));
        }
        std::fs::remove_dir_all(place).unwrap();
    }
}
