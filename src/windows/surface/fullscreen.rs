use super::{Display, Rect};
use std::cell::RefCell;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromWindow};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::BOOL;

pub(in crate::windows) const VISIBILITY_CHANGED: u32 = WM_APP + 2;
pub(in crate::windows) const PAUSE_CHECK_TIMER: usize = 9;

thread_local! {
    static EVENTS: RefCell<Events> = const { RefCell::new(Events {
        windows: Vec::new(),
        foreground: null_mut(),
        threads: Vec::new(),
    }) };
}

struct Events {
    windows: Vec<(HWND, HWND)>,
    foreground: HWINEVENTHOOK,
    /// Threads that own the foreground window or a tracked window, or 0 for every thread.
    threads: Vec<(u32, [HWINEVENTHOOK; 2])>,
}

impl Events {
    /// Windows reports a move or hide for the thread that owns the window, whoever caused it.
    /// Following only those threads leaves out the pointer and every other app.
    fn follow(&mut self) {
        let mut wanted: Vec<_> = [unsafe { GetForegroundWindow() }]
            .into_iter()
            .chain(self.windows.iter().map(|&(_, tracked)| tracked))
            .filter_map(foreign_thread)
            .collect();
        if wanted.contains(&0) {
            wanted = vec![0];
        }
        self.threads.retain(|(thread, hooks)| {
            let keep = wanted.contains(thread);
            if !keep {
                hooks.iter().for_each(|&hook| remove(hook));
            }
            keep
        });
        for thread in wanted {
            if !self.threads.iter().any(|(known, _)| *known == thread) {
                let hooks = [EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_HIDE]
                    .map(|event| watch(event, thread));
                self.threads.push((thread, hooks));
            }
        }
        // Only poll if Windows could not supply the notifications.
        let polls = self.foreground.is_null()
            || (self.threads.iter().flat_map(|(_, hooks)| hooks)).any(|hook| hook.is_null());
        for &(window, _) in &self.windows {
            unsafe {
                if polls {
                    SetTimer(window, PAUSE_CHECK_TIMER, 250, None);
                } else {
                    KillTimer(window, PAUSE_CHECK_TIMER);
                }
            }
        }
    }
}

/// Watches one thread, or every thread for 0.
fn watch(event: u32, thread: u32) -> HWINEVENTHOOK {
    unsafe {
        SetWinEventHook(
            event,
            event,
            null_mut(),
            Some(window_event),
            0,
            thread,
            WINEVENT_OUTOFCONTEXT,
        )
    }
}

fn remove(hook: HWINEVENTHOOK) {
    if !hook.is_null() {
        unsafe { UnhookWinEvent(hook) };
    }
}

fn foreign_thread(window: HWND) -> Option<u32> {
    let mut process = 0;
    let thread = unsafe { GetWindowThreadProcessId(window, &mut process) };
    if thread == 0 || process == std::process::id() {
        return None;
    }
    // Windows names the console program here, but the events come from the console host.
    Some(if class_name(window) == "ConsoleWindowClass" {
        0
    } else {
        thread
    })
}

fn class_name(window: HWND) -> String {
    let mut class = [0u16; 32];
    let len = unsafe { GetClassNameW(window, class.as_mut_ptr(), class.len() as i32) };
    String::from_utf16_lossy(&class[..len.max(0) as usize])
}

pub(in crate::windows) struct Watch(HWND);

impl Watch {
    pub fn new(window: HWND) -> Self {
        EVENTS.with_borrow_mut(|events| {
            if events.windows.is_empty() {
                events.foreground = watch(EVENT_SYSTEM_FOREGROUND, 0);
            }
            events.windows.push((window, null_mut()));
            events.follow();
        });
        Self(window)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        unsafe { KillTimer(self.0, PAUSE_CHECK_TIMER) };
        EVENTS.with_borrow_mut(|events| {
            events.windows.retain(|&(window, _)| window != self.0);
            if events.windows.is_empty() {
                remove(std::mem::replace(&mut events.foreground, null_mut()));
                for (_, hooks) in events.threads.drain(..) {
                    hooks.into_iter().for_each(remove);
                }
            }
        });
    }
}

