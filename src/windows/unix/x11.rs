//! The small windows of the dock and the bubble through X11. A thread of its own reads what the
//! display says and runs the timers. Without X11 there are no such windows.

use super::canvas::{Canvas, HDC};
use super::shared::{Display, Message, Rect};
use crate::linux::APP_ID;
use crate::windows::native::{HWND, NO_WINDOW, POINT};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::errors::ReplyOrIdError;
use x11rb::protocol::Event;
use x11rb::protocol::randr::{self, ConnectionExt as _};
use x11rb::protocol::shape::{ConnectionExt as _, SK, SO};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ClipOrdering, Colormap, ColormapAlloc,
    ConfigureWindowAux, ConnectionExt as _, CreateGCAux, CreateWindowAux, EventMask, Gcontext,
    ImageFormat, KeyButMask, NotifyDetail, NotifyMode, PropMode, Rectangle, StackMode, VisualClass,
    Visualid, Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// The scroll bars of X11 are buttons.
const WHEEL_UP: u8 = 4;
const WHEEL_DOWN: u8 = 5;
const PAUSE_CHECK: Duration = Duration::from_millis(100);

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        UTF8_STRING,
        WM_HINTS,
        _NET_ACTIVE_WINDOW,
        _NET_CURRENT_DESKTOP,
        _NET_WM_CM_S0,
        _NET_WM_DESKTOP,
        _NET_WM_NAME,
        _NET_WM_STATE,
        _NET_WM_STATE_ABOVE,
        _NET_WM_STATE_FULLSCREEN,
        _NET_WM_STATE_SKIP_PAGER,
        _NET_WM_STATE_SKIP_TASKBAR,
        _NET_WM_STATE_STICKY,
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_DOCK,
        _NET_WORKAREA,
    }
}

/// A window that draws itself and takes the pointer without the focus.
pub(in crate::windows) trait Handler: Send + 'static {
    /// Returns whether it did something.
    fn handle(&mut self, window: HWND, message: Message) -> bool;
}

/// What a window and its timers share between the threads.
pub(in crate::windows) struct Shared<S>(Arc<Mutex<S>>);

impl<S> Shared<S> {
    pub fn borrow(&self) -> MutexGuard<'_, S> {
        lock(&self.0)
    }

    pub fn borrow_mut(&self) -> MutexGuard<'_, S> {
        lock(&self.0)
    }
}

pub(in crate::windows) struct Popup<S> {
    pub window: HWND,
    pub state: Shared<S>,
}

type Tell = Arc<dyn Fn(Message) + Send + Sync>;

struct Shown {
    tell: Tell,
    at: Rect,
    visible: bool,
    /// The diameter of round corners, for a window that knows no transparency itself.
    round: i32,
}

struct Timer {
    window: Window,
    timer: usize,
    every: Duration,
    due: Instant,
}

#[derive(Default)]
struct Inside {
    windows: BTreeMap<Window, Shown>,
    timers: Vec<Timer>,
    /// Messages from the app itself.
    posted: Vec<(Window, Message)>,
    /// The window in front, whose state is followed.
    active: Window,
}

struct Host {
    connection: RustConnection,
    root: Window,
    atoms: Atoms,
    visual: Visualid,
    colors: Colormap,
    inside: Mutex<Inside>,
    wake: UnixStream,
}

fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn host() -> Option<&'static Host> {
    static HOST: OnceLock<Option<Host>> = OnceLock::new();
    static STARTED: OnceLock<bool> = OnceLock::new();
    if cfg!(test) || !crate::windows::system::uses_x11() {
        return None;
    }
    let (send, wakes) = UnixStream::pair().ok()?;
    let host = HOST.get_or_init(|| Host::open(send).ok()).as_ref()?;
    let started = STARTED.get_or_init(|| {
        let thread = thread::Builder::new().name("small windows".into());
        // The one that opened the host also has the other end of its stream.
        thread.spawn(move || host.run(&wakes)).is_ok()
    });
    started.then_some(host)
}

