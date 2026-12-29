//! The window, and what belongs to it.

mod command;
mod draw;
mod frame;
mod input;
mod layout;

use crate::{
    associations, clipboard,
    decode::{self, Error, Picture, Pixels, Turn},
    event::{self, Event, Post, WM_EVENT},
    folder::{self, Folder, same},
    gfx::{Canvas, Rect},
    loader::{self, Loader, Page, Stamp},
    loc::{self, Key, t, tf},
    player::Player,
    scale::Scaler,
    settings::Settings,
    shell,
    theme::Theme,
    view::{Placement, View, Zoom},
};
use command::Command;
pub use layout::Hit;
use layout::Layout;
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{Receiver, channel},
    },
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{
            LibraryLoader::GetModuleHandleW,
            Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, SetThreadExecutionState},
        },
        UI::{
            Controls::WM_MOUSELEAVE,
            HiDpi::GetDpiForWindow,
            Shell::{DragAcceptFiles, DragFinish, HDROP},
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, PCWSTR, w},
};

/// How long the window waits for its first picture. A window that appears complete feels faster
/// than one that appears empty and is filled a moment later.
const FIRST: Duration = Duration::from_millis(150);
/// How much memory the pictures may take that are not on the screen.
const SPARE: usize = 256 << 20;
/// How long one picture stays in a slideshow, in milliseconds.
const SLIDE: u32 = 4000;

const NOTICE_TIMER: usize = 1;
const SLIDE_TIMER: usize = 2;
const CURSOR_TIMER: usize = 3;

pub enum Content {
    Picture(Arc<Picture>),
    /// And why it cannot be shown.
    Broken(String),
}

/// What is in the window right now.
pub struct Shown {
    /// Nothing if it came from the clipboard.
    pub page: Option<Page>,
    pub stamp: Stamp,
    pub content: Content,
    /// What the user did to it, on top of what the camera says.
    pub turn: Turn,
    /// The frame that is seen, turned already.
    pub pixels: Arc<Pixels>,
    /// Another one for every picture that is opened.
    pub id: u64,
    /// Another one whenever the pixels change.
    pub version: u64,
}

/// A picture that is not on the screen, but may be the next one.
struct Spare {
    page: Page,
    stamp: Stamp,
    picture: Arc<Picture>,
}

/// Something that handles messages of its own, or changes the window. It has to wait until the
/// message that led to it is done.
enum Later {
    Menu(POINT),
    FullScreen,
    Minimise,
    Maximise,
    Close,
}

pub struct App {
    window: HWND,
    title: String,
    dpi: u32,
    theme: Theme,
    /// Only missing while it is being drawn on.
    canvas: Option<Canvas>,
    layout: Layout,
    settings: Settings,
    post: Post,
    events: Receiver<Event>,
    loader: Loader,

    folder: Folder,
    /// Where the picture is in the folder, or was if it is gone.
    at: usize,
    /// The way the user goes through the folder.
    backwards: bool,
    /// What has to be on the screen. It gets there as soon as it is opened.
    wanted: Option<Page>,
    shown: Option<Shown>,
    spares: Vec<Spare>,
    view: View,
    scaler: Scaler,
    player: Option<Player>,
    /// A drawing is on its way in another size.
    drawing: bool,
    count: u64,