unsafe extern "system" fn window_event(
    _: HWINEVENTHOOK,
    event: u32,
    window: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    let foreground_event = event == EVENT_SYSTEM_FOREGROUND;
    if !foreground_event && (object != OBJID_WINDOW || child != 0 || window.is_null()) {
        return;
    }
    let foreground = foreground_event || window == unsafe { GetForegroundWindow() };
    let _ = EVENTS.try_with(|events| {
        let Ok(mut events) = events.try_borrow_mut() else {
            return;
        };
        // The windows check again after this, so nothing that happened before it is missed.
        if foreground_event {
            events.follow();
        }
        for &(target, tracked) in &events.windows {
            if foreground || window == tracked {
                unsafe { PostMessageW(target, VISIBILITY_CHANGED, 0, 0) };
            }
        }
    });
}

pub(in crate::windows) fn tracked_window(
    window: HWND,
    display: Option<&Display>,
    previous: HWND,
    new_display: bool,
) -> HWND {
    let foreground = unsafe { GetForegroundWindow() };
    let fullscreen = display.map_or(null_mut(), |display| {
        if fullscreen_window(foreground, display.bounds) {
            foreground
        } else if unsafe { MonitorFromWindow(foreground, MONITOR_DEFAULTTONULL) } == display.monitor
        {
            null_mut()
        } else if fullscreen_window(previous, display.bounds) {
            previous
        } else if new_display || !previous.is_null() {
            fullscreen_on_display(display.bounds)
        } else {
            null_mut()
        }
    });
    track(window, fullscreen);
    fullscreen
}

fn track(window: HWND, fullscreen: HWND) {
    EVENTS.with_borrow_mut(|events| {
        if let Some((_, tracked)) = events.windows.iter_mut().find(|item| item.0 == window)
            && *tracked != fullscreen
        {
            *tracked = fullscreen;
            events.follow();
        }
    });
}

pub(in crate::windows) fn show(window: HWND, visible: bool) -> Option<bool> {
    if visible == (unsafe { IsWindowVisible(window) } != 0) {
        return None;
    }
    let focus = unsafe { GetForegroundWindow() };
    unsafe { ShowWindow(window, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE }) };
    Some(focus == unsafe { GetForegroundWindow() })
}

fn covers_display(frame: RECT, display: Rect) -> bool {
    const TOLERANCE: i32 = 1;
    frame.left <= display.x + TOLERANCE
        && frame.top <= display.y + TOLERANCE
        && frame.right >= display.x + display.width - TOLERANCE
        && frame.bottom >= display.y + display.height - TOLERANCE
}

fn fullscreen_window(window: HWND, display: Rect) -> bool {
    visible_frame(window).is_some_and(|frame| fullscreen_frame(window, frame, display))
}

fn fullscreen_frame(window: HWND, frame: RECT, display: Rect) -> bool {
    covers_display(frame, display)
        && unsafe {
            IsZoomed(window) == 0
                || GetWindowLongW(window, GWL_STYLE) as u32 & WS_CAPTION != WS_CAPTION
        }
}

fn fullscreen_on_display(display: Rect) -> HWND {
    struct Search {
        display: Rect,
        found: HWND,
    }
    unsafe extern "system" fn top_at_center(window: HWND, search: LPARAM) -> BOOL {
        let search = unsafe { &mut *(search as *mut Search) };
        let area = search.display;
        let (x, y) = (area.x + area.width / 2, area.y + area.height / 2);
        if let Some(frame) = visible_frame(window)
            && frame.left <= x
            && x < frame.right
            && frame.top <= y
            && y < frame.bottom
        {
            if fullscreen_frame(window, frame, area) {
                search.found = window;
            }
            return 0;
        }
        1
    }
    // The first visible foreign window at the center wins. Ignore fullscreen
    // windows already behind a normal app on that display.
    let mut search = Search {
        display,
        found: null_mut(),
    };
    unsafe {
        EnumWindows(
            Some(top_at_center),
            std::ptr::from_mut(&mut search) as LPARAM,
        )
    };
    search.found
}