impl Host {
    fn open(wake: UnixStream) -> Result<Self, ReplyOrIdError> {
        let (connection, screen) = RustConnection::connect(None)
            .map_err(|_| x11rb::errors::ConnectionError::UnknownError)?;
        let atoms = Atoms::new(&connection)?.reply()?;
        let screen = &connection.setup().roots[screen];
        let root = screen.root;
        let deep = screen.allowed_depths.iter().find(|depth| depth.depth == 32);
        let visual = deep.and_then(|depth| {
            let mut visuals = depth.visuals.iter();
            visuals.find(|visual| visual.class == VisualClass::TRUE_COLOR)
        });
        let visual = visual.ok_or(x11rb::errors::ConnectionError::UnsupportedExtension)?;
        let visual = visual.visual_id;
        let colors = connection.generate_id()?;
        connection.create_colormap(ColormapAlloc::NONE, colors, root, visual)?;
        // The window in front, the desktops and their bars are properties of the root.
        let follow = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        connection.change_window_attributes(root, &follow)?;
        connection.randr_select_input(root, randr::NotifyMask::SCREEN_CHANGE)?;
        connection.flush()?;
        wake.set_nonblocking(true)
            .map_err(x11rb::errors::ConnectionError::IoError)?;
        Ok(Self {
            connection,
            root,
            atoms,
            visual,
            colors,
            inside: Mutex::default(),
            wake,
        })
    }

