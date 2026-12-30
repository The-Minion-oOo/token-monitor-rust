mod display_id;
pub(super) mod fullscreen;
mod host;
pub(super) mod seen;
mod shared;
pub(super) mod taskbar;

pub(super) use host::*;
pub(super) use shared::{
    Display, Message, Rect, Unseen, WHEEL_STEP, in_front, place_cursor, px, select_display,
    set_animations, uncovered,
};
use shared::{chosen_animations, placed_cursor};

use eframe::egui::Color32;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, SIZE, WPARAM};
pub(super) use windows_sys::Win32::Foundation::{POINT, RECT};
pub(super) use windows_sys::Win32::Graphics::Gdi::HDC;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::{BOOL, PCWSTR};
use windows_sys::w;

pub(super) const LAYOUT_CHANGED: u32 = WM_APP + 1;

/// For an error before there is any window.
pub(super) fn show_error(message: &str) {
    let message: Vec<_> = message.encode_utf16().chain([0]).collect();
    let flags = MB_OK | MB_ICONERROR | MB_SETFOREGROUND;
    unsafe { MessageBoxW(null_mut(), message.as_ptr(), w!("Token Monitor"), flags) };
}

pub(super) fn client_animations_enabled() -> bool {
    if let Some(shown) = chosen_animations() {
        return shown;
    }
    let mut enabled = 1_i32;
    unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            std::ptr::from_mut(&mut enabled).cast(),
            0,
        );
    }
    enabled != 0
}

impl Rect {
    pub fn from_native(bounds: RECT) -> Self {
        Self {
            x: bounds.left,
            y: bounds.top,
            width: bounds.right - bounds.left,
            height: bounds.bottom - bounds.top,
        }
    }
}

pub(super) fn display_scale(display: &Display) -> Option<eframe::egui::Vec2> {
    let (mut x, mut y) = (0, 0);
    // The monitor handle remains valid during the synchronous DPI query.
    let result = unsafe { GetDpiForMonitor(display.monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) };
    (result >= 0 && x > 0 && y > 0).then(|| eframe::egui::vec2(x as f32, y as f32) / 96.0)
}

pub(super) fn displays() -> Vec<Display> {
    unsafe extern "system" fn append(
        monitor: HMONITOR,
        _: HDC,
        _: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let list = unsafe { &mut *(data as *mut Vec<Display>) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(monitor, &mut info.monitorInfo) } != 0 {
            let work = info.monitorInfo.rcWork;
            if work.right > work.left && work.bottom > work.top {
                let (mut dpi, mut same) = (0, 0);
                let read =
                    unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same) };
                let name = display_id::wide_name(&info.szDevice);
                list.push(Display {
                    ids: BTreeSet::new(),
                    name,
                    primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                    work: Rect::from_native(work),
                    bounds: Rect::from_native(info.monitorInfo.rcMonitor),
                    monitor,
                    dpi: if read >= 0 && dpi > 0 { dpi } else { 96 },
                });
            }
        }
        1
    }
    let mut list: Vec<Display> = Vec::new();
    // Enumeration is synchronous, and owns this mutable access until it returns.
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(append),
            std::ptr::from_mut(&mut list) as LPARAM,
        )
    };
    let mut targets = display_id::active_targets();
    for display in &mut list {
        if let Some(ids) = targets.remove(&display.name) {
            display.ids = ids;
        }
    }
    list.sort_unstable_by_key(|display| (!display.primary, display.work.x, display.work.y));
    list
}

pub(super) struct Popup<S> {
    // The state lives through the synchronous DestroyWindow on the UI thread.
    pub window: HWND,
    pub state: Box<RefCell<S>>,
}

impl<S> Popup<S> {
    pub fn open(
        registered: &OnceLock<bool>,
        class_name: PCWSTR,
        title: PCWSTR,
        procedure: WNDPROC,
        capture: bool,
        state: S,
    ) -> Option<Self> {
        let instance = unsafe { GetModuleHandleW(null()) };
        if !*registered.get_or_init(|| {
            let class = WNDCLASSW {
                lpfnWndProc: procedure,
                hInstance: instance,
                hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
                lpszClassName: class_name,
                ..Default::default()
            };
            unsafe { RegisterClassW(&class) != 0 }
        }) {
            return None;
        }
        let state = Box::new(RefCell::new(state));
        // The popup is unowned so hiding Home leaves the surface visible.
        let shell = if capture {
            WS_EX_APPWINDOW
        } else {
            WS_EX_TOOLWINDOW
        };
        let window = unsafe {
            CreateWindowExW(
                shell | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                class_name,
                title,
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                instance,
                std::ptr::from_ref(state.as_ref()).cast::<c_void>(),
            )
        };
        (!window.is_null()).then_some(Self { window, state })
    }
}