fn visible_frame(window: HWND) -> Option<RECT> {
    unsafe {
        if window.is_null()
            || window == GetShellWindow()
            || window == GetDesktopWindow()
            || IsWindowVisible(window) == 0
            || IsIconic(window) != 0
        {
            return None;
        }
        let mut process = 0;
        GetWindowThreadProcessId(window, &mut process);
        if process == std::process::id() {
            return None;
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED as u32,
            std::ptr::from_mut(&mut cloaked).cast(),
            size_of::<u32>() as u32,
        ) >= 0
            && cloaked != 0
        {
            return None;
        }
        if matches!(
            class_name(window).as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
        ) {
            return None;
        }
        let mut frame = RECT::default();
        if DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            std::ptr::from_mut(&mut frame).cast(),
            size_of::<RECT>() as u32,
        ) < 0
            && GetWindowRect(window, &mut frame) == 0
        {
            return None;
        }
        Some(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    use windows_sys::w;

    const CHILD: &str = "TOKEN_MONITOR_TEST_WINDOW";

    fn hidden_window(parent: HWND) -> HWND {
        let (style, none) = (WS_POPUP, null_mut());
        let title = w!("Generated window");
        unsafe {
            CreateWindowExW(
                0,
                w!("Static"),
                title,
                style,
                0,
                0,
                9,
                9,
                parent,
                none,
                none,
                null_mut(),
            )
        }
    }

    fn next_message(window: HWND, message: u32, wait: Duration) -> bool {
        let end = Instant::now() + wait;
        let mut found = unsafe { std::mem::zeroed() };
        while Instant::now() < end {
            // Looking for one message also delivers the waiting window events.
            if unsafe { PeekMessageW(&mut found, window, message, message, PM_REMOVE) } != 0 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    /// Runs again in another process, which only owns the hidden window that is moved.
    #[test]
    fn a_tracked_window_is_followed_through_its_own_thread() {
        if std::env::var_os(CHILD).is_some() {
            let window = hidden_window(null_mut());
            println!("\nwindow {}", window as usize);
            next_message(window, WM_APP, Duration::from_secs(60));
            return;
        }
        let name = "windows::surface::fullscreen::tests::a_tracked_window_is_followed_through_its_own_thread";
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env(CHILD, "1")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
        let tracked = output
            .find_map(|line| line.unwrap().strip_prefix("window ")?.parse::<usize>().ok())
            .unwrap() as HWND;

        let window = hidden_window(HWND_MESSAGE);
        let watch = Watch::new(window);
        track(window, tracked);
        let thread = foreign_thread(tracked).unwrap();
        let followed =
            || EVENTS.with_borrow(|events| events.threads.iter().any(|item| item.0 == thread));
        assert!(followed());
        while next_message(window, VISIBILITY_CHANGED, Duration::from_millis(50)) {}
        let flags = SWP_NOACTIVATE | SWP_NOZORDER;
        unsafe { SetWindowPos(tracked, null_mut(), 20, 20, 30, 30, flags) };
        assert!(next_message(
            window,
            VISIBILITY_CHANGED,
            Duration::from_secs(60)
        ));
        track(window, null_mut());
        assert!(!followed());
        drop(watch);
        EVENTS.with_borrow(|events| {
            assert!(events.threads.is_empty() && events.foreground.is_null())
        });
        unsafe {
            PostMessageW(tracked, WM_APP, 0, 0);
            DestroyWindow(window);
        }
        assert!(child.wait().unwrap().success());
    }

    #[test]
    fn fullscreen_matches_the_monitor_and_not_its_work_area() {
        let display = Rect {
            x: -1920,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let frame = super::super::rect(display);
        assert!(covers_display(frame, display));
        assert!(!covers_display(
            RECT {
                bottom: 1032,
                ..frame
            },
            display
        ));
        assert!(!covers_display(frame, Rect { x: 0, ..display }));
    }
}