    fn inside(&self) -> MutexGuard<'_, Inside> {
        lock(&self.inside)
    }

    fn wake(&self) {
        let _ = (&self.wake).write(&[0]);
    }

    fn run(&self, mut wakes: &UnixStream) {
        let _ = wakes.set_nonblocking(true);
        loop {
            let mut told = Vec::new();
            while let Ok(Some(event)) = self.connection.poll_for_event() {
                self.read(&event, &mut told);
            }
            let now = Instant::now();
            let mut inside = self.inside();
            told.append(&mut inside.posted);
            for timer in inside.timers.iter_mut().filter(|timer| timer.due <= now) {
                told.push((timer.window, Message::Timer(timer.timer)));
                timer.due = now + timer.every;
            }
            let told: Vec<_> = told
                .into_iter()
                .filter_map(|(window, message)| {
                    Some((inside.windows.get(&window)?.tell.clone(), message))
                })
                .collect();
            let next = inside.timers.iter().map(|timer| timer.due).min();
            drop(inside);
            let quiet = told.is_empty();
            for (tell, message) in told {
                tell(message);
            }
            let _ = self.connection.flush();
            if !quiet {
                continue;
            }
            let wait = next.map(|next| next.saturating_duration_since(Instant::now()));
            let wait = wait.map(|wait| Timespec {
                tv_sec: wait.as_secs() as _,
                tv_nsec: wait.subsec_nanos() as _,
            });
            let stream = self.connection.stream();
            let mut files = [
                PollFd::new(stream, PollFlags::IN),
                PollFd::new(wakes, PollFlags::IN),
            ];
            let _ = poll(&mut files, wait.as_ref());
            if files[0]
                .revents()
                .intersects(PollFlags::HUP | PollFlags::ERR)
            {
                // The display is gone, and the app ends with it.
                return;
            }
            while wakes.read(&mut [0; 64]).is_ok_and(|read| read > 0) {}
        }
    }

    fn read(&self, event: &Event, told: &mut Vec<(Window, Message)>) {
        let everyone = |message: Message, told: &mut Vec<_>| {
            let windows = self.inside().windows.keys().copied().collect::<Vec<_>>();
            told.extend(windows.into_iter().map(|window| (window, message)));
        };
        match event {
            Event::MotionNotify(event) => {
                let held = event.state.contains(KeyButMask::BUTTON1);
                told.push((event.event, Message::Moved { held }));
            }
            Event::EnterNotify(event) if event.mode == NotifyMode::NORMAL => {
                let held = event.state.contains(KeyButMask::BUTTON1);
                told.push((event.event, Message::Moved { held }));
            }
            Event::LeaveNotify(event)
                if event.mode == NotifyMode::NORMAL && event.detail != NotifyDetail::INFERIOR =>
            {
                told.push((event.event, Message::Left));
            }
            Event::ButtonPress(event) => match event.detail {
                1 => told.push((event.event, Message::Pressed)),
                WHEEL_UP => told.push((event.event, Message::Wheel(120))),
                WHEEL_DOWN => told.push((event.event, Message::Wheel(-120))),
                _ => (),
            },
            Event::ButtonRelease(event) if event.detail == 1 => {
                told.push((event.event, Message::Released));
            }
            Event::PropertyNotify(event) if event.window == self.root => {
                let atoms = &self.atoms;
                if event.atom == atoms._NET_ACTIVE_WINDOW {
                    self.follow_active();
                    everyone(Message::VisibilityChanged, told);
                } else if event.atom == atoms._NET_WORKAREA
                    || event.atom == u32::from(AtomEnum::RESOURCE_MANAGER)
                {
                    everyone(Message::LayoutChanged, told);
                }
            }
            Event::PropertyNotify(event) if event.atom == self.atoms._NET_WM_STATE => {
                if event.window == self.inside().active {
                    // The window takes its new size a moment later.
                    thread::sleep(PAUSE_CHECK);
                    everyone(Message::VisibilityChanged, told);
                }
            }
            Event::RandrScreenChangeNotify(_) => everyone(Message::LayoutChanged, told),
            _ => (),
        }
    }

    /// Hears about changes to the window in front, which can fill the display.
    fn follow_active(&self) {
        let active = self.window_property(self.root, self.atoms._NET_ACTIVE_WINDOW);
        let active = active.unwrap_or_default();
        let mut inside = self.inside();
        if inside.active != active && !inside.windows.contains_key(&active) {
            inside.active = active;
            if active != 0 {
                let follow =
                    ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
                let _ = self.connection.change_window_attributes(active, &follow);
            }
        }
    }

    fn numbers(&self, window: Window, property: Atom) -> Option<Vec<u32>> {
        let asked = self
            .connection
            .get_property(false, window, property, AtomEnum::ANY, 0, 1024);
        Some(asked.ok()?.reply().ok()?.value32()?.collect())
    }

    fn window_property(&self, window: Window, property: Atom) -> Option<Window> {
        let found = self.numbers(window, property)?.first().copied();
        found.filter(|found| *found != 0)
    }

    /// Whether the desktop mixes windows with transparency.
    fn mixes(&self) -> bool {
        let owner = self
            .connection
            .get_selection_owner(self.atoms._NET_WM_CM_S0);
        let owner = owner.ok().and_then(|asked| asked.reply().ok());
        owner.is_some_and(|reply| reply.owner != 0)
    }

    fn create(&self, title: &str) -> Result<Window, ReplyOrIdError> {
        let connection = &self.connection;
        let window = connection.generate_id()?;
        let events = EventMask::BUTTON_PRESS
            | EventMask::BUTTON_RELEASE
            | EventMask::ENTER_WINDOW
            | EventMask::LEAVE_WINDOW
            | EventMask::POINTER_MOTION;
        let look = CreateWindowAux::new()
            .background_pixel(0)
            .border_pixel(0)
            .colormap(self.colors)
            .event_mask(events);
        connection.create_window(
            32,
            window,
            self.root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            self.visual,
            &look,
        )?;
        let atoms = &self.atoms;
        let set = |property, kind: AtomEnum, values: &[u32]| {
            connection.change_property32(PropMode::REPLACE, window, property, kind, values)
        };
        let kind = [atoms._NET_WM_WINDOW_TYPE_DOCK];
        set(atoms._NET_WM_WINDOW_TYPE, AtomEnum::ATOM, &kind)?;
        let state = [
            atoms._NET_WM_STATE_ABOVE,
            atoms._NET_WM_STATE_STICKY,
            atoms._NET_WM_STATE_SKIP_TASKBAR,
            atoms._NET_WM_STATE_SKIP_PAGER,
        ];
        set(atoms._NET_WM_STATE, AtomEnum::ATOM, &state)?;
        set(atoms._NET_WM_DESKTOP, AtomEnum::CARDINAL, &[u32::MAX])?;
        // The first bit says that the second number counts, and that is whether it takes keys.
        let hints = [1, 0, 0, 0, 0, 0, 0, 0, 0];
        set(atoms.WM_HINTS, AtomEnum::WM_HINTS, &hints)?;
        let class = format!("{APP_ID}\0{APP_ID}\0");
        connection.change_property8(
            PropMode::REPLACE,
            window,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            class.as_bytes(),
        )?;
        self.name(window, title)?;
        connection.flush()?;
        Ok(window)
    }

    fn name(&self, window: Window, title: &str) -> Result<(), ReplyOrIdError> {
        self.connection.change_property8(
            PropMode::REPLACE,
            window,
            self.atoms._NET_WM_NAME,
            self.atoms.UTF8_STRING,
            title.as_bytes(),
        )?;
        Ok(())
    }

    /// Moves the window. The first four numbers of its size hints say that this place is wanted.
    fn put(&self, window: Window, at: Rect) -> Result<(), ReplyOrIdError> {
        let [x, y, width, height] = at.values();
        let mut hints = [0_u32; 18];
        hints[..5].copy_from_slice(&[0b1111, x as u32, y as u32, width as u32, height as u32]);
        self.connection.change_property32(
            PropMode::REPLACE,
            window,
            AtomEnum::WM_NORMAL_HINTS,
            AtomEnum::WM_SIZE_HINTS,
            &hints,
        )?;
        let place = ConfigureWindowAux::new()
            .x(x)
            .y(y)
            .width(width.max(1) as u32)
            .height(height.max(1) as u32)
            .stack_mode(StackMode::ABOVE);
        self.connection.configure_window(window, &place)?;
        Ok(())
    }

    /// Shows the picture as the whole window. The server keeps it, and draws it again whenever
    /// something else covered it.
    fn picture(
        &self,
        window: Window,
        [width, height]: [i32; 2],
        pixels: &[[u8; 4]],
    ) -> Result<(), ReplyOrIdError> {
        let connection = &self.connection;
        let (wide, high) = (width as u16, height as u16);
        let kept = connection.generate_id()?;
        connection.create_pixmap(32, kept, window, wide, high)?;
        let brush: Gcontext = connection.generate_id()?;
        connection.create_gc(brush, kept, &CreateGCAux::new())?;
        // One request can't be larger than this.
        let row = width as usize * 4;
        let most = connection.maximum_request_bytes().saturating_sub(64);
        let rows = (most / row).max(1);
        for (index, part) in pixels.chunks(rows * width as usize).enumerate() {
            connection.put_image(
                ImageFormat::Z_PIXMAP,
                kept,
                brush,
                wide,
                (part.len() / width as usize) as u16,
                0,
                (index * rows) as i16,
                0,
                32,
                part.as_flattened(),
            )?;
        }
        // What can't be seen takes no clicks, and without a compositor it would be black.
        let seen = outline(pixels, width);
        for kind in [Some(SK::INPUT), (!self.mixes()).then_some(SK::BOUNDING)] {
            if let Some(kind) = kind {
                let order = ClipOrdering::YX_BANDED;
                connection.shape_rectangles(SO::SET, kind, order, window, 0, 0, &seen)?;
            }
        }
        let look = ChangeWindowAttributesAux::new().background_pixmap(kept);
        connection.change_window_attributes(window, &look)?;
        connection.clear_area(false, window, 0, 0, 0, 0)?;
        connection.free_gc(brush)?;
        connection.free_pixmap(kept)?;
        connection.flush()?;
        Ok(())
    }
}