    /// A message on the picture that goes away by itself.
    notice: Option<String>,
    slideshow: bool,
    hot: Option<Hit>,
    /// The arrow that is shown because the mouse is close to it.
    near: Option<Command>,
    press: Option<input::Press>,
    /// In full screen, the title bar comes when the mouse touches the upper edge.
    bar: bool,
    focused: bool,
    later: Vec<Later>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Does something with the window. Afterwards, whatever opens a menu or changes the window gets
/// its turn: that leads to messages of its own, which must not find the window in the middle of
/// something. `None` if that is the case already.
pub fn with<R>(act: impl FnOnce(&mut App) -> R) -> Option<R> {
    let (result, later) = APP.with(|app| {
        let mut app = app.try_borrow_mut().ok()?;
        let app = app.as_mut()?;
        let result = act(app);
        Some((result, std::mem::take(&mut app.later)))
    })?;
    later.into_iter().for_each(run_later);
    Some(result)
}

/// The same for when there is no result.
fn act(act: impl FnOnce(&mut App)) {
    with(act);
}

fn run_later(later: Later) {
    let Some(window) = with(|app| app.window) else {
        return;
    };
    match later {
        Later::Menu(at) => {
            let state = with(|app| app.state()).unwrap_or_default();
            if let Some(command) = shell::menu(window, at, &command::menu(state)) {
                with(|app| app.run(command));
            }
        }
        Later::FullScreen => {
            frame::toggle_full(window);
            with(App::full_changed);
        }
        Later::Minimise => drop(unsafe { ShowWindow(window, SW_MINIMIZE) }),
        Later::Maximise => frame::toggle_maximised(window),
        Later::Close => {
            let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
    }
}

pub fn run(path: Option<PathBuf>, settings: Settings) {
    let (sender, events) = channel();
    let post = Post(sender);
    let mut app = App {
        window: HWND::default(),
        title: String::new(),
        dpi: 96,
        theme: Theme::of_windows(),
        canvas: None,
        layout: Layout::default(),
        settings,
        loader: Loader::new(post.clone()),
        post,
        events,
        folder: Folder::default(),
        at: 0,
        backwards: false,
        wanted: None,
        shown: None,
        spares: Vec::new(),
        view: View::default(),
        scaler: Scaler::default(),
        player: None,
        drawing: false,
        count: 0,
        notice: None,
        slideshow: false,
        hot: None,
        near: None,
        press: None,
        bar: false,
        focused: true,
        later: Vec::new(),
    };
    // The file and the window need time, and not each other.
    if let Some(path) = path {
        app.open(path);
    }
    let icon = thread::spawn(frame::load_icon);
    let Some(window) = frame::create(&app) else {
        return;
    };
    app.window = window;
    app.title.clear();
    app.scale(unsafe { GetDpiForWindow(window) });
    frame::set_icon(window, icon.join().unwrap_or_default());
    app.await_picture(FIRST);
    APP.set(Some(app));
    event::set_window(window);
    with(|app| {
        app.theme.apply(window);
        app.redraw();
    });
    frame::show(window);

    // None of this is needed for the first picture.
    unsafe { DragAcceptFiles(window, true) };
    thread::spawn(associations::repair);

    let mut message = MSG::default();
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    APP.take();
}

impl App {
    fn size(&self) -> (i32, i32) {
        let mut area = RECT::default();
        let _ = unsafe { GetClientRect(self.window, &mut area) };
        (area.right, area.bottom)
    }

    /// Makes the fonts for a display with this many dots per inch.
    fn scale(&mut self, dpi: u32) {
        self.dpi = dpi;
        match &mut self.canvas {
            Some(canvas) => canvas.scale(dpi),
            None => self.canvas = Some(Canvas::new(dpi)),
        }
        self.redraw();
    }

    /// Draws everything again. All of it is quick, and what did not change stays as it was.
    fn redraw(&mut self) {
        let name = self.name();
        let title = if name.is_empty() {
            "Lynceus".into()
        } else {
            format!("{name} – Lynceus")
        };
        if self.title != title {
            let _ = unsafe { SetWindowTextW(self.window, &HSTRING::from(&title)) };
            self.title = title;
        }
        let _ = unsafe { InvalidateRect(Some(self.window), None, false) };
    }

    fn timer(&self, timer: usize, time: u32) {
        unsafe { SetTimer(Some(self.window), timer, time, None) };
    }

    fn stop_timer(&self, timer: usize) {
        let _ = unsafe { KillTimer(Some(self.window), timer) };
    }

    fn say(&mut self, text: impl Into<String>) {
        self.notice = Some(text.into());
        self.timer(NOTICE_TIMER, 2500);
        self.redraw();
    }

    fn fail(&mut self, why: &str) {
        self.say(tf(Key::Failed, &[why]));
    }

    // ---------- What is there ----------

    fn picture(&self) -> Option<&Picture> {
        match &self.shown.as_ref()?.content {
            Content::Picture(picture) => Some(picture),
            Content::Broken(_) => None,
        }
    }

    /// The file on the screen, or the one that is about to be.
    fn file(&self) -> Option<&Path> {
        let shown = self.shown.as_ref().and_then(|shown| shown.page.as_ref());
        self.wanted
            .as_ref()
            .or(shown)
            .map(|page| page.path.as_path())
    }

    /// Another picture is wanted than the one on the screen.
    fn is_waiting(&self) -> bool {
        self.wanted.is_some()
    }

    fn name(&self) -> String {
        match self.file() {
            Some(path) => path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
            None if self.shown.is_some() => t(Key::Clipboard).into(),
            None => String::new(),
        }
    }

    /// Which picture of the folder it is, counted from 1.
    fn position(&self) -> Option<(usize, usize)> {
        let position = self.folder.position(self.file()?)?;
        Some((position + 1, self.folder.files.len()))
    }

    /// Width and height as they are seen.
    fn picture_size(&self) -> Option<(u32, u32)> {
        let turn = self.shown.as_ref()?.turn;
        let picture = self.picture()?;
        Some(turn.size(picture.width, picture.height))
    }

    fn placement(&self) -> Option<Placement> {
        Some(self.view.place(self.picture_size()?, self.layout.picture))
    }

    fn state(&self) -> command::State {
        command::State {
            picture: self.picture().is_some(),
            file: self.file().is_some(),
            info: self.settings.info,
            full: frame::is_full(),
            start_maximised: self.settings.start_maximized,
            slideshow: self.slideshow,
            plays: self.player.as_ref().map(|player| !player.is_paused()),
        }
    }

    // ---------- Opening ----------

    /// Opens a file and looks what else is in its folder. For a folder, that is its first picture.
    fn open(&mut self, path: PathBuf) {
        if path.is_dir() {
            let files = folder::scan(&path, None);
            let Some(first) = files.first().cloned() else {
                return self.say(t(Key::NoPictures));
            };
            self.folder = Folder { files };
            self.at = 0;
            return self.show(Page::first(first));
        }
        self.folder = Folder::default();
        self.show(Page::first(path));
        self.look_around();
    }

    /// Reads the folder again, in the background.
    fn look_around(&self) {
        let Some(file) = self.file().map(Path::to_path_buf) else {
            return;
        };
        let post = self.post.clone();
        thread::spawn(move || {
            let folder = file.parent().unwrap_or(Path::new("")).to_path_buf();
            let files = folder::scan(&folder, Some(&file));
            let stamp = loader::stamp(&file);
            post.send(Event::Listed(file, files, stamp));
        });
    }

    /// How large a picture without a size of its own should be.
    fn room(&self) -> (u32, u32) {
        let area = self.layout.picture;
        if area.is_empty() {
            // Before there is a window.
            return unsafe {
                let (width, height) =
                    (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
                (width as u32, height as u32)
            };
        }
        (area.w() as u32, area.h() as u32)
    }

    /// Brings a picture to the screen, at once if it is there already.
    fn show(&mut self, page: Page) {
        self.at = self.folder.position(&page.path).unwrap_or(self.at);
        let spare = self.spares.iter().position(|spare| spare.page == page);
        self.wanted = Some(page.clone());
        if let Some(spare) = spare.map(|spare| self.spares.remove(spare))
            // Maybe somebody has changed the file since then.
            && spare.stamp == loader::stamp(&page.path)
        {
            self.put_up(page, spare.stamp, Ok(spare.picture));
        } else {
            self.loader.want(vec![page], self.room());
        }
        self.redraw();
    }

    fn put_up(&mut self, page: Page, stamp: Stamp, result: decode::Result<Arc<Picture>>) {
        self.wanted = None;
        let before = self.shown.take();
        let same = before.as_ref().and_then(|shown| shown.page.as_ref()) == Some(&page);
        let turn = before.as_ref().filter(|_| same).map(|shown| shown.turn);
        self.put(Some(page), stamp, result, turn.unwrap_or_default());
        self.put_aside(before);
        if !same {
            self.reset_view();
        }
        self.prepare_neighbours();
        self.redraw();
    }

    /// Puts something on the screen, wherever it comes from.
    fn put(
        &mut self,
        page: Option<Page>,
        stamp: Stamp,
        result: decode::Result<Arc<Picture>>,
        turn: Turn,
    ) {
        self.player = None;
        self.drawing = false;
        self.count += 1;
        let id = self.count;
        let (content, pixels) = match result {
            Ok(picture) => {
                if let Some(animation) = &picture.animation {
                    self.player = Some(Player::start(animation.clone(), id, self.post.clone()));
                }
                let pixels = turned(&picture.pixels, turn);
                (Content::Picture(picture), pixels)
            }
            Err(error) => (Content::Broken(explain(&error)), Default::default()),
        };
        self.shown = Some(Shown {
            page,
            stamp,
            content,
            turn,
            pixels,
            id,
            version: id,
        });
        self.restart_slide();
    }

    fn reset_view(&mut self) {
        // A drawing has no size at which it looks best.
        let drawing = self
            .picture()
            .is_some_and(|picture| picture.drawing.is_some());
        self.view = View::new(if drawing { Zoom::Fill } else { Zoom::Fit });
    }

    /// Keeps a picture that is no longer on the screen, because one often goes back.
    fn put_aside(&mut self, shown: Option<Shown>) {
        match shown {
            Some(Shown {
                page: Some(page),
                stamp,
                content: Content::Picture(picture),
                ..
            }) => self.keep(page, stamp, picture),
            _ => self.tidy(),
        }
    }

    fn keep(&mut self, page: Page, stamp: Stamp, picture: Arc<Picture>) {
        self.spares.retain(|spare| spare.page != page);
        self.spares.push(Spare {
            page,
            stamp,
            picture,
        });
        self.tidy();
    }

    /// Drops what is more than one key away, and what takes too much memory.
    fn tidy(&mut self) {
        let near = self.neighbours();
        let distance = |spare: &Spare| near.iter().position(|page| *page == spare.page);
        self.spares.retain(|spare| distance(spare).is_some());
        self.spares.sort_by_key(distance);
        let mut size = 0;
        self.spares.retain(|spare| {
            size += spare.picture.size();
            size <= SPARE
        });
    }

    /// The pictures one gets to with one key, the most likely one first.
    fn neighbours(&self) -> Vec<Page> {
        let Some(file) = self.file() else {
            return Vec::new();
        };
        let mut distances = [1, -1];
        if self.backwards {
            distances.reverse();
        }
        let near = distances
            .iter()
            .filter_map(|&distance| self.folder.neighbour(file, distance));
        let near = near.filter(|path| !same(path, file)).cloned();
        near.map(Page::first).collect()
    }

    /// Opens what probably comes next, so that it is there when it is wanted.
    fn prepare_neighbours(&mut self) {
        if self.is_waiting() {
            return;
        }
        let mut pages = self.neighbours();
        pages.retain(|page| self.spares.iter().all(|spare| spare.page != *page));
        self.loader.want(pages, self.room());
    }

    /// Goes that many pictures on.
    fn step(&mut self, distance: isize) {
        self.backwards = distance < 0;
        let Some(file) = self.file() else {
            return;
        };
        let next = match self.folder.position(file) {
            Some(_) => self.folder.neighbour(file, distance),
            // The file is gone, and the one after it has its place now.
            None => {
                let at = self.at as isize + distance.min(0);
                let count = self.folder.files.len().max(1) as isize;
                self.folder.files.get(at.rem_euclid(count) as usize)
            }
        };
        if let Some(next) = next.filter(|next| !same(next, file)).cloned() {
            self.show(Page::first(next));
        }
    }

    fn go_to(&mut self, last: bool) {
        let files = &self.folder.files;
        let file = if last { files.last() } else { files.first() };
        if let Some(file) = file.cloned() {
            self.show(Page::first(file));
        }
    }

    /// Goes to another page of this file. If there is only one, to another file.
    fn step_page(&mut self, distance: isize) {
        let Some((page, pages)) = self.picture().map(|picture| (picture.page, picture.pages))
        else {
            return self.step(distance);
        };
        let shown = self.shown.as_ref().and_then(|shown| shown.page.clone());
        match page
            .checked_add_signed(distance)
            .filter(|&page| page < pages)
        {
            Some(number) if pages > 1 => {
                if let Some(shown) = shown {
                    self.show(Page { number, ..shown });
                }
            }
            _ if pages > 1 => {}
            _ => self.step(distance),
        }
    }

    /// Most pictures are there within a few milliseconds.
    fn await_picture(&mut self, longest: Duration) {
        let end = Instant::now() + longest;
        while self.is_waiting() {
            let left = end.saturating_duration_since(Instant::now());
            match self.events.recv_timeout(left) {
                Ok(event) => self.on_event(event),
                Err(_) => break,
            }
        }
    }

    // ---------- Events ----------

    fn on_events(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            self.on_event(event);
        }
    }

    fn on_event(&mut self, event: Event) {
        match event {
            Event::Loaded(page, stamp, result) => {
                if self.wanted.as_ref() == Some(&page) {
                    self.put_up(page, stamp, result);
                } else if let Ok(picture) = result {
                    self.keep(page, stamp, picture);
                }
            }
            Event::Listed(file, files, stamp) => self.listed(&file, files, stamp),
            Event::Frame(id) => self.next_frame(id),
            Event::Drawn(id, pixels) => {
                self.drawing = false;
                if self.shown.as_ref().is_some_and(|shown| shown.id == id) {
                    self.replace_pixels(Arc::new(pixels));
                }
            }
            Event::Open(path) => self.open(path),
            Event::Saved(Ok(path)) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                self.say(tf(Key::Saved, &[&name]));
                self.look_around();
            }
            Event::Saved(Err(why)) | Event::Deleted(_, Err(why)) | Event::Failed(why) => {
                self.fail(&why)
            }
            Event::Deleted(path, Ok(())) => self.deleted(&path),
        }
    }

    fn listed(&mut self, file: &Path, files: Vec<PathBuf>, stamp: Stamp) {
        // The user may be in another folder already.
        if self.file().is_none_or(|now| now.parent() != file.parent()) {
            return;
        }
        self.folder = Folder { files };
        if let Some(position) = self.file().and_then(|file| self.folder.position(file)) {
            self.at = position;
        }
        let shown = self.shown.as_ref();
        let changed = shown.filter(|shown| shown.stamp != stamp && stamp.is_some());
        let page = changed.and_then(|shown| shown.page.clone());
        match page.filter(|page| same(&page.path, file) && !self.is_waiting()) {
            Some(page) => self.show(page),
            None => self.prepare_neighbours(),
        }
        self.redraw();
    }

    fn deleted(&mut self, path: &Path) {
        self.spares.retain(|spare| !same(&spare.page.path, path));
        let was_shown = self.file().is_some_and(|file| same(file, path));
        let next = self.folder.remove(path);
        if !was_shown {
            return self.redraw();
        }
        self.shown = None;
        self.player = None;
        self.wanted = None;
        match next {
            Some(next) => {
                self.show(Page::first(next));
                self.say(t(Key::Deleted));
            }
            None => self.say(t(Key::LastDeleted)),
        }
    }

    // ---------- Pixels ----------

    /// Other pixels for the same picture: a frame, or a drawing in another size.
    fn replace_pixels(&mut self, pixels: Arc<Pixels>) {
        self.count += 1;
        if let Some(shown) = &mut self.shown {
            shown.pixels = turned(&pixels, shown.turn);
            shown.version = self.count;
        }
        self.redraw();
    }

    fn next_frame(&mut self, id: u64) {
        let shown = self.shown.as_ref().is_some_and(|shown| shown.id == id);
        if let Some(frame) = self
            .player
            .as_ref()
            .filter(|_| shown)
            .and_then(Player::frame)
        {
            self.replace_pixels(frame);
        }
    }

    /// Turns or mirrors what is on the screen. The file stays as it is.
    fn turn(&mut self, change: impl Fn(Turn) -> Turn) {
        let Some(shown) = &mut self.shown else {
            return;
        };
        let now = change(Turn::default());
        shown.turn = change(shown.turn);
        shown.pixels = turned(&shown.pixels, now);
        self.count += 1;
        shown.version = self.count;
        if !matches!(self.view.zoom, Zoom::Fill) {
            self.view = View::default();
        }
        self.redraw();
    }

    /// Draws a drawing again if it is shown larger than it was drawn.
    fn refine(&mut self) {
        let (Some(placement), Some(shown)) = (self.placement(), &self.shown) else {
            return;
        };
        let Content::Picture(picture) = &shown.content else {
            return;
        };
        let Some(drawing) = picture.drawing.clone().filter(|_| !self.drawing) else {
            return;
        };
        let zoom = drawing.possible(placement.zoom as f32);
        let across = shown.turn.size(shown.pixels.width, shown.pixels.height).0;
        if zoom * picture.width as f32 <= across as f32 * 1.02 {
            return;
        }
        self.drawing = true;
        let (id, post) = (shown.id, self.post.clone());
        thread::spawn(move || {
            if let Ok(pixels) = drawing.render(zoom) {
                post.send(Event::Drawn(id, pixels));
            }
        });
    }

    fn zoom(&mut self, zoom: impl FnOnce(&mut View, (u32, u32), Rect)) {
        if let Some(size) = self.picture_size() {
            zoom(&mut self.view, size, self.layout.picture);
            self.refine();
            self.redraw();
        }
    }

    // ---------- Commands ----------

    fn run(&mut self, command: Command) {
        let middle = {
            let area = self.layout.picture;
            ((area.l + area.r) / 2, (area.t + area.b) / 2)
        };
        match command {
            Command::Next => self.step(1),
            Command::Previous => self.step(-1),
            Command::First => self.go_to(false),
            Command::Last => self.go_to(true),
            Command::NextPage => self.step_page(1),
            Command::PreviousPage => self.step_page(-1),
            Command::ZoomIn => self.zoom(|view, size, area| view.zoom_by(1.0, size, area, middle)),
            Command::ZoomOut => {
                self.zoom(|view, size, area| view.zoom_by(-1.0, size, area, middle))
            }
            Command::Fit => self.zoom(|view, _, _| *view = View::new(Zoom::Fill)),
            Command::Actual => self.zoom(|view, size, area| view.zoom_to(1.0, size, area, middle)),
            Command::ToggleZoom => self.toggle_zoom(middle),
            Command::Pan(x, y) => {
                let step = self.px(80);
                self.zoom(|view, size, area| view.pan(-x * step, -y * step, size, area));
            }
            Command::RotateRight => self.turn(|turn| turn.right(1)),
            Command::RotateLeft => self.turn(|turn| turn.right(3)),
            Command::FlipAcross => self.turn(Turn::flipped),
            Command::FlipDown => self.turn(|turn| turn.flipped().right(2)),
            Command::Space => match &self.player {
                Some(player) => {
                    let paused = !player.is_paused();
                    player.pause(paused);
                    if paused {
                        self.say(t(Key::Paused));
                    } else {
                        self.notice = None;
                        self.redraw();
                    }
                }
                None => self.step(1),
            },
            Command::StepFrame => {
                if let Some(player) = &self.player {
                    player.step();
                }
            }
            Command::FullScreen => self.later.push(Later::FullScreen),
            Command::Slideshow => self.toggle_slideshow(),
            Command::Info => {
                let info = !self.settings.info;
                self.settings.change(|settings| settings.info = info);
                self.redraw();
            }
            Command::Open => {
                let folder = self.file().and_then(Path::parent).map(Path::to_path_buf);
                shell::ask_for_file(self.window, folder, self.post.clone());
            }
            Command::Save => {
                if let Some(pixels) = self.pixels() {
                    let near = self.file().map(Path::to_path_buf);
                    shell::save_copy(self.window, pixels, near, self.post.clone());
                }
            }
            Command::Copy => self.copy(),
            Command::CopyPath => {
                let path = self.file().map(|path| path.display().to_string());
                match path.map(|path| clipboard::set_text(self.window, &path)) {
                    Some(Ok(())) => self.say(t(Key::PathCopied)),
                    Some(Err(error)) => self.fail(&error.message()),
                    None => {}
                }
            }
            Command::Paste => self.paste(),
            Command::Delete => {
                // Never one that nobody has seen yet.
                let seen = self.file().filter(|_| !self.is_waiting());
                if let Some(path) = seen.map(Path::to_path_buf) {
                    shell::recycle(self.window, path, self.post.clone());
                }
            }
            Command::Reveal => {
                if let Some(path) = self.file() {
                    shell::reveal(path.to_path_buf());
                }
            }
            Command::OpenWith => {
                if let Some(path) = self.file() {
                    shell::open_with(self.window, path.to_path_buf());
                }
            }
            Command::Print => {
                if let Some(pixels) = self.pixels() {
                    // What was turned is printed the way it is seen.
                    let turned = self
                        .shown
                        .as_ref()
                        .is_some_and(|s| s.turn != Turn::default());
                    let path = self.file().filter(|_| !turned).map(Path::to_path_buf);
                    shell::print(pixels, path, self.post.clone());
                }
            }
            Command::Reload => {
                self.spares.clear();
                if let Some(page) = self.shown.as_ref().and_then(|shown| shown.page.clone()) {
                    self.show(page);
                    self.look_around();
                }
            }
            Command::StartMaximised => {
                let maximised = !self.settings.start_maximized;
                self.settings
                    .change(|settings| settings.start_maximized = maximised);
            }
            Command::Speak(language) => {
                loc::set_language(language);
                self.settings
                    .change(|settings| settings.language = language);
                self.redraw();
            }
            Command::Default => self.toggle_default(),
            Command::About => {
                let address = HSTRING::from(env!("CARGO_PKG_REPOSITORY"));
                let _ = shell::run(&address, PCWSTR::null());
            }
            Command::Leave if self.slideshow => self.toggle_slideshow(),
            Command::Leave if frame::is_full() => self.later.push(Later::FullScreen),
            Command::Leave | Command::Close => self.later.push(Later::Close),
        }
    }

    /// The pixels on the screen, if there are any.
    fn pixels(&self) -> Option<Arc<Pixels>> {
        self.picture()?;
        self.shown.as_ref().map(|shown| shown.pixels.clone())
    }

    /// Between the whole picture and its real size.
    fn toggle_zoom(&mut self, at: (i32, i32)) {
        let start = View::default();
        self.zoom(|view, size, area| {
            let whole = view.scale(size, area) <= start.scale(size, area) * 1.001;
            let small = start.scale(size, area) == 1.0;
            *view = match (whole, small) {
                // It is there in its real size already, so it gets as large as possible.
                (true, true) if view.zoom != Zoom::Fill => View::new(Zoom::Fill),
                (true, false) => {
                    view.zoom_to(1.0, size, area, at);
                    *view
                }
                _ => start,
            };
        });
    }

    fn copy(&mut self) {
        let Some(pixels) = self.pixels() else {
            return;
        };
        // The file is not what is seen if the picture was turned.
        let turned = self
            .shown
            .as_ref()
            .is_some_and(|shown| shown.turn != Turn::default());
        let file = self.file().filter(|_| !turned && !self.is_waiting());
        match clipboard::set_picture(self.window, &pixels, file) {
            Ok(()) => self.say(t(Key::Copied)),
            Err(error) => self.fail(&error.message()),
        }
    }

    fn paste(&mut self) {
        let found = match clipboard::get(self.window) {
            Some(clipboard::Found::Files(files)) => {
                if let Some(file) = clipboard::best(files) {
                    self.open(file);
                }
                return;
            }
            Some(clipboard::Found::Picture(data, ending)) => {
                let name = PathBuf::from("clipboard").with_extension(ending);
                decode::read(data, &name, 0, self.room()).ok()
            }
            None => None,
        };
        let Some(picture) = found else {
            return self.say(t(Key::NothingToPaste));
        };
        self.folder = Folder::default();
        self.spares.clear();
        self.wanted = None;
        self.put(None, None, Ok(Arc::new(picture)), Turn::default());
        self.reset_view();
        self.redraw();
    }

    fn toggle_default(&mut self) {
        if associations::is_on() {
            associations::remove();
            return self.redraw();
        }
        match associations::turn_on().and_then(|()| associations::open_settings()) {
            Ok(()) => self.say(t(Key::ChooseDefault)),
            Err(error) => self.fail(&error.message()),
        }
    }

    // ---------- Full screen and slideshow ----------

    fn full_changed(&mut self) {
        self.bar = false;
        self.near = None;
        self.hot = None;
        if !frame::is_full() && self.slideshow {
            self.end_slideshow();
        }
        self.arrange();
        self.refine();
        self.hide_cursor_soon();
        self.redraw();
    }

    fn toggle_slideshow(&mut self) {
        if self.slideshow {
            self.end_slideshow();
            if frame::is_full() {
                self.later.push(Later::FullScreen);
            }
        } else if self.folder.files.len() > 1 {
            self.slideshow = true;
            self.timer(SLIDE_TIMER, SLIDE);
            // The screen must not go dark, although nobody touches anything.
            unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED) };
            if !frame::is_full() {
                self.later.push(Later::FullScreen);
            }
        }
    }

    fn end_slideshow(&mut self) {
        self.slideshow = false;
        self.stop_timer(SLIDE_TIMER);
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    }

    /// Every picture gets its full time, no matter how it came to the screen.
    fn restart_slide(&mut self) {
        if self.slideshow {
            self.timer(SLIDE_TIMER, SLIDE);
        }
    }

    fn on_timer(&mut self, timer: usize) {
        match timer {
            NOTICE_TIMER => {
                self.stop_timer(timer);
                self.notice = None;
                self.redraw();
            }
            SLIDE_TIMER if !self.is_waiting() => self.step(1),
            CURSOR_TIMER => {
                self.stop_timer(timer);
                if frame::is_full() && self.hot.is_none() {
                    self.near = None;
                    self.redraw();
                    unsafe { SetCursor(None) };
                }
            }
            _ => {}
        }
    }

    // ---------- The window ----------

    fn resized(&mut self, minimised: bool) {
        if let Some(player) = &self.player {
            player.hide(minimised);
        }
        if minimised {
            // Nobody sees it, so it needs no memory for what may come next.
            self.spares.clear();
            return;
        }
        self.arrange();
        self.refine();
        self.redraw();
    }

    fn activated(&mut self, active: bool) {
        let before = std::mem::replace(&mut self.focused, active);
        if active && !before && !self.is_waiting() {
            // Something may have happened to the files in the meantime.
            self.look_around();
        }
        self.redraw();
    }

    fn close(&mut self) {
        let window = frame::placement(self.window);
        self.settings
            .change(|settings| settings.window = Some(window));
        self.player = None;
    }
}