impl<S> Drop for Popup<S> {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.window) };
    }
}

/// The caller must supply the same state type used when creating this HWND.
pub(super) unsafe fn popup_message<S>(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    handle: impl FnOnce(&mut S) -> bool,
) -> LRESULT {
    match message {
        WM_NCCREATE => {
            let create = unsafe { &*(lparam as *const CREATESTRUCTW) };
            unsafe { SetWindowLongPtrW(window, GWLP_USERDATA, create.lpCreateParams as isize) };
            return 1;
        }
        WM_NCDESTROY => {
            unsafe { SetWindowLongPtrW(window, GWLP_USERDATA, 0) };
        }
        WM_CLOSE => return 0,
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SETTINGCHANGE => {
            // SetWindowPos can send WM_DPICHANGED synchronously during reflow.
            unsafe { PostMessageW(window, LAYOUT_CHANGED, 0, 0) };
            return 0;
        }
        WM_ERASEBKGND => return 1,
        _ => {
            let state =
                unsafe { (GetWindowLongPtrW(window, GWLP_USERDATA) as *const RefCell<S>).as_ref() };
            if let Some(state) = state
                && let Ok(mut state) = state.try_borrow_mut()
                && handle(&mut state)
            {
                return 0;
            }
        }
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// Updates the native name exposed for this window.
pub(super) fn label_window(window: HWND, title: &str, scope: Option<&str>) {
    let title = scope.map_or_else(|| title.to_owned(), |scope| format!("{title} · {scope}"));
    let title: Vec<_> = title.encode_utf16().chain([0]).collect();
    unsafe { SetWindowTextW(window, title.as_ptr()) };
}

pub(super) fn cursor() -> Option<POINT> {
    if let Some((x, y)) = placed_cursor() {
        return Some(POINT { x, y });
    }
    let mut point = POINT::default();
    (unsafe { GetCursorPos(&mut point) } != 0).then_some(point)
}

pub(super) fn invalidate(window: HWND) {
    unsafe { InvalidateRect(window, null(), 0) };
}

pub(super) fn paint(window: HWND, draw: impl FnOnce(HDC)) {
    let mut paint = PAINTSTRUCT::default();
    let dc = unsafe { BeginPaint(window, &mut paint) };
    if !dc.is_null() {
        draw(dc);
    }
    unsafe { EndPaint(window, &paint) };
}

/// A picture in memory for the same drawing code as a window.
pub(super) struct Canvas {
    pub dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    pixels: *mut u8,
    width: i32,
    height: i32,
}

impl Canvas {
    pub fn new(width: i32, height: i32) -> Option<Self> {
        // The slices below take their length from these. Windows allows a negative height.
        if width <= 0 || height <= 0 {
            return None;
        }
        let info = bitmap_info(width, height);
        let mut pixels = null_mut();
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return None;
            }
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0);
            if bitmap.is_null() {
                DeleteDC(dc);
                return None;
            }
            Some(Self {
                dc,
                bitmap,
                previous: SelectObject(dc, bitmap),
                pixels: pixels.cast(),
                width,
                height,
            })
        }
    }

    pub fn dc(&self) -> HDC {
        self.dc
    }

    /// The same bytes to change before the picture goes to a window with transparency.
    pub fn pixels_mut(&mut self) -> &mut [[u8; 4]] {
        unsafe {
            GdiFlush();
            std::slice::from_raw_parts_mut(self.pixels.cast(), (self.width * self.height) as usize)
        }
    }

    /// Shows the picture as the whole window. Its colours are already multiplied by the
    /// alpha in the fourth byte.
    pub fn show(&self, window: HWND, at: Rect) -> bool {
        let position = POINT { x: at.x, y: at.y };
        let size = SIZE {
            cx: self.width,
            cy: self.height,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            GdiFlush();
            UpdateLayeredWindow(
                window,
                null_mut(),
                &position,
                &size,
                self.dc,
                &POINT::default(),
                0,
                &blend,
                ULW_ALPHA,
            ) != 0
        }
    }

    /// Blue, green, red and an unused byte for each pixel, from the top row.
    pub fn pixels(&self) -> &[u8] {
        unsafe {
            GdiFlush();
            std::slice::from_raw_parts(self.pixels, (self.width * self.height * 4) as usize)
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

fn colorref(color: Color32) -> COLORREF {
    u32::from_le_bytes([color.r(), color.g(), color.b(), 0])
}

pub(super) fn rect(bounds: Rect) -> RECT {
    RECT {
        left: bounds.x,
        top: bounds.y,
        right: bounds.x + bounds.width,
        bottom: bounds.y + bounds.height,
    }
}

pub(super) fn fill(dc: HDC, bounds: RECT, color: Color32) {
    unsafe {
        SetDCBrushColor(dc, colorref(color));
        FillRect(dc, &bounds, GetStockObject(DC_BRUSH));
    }
}

/// Copies blue, green, red and unused bytes to the surface.
pub(super) fn pixels(dc: HDC, x: i32, y: i32, width: i32, pixels: &[[u8; 4]]) {
    let height = pixels.len() as i32 / width.max(1);
    let info = bitmap_info(width, height);
    unsafe {
        SetDIBitsToDevice(
            dc,
            x,
            y,
            width as u32,
            height as u32,
            0,
            0,
            0,
            height as u32,
            pixels.as_ptr().cast(),
            &info,
            DIB_RGB_COLORS,
        );
    }
}

fn bitmap_info(width: i32, height: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // Negative for rows from the top.
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// A typeface and how wide its letters are.
#[derive(Clone, Copy)]
pub(super) struct Face {
    name: PCWSTR,
    width: f32,
}

impl Face {
    pub fn plain(width: f32) -> Self {
        let name = w!("Segoe UI");
        Self { name, width }
    }

    pub fn mono() -> Self {
        let name = w!("Consolas");
        Self { name, width: 1.0 }
    }
}

pub(super) struct Font {
    handle: HFONT,
    /// The letters keep their natural width, and [`text`] makes their edges grey.
    natural: bool,
    /// Pixels between its letters, less than zero for closer ones.
    spacing: i32,
}

impl Font {
    pub(super) fn glyph_widths(&self, dc: HDC, label: &str) -> Option<Vec<(char, i32)>> {
        if self.handle.is_null() {
            return None;
        }
        unsafe {
            let previous = SelectObject(dc, self.handle);
            if previous.is_null() {
                return None;
            }
            let widths = label
                .chars()
                .map(|glyph| {
                    let mut utf16 = [0; 2];
                    let wide = glyph.encode_utf16(&mut utf16);
                    let mut size = SIZE::default();
                    let measured =
                        GetTextExtentPoint32W(dc, wide.as_ptr(), wide.len() as i32, &mut size);
                    (measured != 0).then_some((glyph, size.cx))
                })
                .collect();
            SelectObject(dc, previous);
            widths
        }
    }

    /// Without it Windows widens small letters to whole pixels.
    const NATURAL: FONT_QUALITY = 6;

    pub fn new(height: i32, weight: i32) -> Self {
        let mut font = Self::create(height, 0, weight, Self::NATURAL, Face::plain(1.0));
        font.natural = true;
        font
    }

    pub fn spaced(mut self, spacing: i32) -> Self {
        self.spacing = spacing;
        self
    }

    /// The text of the app's pages.
    pub fn mono(height: i32, weight: i32) -> Self {
        let mut font = Self::create(height, 0, weight, Self::NATURAL, Face::mono());
        font.natural = true;
        font
    }

    /// Text with grey edges, for pictures with transparency.
    pub fn smooth(height: i32, weight: i32, face: Face) -> Self {
        let font = Self::create(height, 0, weight, ANTIALIASED_QUALITY, face);
        if face.width == 1.0 {
            return font;
        }
        let Some(average) = font.average_width() else {
            return font;
        };
        let width = (average as f32 * face.width).round().max(1.0) as i32;
        Self::create(height, width, weight, ANTIALIASED_QUALITY, face)
    }

    fn average_width(&self) -> Option<i32> {
        let mut metrics = TEXTMETRICW::default();
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            let previous = SelectObject(dc, self.handle);
            let read = GetTextMetricsW(dc, &mut metrics) != 0;
            SelectObject(dc, previous);
            DeleteDC(dc);
            read.then_some(metrics.tmAveCharWidth)
        }
    }

    fn create(height: i32, width: i32, weight: i32, quality: FONT_QUALITY, face: Face) -> Self {
        let handle = unsafe {
            CreateFontW(
                -height,
                width,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET.into(),
                0,
                0,
                quality.into(),
                0,
                face.name,
            )
        };
        Self {
            handle,
            natural: false,
            spacing: 0,
        }
    }

    pub fn measure_width(&self, label: &str) -> Option<i32> {
        if self.handle.is_null() {
            return None;
        }
        let wide: Vec<_> = label.encode_utf16().collect();
        if wide.is_empty() {
            return Some(0);
        }
        let mut size = RECT::default();
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return None;
            }
            let previous = SelectObject(dc, self.handle);
            if previous.is_null() {
                DeleteDC(dc);
                return None;
            }
            let measured = DrawTextW(
                dc,
                wide.as_ptr(),
                wide.len() as i32,
                &mut size,
                DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
            );
            SelectObject(dc, previous);
            DeleteDC(dc);
            (measured > 0 && size.right > 0).then_some(size.right)
        }
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                DeleteObject(self.handle);
            }
        }
    }
}