/// The parts of a picture that aren't fully transparent, row by row. Rows with the same parts
/// become one.
fn outline(pixels: &[[u8; 4]], width: i32) -> Vec<Rectangle> {
    let mut found: Vec<Rectangle> = Vec::new();
    let mut last: Vec<(i16, u16)> = Vec::new();
    let mut open = 0;
    for (y, row) in pixels.chunks_exact(width as usize).enumerate() {
        let mut runs = Vec::new();
        let mut start = None;
        for x in 0..=row.len() {
            let seen = row.get(x).is_some_and(|pixel| pixel[3] > 0);
            match (seen, start) {
                (true, None) => start = Some(x),
                (false, Some(from)) => {
                    runs.push((from as i16, (x - from) as u16));
                    start = None;
                }
                _ => (),
            }
        }
        if runs == last && y > 0 {
            for rectangle in &mut found[open..] {
                rectangle.height += 1;
            }
            continue;
        }
        open = found.len();
        found.extend(runs.iter().map(|&(x, width)| Rectangle {
            x,
            y: y as i16,
            width,
            height: 1,
        }));
        last = runs;
    }
    found
}

fn id(window: HWND) -> Window {
    window as Window
}

impl<S: Handler> Popup<S> {
    /// Every window here has transparency and can be found by its title.
    pub fn surface(
        _class: &'static str,
        title: &str,
        _layered: bool,
        _capture: bool,
        state: S,
    ) -> Option<Self> {
        let host = host()?;
        let window = host.create(title).ok()?;
        let state = Arc::new(Mutex::new(state));
        let (weak, number) = (Arc::downgrade(&state), window as HWND);
        let tell = move |message| {
            if let Some(state) = weak.upgrade() {
                lock(&state).handle(number, message);
            }
        };
        let shown = Shown {
            tell: Arc::new(tell),
            at: Rect::default(),
            visible: false,
            round: 0,
        };
        host.inside().windows.insert(window, shown);
        host.follow_active();
        Some(Self {
            window: number,
            state: Shared(state),
        })
    }
}