fn turned(pixels: &Arc<Pixels>, turn: Turn) -> Arc<Pixels> {
    if turn == Turn::default() {
        pixels.clone()
    } else {
        Arc::new(pixels.turned(turn))
    }
}

fn explain(error: &Error) -> String {
    match error {
        Error::Unknown => t(Key::Unknown).into(),
        Error::TooLarge => t(Key::TooLarge).into(),
        Error::Damaged(why) => why.clone(),
        Error::File(error) => {
            // What Windows says about it, without the number Rust adds.
            let code = WIN32_ERROR(error.raw_os_error().unwrap_or_default() as u32);
            let known = code.to_hresult().message();
            if known.is_empty() {
                error.to_string()
            } else {
                known
            }
        }
    }
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let default = || unsafe { DefWindowProcW(window, message, wparam, lparam) };
    let low = |value: isize| value as i16 as i32;
    let point = (low(lparam.0), low(lparam.0 >> 16));
    match message {
        WM_NCCALCSIZE if wparam.0 != 0 => return frame::client_area(window, lparam),
        WM_NCHITTEST => return frame::hit_test(window, wparam, lparam),
        // Everything is drawn in WM_PAINT.
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => unsafe {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(window, &mut paint);
            let r = paint.rcPaint;
            with(|app| app.paint(dc, Rect::new(r.left, r.top, r.right, r.bottom)));
            let _ = EndPaint(window, &paint);
        },
        WM_SIZE => act(|app| app.resized(wparam.0 == SIZE_MINIMIZED as usize)),
        WM_EVENT => act(App::on_events),
        WM_TIMER => act(|app| app.on_timer(wparam.0)),

        WM_MOUSEMOVE => act(|app| app.mouse_moved(point.0, point.1)),
        WM_MOUSELEAVE | WM_NCMOUSELEAVE => act(App::mouse_left),
        WM_LBUTTONDOWN => act(|app| app.mouse_down(point.0, point.1)),
        WM_LBUTTONDBLCLK => act(|app| app.double_click(point.0, point.1)),
        WM_LBUTTONUP => act(|app| app.mouse_up(point.0, point.1)),
        WM_RBUTTONUP => act(|app| app.right_click(point.0, point.1)),
        WM_XBUTTONUP => {
            let back = wparam.0 >> 16 == 1;
            with(|app| {
                app.run(if back {
                    Command::Previous
                } else {
                    Command::Next
                })
            });
            return LRESULT(1);
        }
        WM_MOUSEWHEEL => act(|app| app.wheel(low(wparam.0 as isize >> 16), point)),
        WM_CAPTURECHANGED => act(|app| app.press = None),
        WM_SETCURSOR
            if low(lparam.0) == HTCLIENT as i32 && with(|app| app.set_cursor()) == Some(true) =>
        {
            return LRESULT(1);
        }
        // The button that enlarges the window belongs to Windows, which shows its layouts there.
        WM_NCMOUSEMOVE if wparam.0 == HTMAXBUTTON as usize => {
            input::track(window, true);
            with(|app| app.set_hot(Some(Hit::Maximise), None));
        }
        WM_NCMOUSEMOVE => {
            with(|app| app.set_hot(None, None));
            return default();
        }
        WM_NCLBUTTONDOWN if wparam.0 == HTMAXBUTTON as usize => {}
        WM_NCLBUTTONUP if wparam.0 == HTMAXBUTTON as usize => frame::toggle_maximised(window),
        WM_NCRBUTTONUP if wparam.0 == HTCAPTION as usize => {
            let at = POINT {
                x: point.0,
                y: point.1,
            };
            with(|app| app.later.push(Later::Menu(at)));
        }

        WM_KEYDOWN => {
            let again = lparam.0 >> 30 & 1 == 1;
            if with(|app| app.key(wparam.0 as u16, again)) != Some(true) {
                return default();
            }
        }
        WM_CONTEXTMENU if lparam.0 == -1 => act(App::menu_by_key),
        WM_DROPFILES => {
            let list = HDROP(wparam.0 as _);
            let files = clipboard::paths(list);
            unsafe { DragFinish(list) };
            if let Some(file) = clipboard::best(files) {
                with(|app| app.open(file));
            }
        }

        WM_ACTIVATE => {
            with(|app| app.activated(wparam.0 & 0xFFFF != WA_INACTIVE as usize));
            return default();
        }
        WM_SETTINGCHANGE => act(|app| {
            let theme = Theme::of_windows();
            if app.theme != theme {
                app.theme = theme;
                theme.apply(window);
                // Even the squares behind the picture have other colours.
                app.scaler = Scaler::default();
                app.redraw();
            }
        }),
        WM_DPICHANGED => unsafe {
            with(|app| app.scale(wparam.0 as u32 & 0xFFFF));
            let r = &*(lparam.0 as *const RECT);
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            let flags = SWP_NOZORDER | SWP_NOACTIVATE;
            let _ = SetWindowPos(window, None, r.left, r.top, w, h, flags);
        },
        WM_GETMINMAXINFO => {
            let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            let dpi = unsafe { GetDpiForWindow(window) } as i32;
            info.ptMinTrackSize = POINT {
                x: 320 * dpi / 96,
                y: 220 * dpi / 96,
            };
        }
        WM_CLOSE => {
            with(App::close);
            let _ = unsafe { DestroyWindow(window) };
        }
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => return default(),
    }
    LRESULT(0)
}

const CLASS: PCWSTR = w!("Lynceus");

fn module() -> HINSTANCE {
    unsafe { GetModuleHandleW(None) }.unwrap_or_default().into()
}