/// How much of each pixel the text covers, from the left in the middle of `height`. It draws
/// white on black and takes the brightness.
pub(super) fn coverage(font: &Font, label: &str, width: i32, height: i32) -> Option<Vec<u8>> {
    let canvas = Canvas::new(width, height)?;
    let bounds = RECT {
        left: 0,
        top: 0,
        right: width,
        bottom: height,
    };
    text(canvas.dc, font, bounds, label, Color32::WHITE, false);
    let pixels = canvas.pixels().as_chunks::<4>().0.iter();
    Some(pixels.map(|pixel| pixel[1]).collect())
}

pub(super) fn text(
    dc: HDC,
    font: &Font,
    mut bounds: RECT,
    label: &str,
    color: Color32,
    center: bool,
) {
    let wide: Vec<_> = label.encode_utf16().collect();
    // Windows reads past the end of an empty text.
    if wide.is_empty() {
        return;
    }
    unsafe { SetBkMode(dc, TRANSPARENT as i32) };
    let align = if center { DT_CENTER } else { DT_LEFT };
    if font.natural && soft_text(dc, font, bounds, &wide, color, align) {
        return;
    }
    unsafe {
        let previous = (!font.handle.is_null()).then(|| SelectObject(dc, font.handle));
        SetTextColor(dc, colorref(color));
        DrawTextW(
            dc,
            wide.as_ptr(),
            wide.len() as i32,
            &mut bounds,
            align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        if let Some(previous) = previous {
            SelectObject(dc, previous);
        }
    }
}

/// Draws text with natural widths and grey edges, which a window with transparency needs. Windows
/// has these widths only together with colored edges, so they are mixed here.
fn soft_text(
    dc: HDC,
    font: &Font,
    bounds: RECT,
    wide: &[u16],
    color: Color32,
    align: DRAW_TEXT_FORMAT,
) -> bool {
    // Most frames of a dock move only a ring.
    if unsafe { RectVisible(dc, &bounds) } == 0 {
        return true;
    }
    let (width, height) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
    let Some(mut canvas) = Canvas::new(width, height) else {
        return false;
    };
    let mut inside = RECT {
        left: 0,
        top: 0,
        right: width,
        bottom: height,
    };
    unsafe {
        let previous = SelectObject(canvas.dc, font.handle);
        if previous.is_null() {
            return false;
        }
        SetBkMode(canvas.dc, TRANSPARENT as i32);
        SetTextColor(canvas.dc, colorref(Color32::WHITE));
        SetTextCharacterExtra(canvas.dc, font.spacing);
        DrawTextW(
            canvas.dc,
            wide.as_ptr(),
            wide.len() as i32,
            &mut inside,
            align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        SelectObject(canvas.dc, previous);
    }
    let ink = [color.b(), color.g(), color.r(), 255].map(u32::from);
    for pixel in canvas.pixels_mut() {
        let cover = pixel[..3].iter().map(|&part| u32::from(part)).sum::<u32>() / 3;
        *pixel = ink.map(|part| (part * cover / 255) as u8);
    }
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    unsafe {
        GdiAlphaBlend(
            dc,
            bounds.left,
            bounds.top,
            width,
            height,
            canvas.dc,
            0,
            0,
            width,
            height,
            blend,
        ) != 0
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::desktop_locale::Language;

    /// Draws off screen and returns RGB pixels. Set `TOKEN_MONITOR_PICTURES` to
    /// a folder to keep the picture as well.
    pub(in crate::windows) fn picture(
        name: &str,
        (width, height): (i32, i32),
        draw: impl FnOnce(HDC),
    ) -> Vec<[u8; 3]> {
        let canvas = Canvas::new(width, height).unwrap();
        draw(canvas.dc);
        let pixels: Vec<_> = canvas
            .pixels()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&[b, g, r, _]| [r, g, b])
            .collect();
        if let Some(folder) = std::env::var_os("TOKEN_MONITOR_PICTURES") {
            let path = std::path::Path::new(&folder).join(format!("{name}.png"));
            image::save_buffer(
                path,
                pixels.as_flattened(),
                width as u32,
                height as u32,
                image::ColorType::Rgb8,
            )
            .unwrap();
        }
        pixels
    }

    /// GDI and USER objects held by this process.
    pub(in crate::windows) fn handles() -> [u32; 2] {
        use windows_sys::Win32::System::Threading::{
            GR_GDIOBJECTS, GR_USEROBJECTS, GetCurrentProcess, GetGuiResources,
        };
        [GR_GDIOBJECTS, GR_USEROBJECTS]
            .map(|kind| unsafe { GetGuiResources(GetCurrentProcess(), kind) })
    }

    #[test]
    fn a_display_says_its_number_and_whether_it_is_the_main_one() {
        let [first, second] = &two_displays()[..] else {
            panic!("two displays");
        };
        let names = |language| [first, second].map(|display| display.label(language));
        assert_eq!(
            names(Language::English),
            ["Display 1 (primary)", "Display 2"]
        );
        assert_eq!(
            names(Language::Spanish),
            ["Pantalla 1 (principal)", "Pantalla 2"]
        );
    }

    #[test]
    fn a_picture_needs_a_size() {
        for (width, height) in [(0, 4), (4, 0), (-4, 4), (4, -4), (-4, -4)] {
            assert!(Canvas::new(width, height).is_none(), "{width} by {height}");
        }
        let mut canvas = Canvas::new(3, 2).unwrap();
        assert_eq!((canvas.pixels_mut().len(), canvas.pixels().len()), (6, 24));
    }

    /// A second screen at 200 %, and a first one at 100 %.
    /// They are far below the real screen, so that no app in full screen there covers them and the
    /// real pointer is never on them.
    pub(in crate::windows) fn two_displays() -> Vec<Display> {
        [("DISPLAY1", 0, 96), ("DISPLAY2", 1920, 192)]
            .map(|(name, x, dpi)| {
                let area = Rect {
                    x,
                    y: 20_000,
                    width: 1920,
                    height: 1040,
                };
                Display {
                    name: name.into(),
                    ids: BTreeSet::new(),
                    primary: x == 0,
                    work: area,
                    bounds: area,
                    monitor: null_mut(),
                    dpi,
                }
            })
            .into()
    }

    /// A window below this parent never comes on the screen, even when it is shown.
    pub(in crate::windows) fn keep_off_screen(window: HWND) {
        assert!(!unsafe { SetParent(window, HWND_MESSAGE) }.is_null());
    }

    #[test]
    fn an_empty_text_draws_nothing() {
        let font = Font::new(12, 400);
        assert_eq!(font.measure_width(""), Some(0));
        let bounds = RECT {
            right: 40,
            bottom: 20,
            ..RECT::default()
        };
        let drawn = picture("empty", (40, 20), |dc| {
            text(dc, &font, bounds, "", Color32::WHITE, false)
        });
        assert!(drawn.iter().all(|pixel| *pixel == [0; 3]));
    }

    #[test]
    fn saved_display_follows_the_target_through_source_renumbering() {
        let primary = Display {
            name: "DISPLAY1".into(),
            ids: BTreeSet::from(["target-a".into()]),
            primary: true,
            work: Rect::default(),
            bounds: Rect::default(),
            monitor: null_mut(),
            dpi: 96,
        };
        assert_eq!(
            select_display(std::slice::from_ref(&primary), Some("target-b"))
                .unwrap()
                .preferred_id(),
            "target-a"
        );
        let moved = Display {
            name: "DISPLAY3".into(),
            ids: BTreeSet::from(["target-b".into(), "target-c".into()]),
            primary: false,
            work: Rect::default(),
            bounds: Rect::default(),
            monitor: null_mut(),
            dpi: 96,
        };
        let displays = [primary, moved];
        for target in ["target-b", "target-c"] {
            assert_eq!(
                select_display(&displays, Some(target)).unwrap().name,
                "DISPLAY3"
            );
        }
    }
}