impl<S> Drop for Popup<S> {
    fn drop(&mut self) {
        let Some(host) = host() else { return };
        let window = id(self.window);
        let mut inside = host.inside();
        inside.windows.remove(&window);
        inside.timers.retain(|timer| timer.window != window);
        drop(inside);
        let _ = host.connection.destroy_window(window);
        let _ = host.connection.flush();
    }
}

impl Canvas {
    /// Shows the picture as the whole window. Its colours are already multiplied by the alpha in
    /// the fourth byte.
    pub fn show(mut self, window: HWND, at: Rect) -> bool {
        let Some(host) = host() else { return false };
        let size = [self.width, self.height];
        let moved = {
            let mut inside = host.inside();
            let Some(shown) = inside.windows.get_mut(&id(window)) else {
                return false;
            };
            std::mem::replace(&mut shown.at, at) != at
        };
        let placed = !moved || host.put(id(window), at).is_ok();
        placed && host.picture(id(window), size, self.pixels_mut()).is_ok()
    }
}

pub(in crate::windows) fn paint(window: HWND, draw: impl FnOnce(HDC)) {
    let shown = host().and_then(|host| {
        let inside = host.inside();
        let shown = inside.windows.get(&id(window))?;
        Some((shown.at, shown.round))
    });
    let Some((at, round)) = shown else { return };
    let Some(mut canvas) = Canvas::new(at.width, at.height) else {
        return;
    };
    draw(canvas.dc());
    let (width, height) = (at.width, at.height);
    for (index, pixel) in canvas.pixels_mut().iter_mut().enumerate() {
        let (x, y) = (index as i32 % width, index as i32 / width);
        let cover = corner(x, y, width, height, round);
        let part = |part: u8| (f32::from(part) * cover).round() as u8;
        *pixel = [part(pixel[0]), part(pixel[1]), part(pixel[2]), part(255)];
    }
    canvas.show(window, at);
}

/// How much of a pixel is inside a rectangle with round corners.
fn corner(x: i32, y: i32, width: i32, height: i32, diameter: i32) -> f32 {
    if diameter <= 0 {
        return 1.0;
    }
    let radius = diameter as f32 / 2.0;
    let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
    let (width, height) = (width as f32, height as f32);
    let beyond = |at: f32, length: f32| (radius - at).max(at - (length - radius)).max(0.0);
    let (across, down) = (beyond(x, width), beyond(y, height));
    (radius - across.hypot(down) + 0.5).clamp(0.0, 1.0)
}

fn post(window: HWND, message: Message) {
    if let Some(host) = host() {
        host.inside().posted.push((id(window), message));
        host.wake();
    }
}

pub(in crate::windows) fn invalidate(window: HWND) {
    post(window, Message::Paint);
}

/// Updates the name of this window.
pub(in crate::windows) fn label_window(window: HWND, title: &str, scope: Option<&str>) {
    let title = scope.map_or_else(|| title.to_owned(), |scope| format!("{title} · {scope}"));
    if let Some(host) = host() {
        let _ = host.name(id(window), &title);
        let _ = host.connection.flush();
    }
}

pub(in crate::windows) fn set_timer(window: HWND, timer: usize, milliseconds: u32) {
    let Some(host) = host() else { return };
    let every = Duration::from_millis(milliseconds.max(1).into());
    let next = Timer {
        window: id(window),
        timer,
        every,
        due: Instant::now() + every,
    };
    let mut inside = host.inside();
    let known = |known: &&mut Timer| known.window == next.window && known.timer == timer;
    match inside.timers.iter_mut().find(known) {
        Some(known) => *known = next,
        None => inside.timers.push(next),
    }
    drop(inside);
    host.wake();
}

pub(in crate::windows) fn kill_timer(window: HWND, timer: usize) {
    if let Some(host) = host() {
        let mut inside = host.inside();
        inside
            .timers
            .retain(|known| known.window != id(window) || known.timer != timer);
    }
}

/// Has a window look for the pointer again and again, `every` so many milliseconds, with this
/// `timer`. `None` ends it.
pub(in crate::windows) fn check_pointer(window: HWND, timer: usize, every: Option<u32>) {
    let Some(host) = host() else { return };
    let same = every.is_some_and(|every| {
        let every = Duration::from_millis(every.into());
        let inside = host.inside();
        let mut timers = inside.timers.iter();
        timers.any(|known| (known.window, known.timer, known.every) == (id(window), timer, every))
    });
    match every {
        Some(_) if same => (),
        Some(every) => set_timer(window, timer, every),
        None => kill_timer(window, timer),
    }
}

/// The window that has the focus, to see that showing another one doesn't take it.
pub(in crate::windows) fn focus() -> HWND {
    let active = host().and_then(|host| {
        let active = host.atoms._NET_ACTIVE_WINDOW;
        host.window_property(host.root, active)
    });
    active.map_or(NO_WINDOW, |active| active as HWND)
}

/// Puts the window above the others without the focus.
pub(in crate::windows) fn raise(window: HWND) -> bool {
    let Some(host) = host() else { return false };
    let above = ConfigureWindowAux::new().stack_mode(StackMode::ABOVE);
    let raised = host.connection.configure_window(id(window), &above).is_ok();
    raised && host.connection.flush().is_ok()
}

/// Moves and sizes the window above the others without the focus.
pub(in crate::windows) fn place(window: HWND, at: Rect) -> bool {
    let Some(host) = host() else { return false };
    if let Some(shown) = host.inside().windows.get_mut(&id(window)) {
        shown.at = at;
    }
    host.put(id(window), at).is_ok() && host.connection.flush().is_ok()
}

/// Has [`paint`] round the corners off.
pub(in crate::windows) fn round(window: HWND, _width: i32, _height: i32, diameter: i32) {
    if let Some(host) = host()
        && let Some(shown) = host.inside().windows.get_mut(&id(window))
    {
        shown.round = diameter;
    }
}

pub(in crate::windows) fn hide(window: HWND) {
    fullscreen::show(window, false);
}

pub(in crate::windows) fn is_shown(window: HWND) -> bool {
    let shown = |host: &Host| host.inside().windows.get(&id(window)).map(|it| it.visible);
    host().and_then(shown) == Some(true)
}

/// X11 keeps the pointer for a window by itself while a button is held.
pub(in crate::windows) fn capture_pointer(_window: HWND) {}

pub(in crate::windows) fn release_pointer(_window: HWND) {}

/// X11 always tells when the pointer leaves.
pub(in crate::windows) fn follow_pointer(_window: HWND) -> bool {
    true
}

fn asked_pointer() -> Option<(POINT, KeyButMask)> {
    let host = host()?;
    let reply = host
        .connection
        .query_pointer(host.root)
        .ok()?
        .reply()
        .ok()?;
    let at = POINT {
        x: reply.root_x.into(),
        y: reply.root_y.into(),
    };
    Some((at, reply.mask))
}

pub(in crate::windows) fn pointer() -> Option<POINT> {
    Some(asked_pointer()?.0)
}

/// Whether the main button of the mouse is down, also over other windows.
pub(in crate::windows) fn button_held() -> bool {
    asked_pointer().is_some_and(|(_, mask)| mask.contains(KeyButMask::BUTTON1))
}

/// How far the pointer moves before a press becomes a drag.
pub(in crate::windows) fn drag_distance(dpi: u32) -> (i32, i32) {
    let distance = super::shared::px(4, dpi).max(3);
    (distance, distance)
}

pub(in crate::windows) fn is_none(window: HWND) -> bool {
    window == NO_WINDOW
}

/// The displays with the room that the bars of the desktop leave.
pub(in crate::windows) fn displays() -> Vec<Display> {
    let Some(host) = host() else {
        return Vec::new();
    };
    let connection = &host.connection;
    let monitors = connection.randr_get_monitors(host.root, true).ok();
    let monitors = monitors.and_then(|asked| asked.reply().ok());
    let desktop = host.numbers(host.root, host.atoms._NET_CURRENT_DESKTOP);
    let desktop = desktop.and_then(|numbers| numbers.first().copied());
    let desktop = desktop.unwrap_or_default();
    let areas = |numbers: Vec<u32>| {
        let (areas, _) = numbers.as_chunks::<4>();
        let area = |&[x, y, width, height]: &[u32; 4]| Rect {
            x: x as i32,
            y: y as i32,
            width: width as i32,
            height: height as i32,
        };
        areas.iter().map(area).collect::<Vec<_>>()
    };
    // Mutter has the room of each display, and the others one for all of them.
    let each = format!("_GTK_WORKAREAS_D{desktop}");
    let each = connection.intern_atom(true, each.as_bytes()).ok();
    let each = each.and_then(|asked| asked.reply().ok());
    let each = each.and_then(|reply| host.numbers(host.root, reply.atom));
    let each = each.map(areas).unwrap_or_default();
    let whole = host.numbers(host.root, host.atoms._NET_WORKAREA);
    let whole = whole.map(areas).unwrap_or_default();
    let whole = whole.get(desktop as usize).copied();
    let dpi = host.dpi();
    let monitors = monitors.into_iter().flat_map(|reply| reply.monitors);
    let mut list: Vec<_> = monitors
        .filter(|monitor| monitor.width > 0 && monitor.height > 0)
        .map(|monitor| {
            let bounds = Rect {
                x: monitor.x.into(),
                y: monitor.y.into(),
                width: monitor.width.into(),
                height: monitor.height.into(),
            };
            let name = connection.get_atom_name(monitor.name).ok();
            let name = name.and_then(|asked| asked.reply().ok());
            let name = name.map(|reply| String::from_utf8_lossy(&reply.name).into_owned());
            let own = each.iter().find(|area| overlap(**area, bounds).is_some());
            let work = own.copied().or(whole);
            let work = work.and_then(|area| overlap(area, bounds));
            Display {
                ids: BTreeSet::new(),
                name: name.unwrap_or_default(),
                primary: monitor.primary,
                work: work.unwrap_or(bounds),
                bounds,
                dpi,
            }
        })
        .collect();
    list.sort_unstable_by_key(|display| (!display.primary, display.work.x, display.work.y));
    list
}

fn overlap(a: Rect, b: Rect) -> Option<Rect> {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let width = (a.x + a.width).min(b.x + b.width) - x;
    let height = (a.y + a.height).min(b.y + b.height) - y;
    (width > 0 && height > 0).then_some(Rect {
        x,
        y,
        width,
        height,
    })
}

impl Host {
    /// The scale of the desktop, which X11 has once for all displays.
    fn dpi(&self) -> u32 {
        let (from, kind) = (AtomEnum::RESOURCE_MANAGER, AtomEnum::STRING);
        let asked = self
            .connection
            .get_property(false, self.root, from, kind, 0, 65_536);
        let text = asked.ok().and_then(|asked| asked.reply().ok());
        let text = text.map(|reply| String::from_utf8_lossy(&reply.value).into_owned());
        scale_of(&text.unwrap_or_default())
    }
}

fn scale_of(resources: &str) -> u32 {
    let mut lines = resources.lines();
    let found = lines.find_map(|line| line.strip_prefix("Xft.dpi:")?.trim().parse::<f32>().ok());
    found
        .filter(|dpi| (48.0..=768.0).contains(dpi))
        .unwrap_or(96.0) as u32
}

/// Every Wayland desktop mixes windows with transparency, and X11 with a compositor.
pub(in crate::windows) fn mixes_windows() -> bool {
    cfg!(test) || !crate::windows::system::uses_x11() || host().is_some_and(Host::mixes)
}

/// Windows of other apps that fill a display.
pub(in crate::windows) mod fullscreen {
    use super::*;

    /// The host follows the window in front for every window of the app.
    pub(in crate::windows) struct Watch;

    impl Watch {
        pub fn new(_window: HWND) -> Self {
            Self
        }
    }

    pub(in crate::windows) fn tracked_window(
        _window: HWND,
        display: Option<&Display>,
        _previous: HWND,
        _new_display: bool,
    ) -> HWND {
        let found = host().zip(display).and_then(|(host, display)| {
            let active = host.window_property(host.root, host.atoms._NET_ACTIVE_WINDOW)?;
            let state = host.numbers(active, host.atoms._NET_WM_STATE)?;
            let full = state.contains(&host.atoms._NET_WM_STATE_FULLSCREEN);
            let own = host.inside().windows.contains_key(&active);
            if !full || own {
                return None;
            }
            let connection = &host.connection;
            let corner = connection.translate_coordinates(active, host.root, 0, 0);
            let corner = corner.ok()?.reply().ok()?;
            let bounds = display.bounds;
            let here = bounds.contains(corner.dst_x.into(), corner.dst_y.into());
            here.then_some(active as HWND)
        });
        found.unwrap_or(NO_WINDOW)
    }

    /// Returns whether the focus stayed where it was, or nothing if there was no change.
    pub(in crate::windows) fn show(window: HWND, visible: bool) -> Option<bool> {
        let host = host()?;
        let at = {
            let mut inside = host.inside();
            let shown = inside.windows.get_mut(&id(window))?;
            if std::mem::replace(&mut shown.visible, visible) == visible {
                return None;
            }
            shown.at
        };
        let before = focus();
        if visible {
            let _ = host.connection.map_window(id(window));
            // Some window managers choose a place of their own at first.
            let _ = host.put(id(window), at);
        } else {
            let _ = host.connection.unmap_window(id(window));
        }
        let _ = host.connection.flush();
        Some(before == focus())
    }
}

/// Nothing tells these windows yet that the computer is locked, so they always count as seen.
pub(in crate::windows) mod seen {
    use super::HWND;

    pub(in crate::windows) struct Watch;

    impl Watch {
        pub fn new(_window: HWND) -> Self {
            Self
        }
    }
}

/// The windows here are above the bars of the desktop by themselves.
pub(in crate::windows) mod taskbar {
    use super::HWND;

    pub(in crate::windows) const TIMER: usize = 21;

    pub(in crate::windows) fn nudge(_window: HWND) {}

    pub(in crate::windows) fn settled(_window: HWND) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_can_be_seen_takes_clicks() {
        let row = |text: &str| {
            text.bytes()
                .map(|letter| [0, 0, 0, u8::from(letter == b'x')])
                .collect::<Vec<_>>()
        };
        let pixels = [row("xx.x"), row("xx.x"), row("...."), row("xxxx")].concat();
        let found = outline(&pixels, 4);
        let found: Vec<_> = found
            .iter()
            .map(|part| (part.x, part.y, part.width, part.height))
            .collect();
        assert_eq!(found, [(0, 0, 2, 2), (3, 0, 1, 2), (0, 3, 4, 1)]);
        assert!(outline(&row("...."), 4).is_empty());
    }

    #[test]
    fn corners_are_cut_and_the_middle_is_whole() {
        assert_eq!(corner(0, 0, 40, 20, 12), 0.0);
        assert_eq!(corner(20, 10, 40, 20, 12), 1.0);
        assert_eq!(corner(39, 19, 40, 20, 12), 0.0);
        assert_eq!(corner(0, 0, 40, 20, 0), 1.0);
    }

    #[test]
    fn the_scale_comes_from_the_resources_of_the_desktop() {
        assert_eq!(scale_of("Xft.antialias:\t1\nXft.dpi:\t144\n"), 144);
        assert_eq!(scale_of("Xft.dpi: nonsense"), 96);
        assert_eq!(scale_of(""), 96);
    }

    #[test]
    fn a_display_keeps_only_its_own_part_of_the_room() {
        let at = |[x, y, width, height]: [i32; 4]| Rect {
            x,
            y,
            width,
            height,
        };
        let part = overlap(at([0, 30, 3000, 1050]), at([1920, 0, 1080, 900]));
        assert_eq!(part, Some(at([1920, 30, 1080, 870])));
        assert_eq!(overlap(at([0, 0, 10, 10]), at([10, 0, 10, 10])), None);
    }
}
