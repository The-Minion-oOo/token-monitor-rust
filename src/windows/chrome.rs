use super::appearance::Palette;
use super::dashboard_backdrop::{self, Background, Native as NativeBackdrop, Presentation};
pub(super) use super::dashboard_display_mode::Mode as WindowMode;
use super::dashboard_display_mode::is_pinned_command;
use super::display_options::Options;
use super::motion;
use super::surface::taskbar;
use super::token_rate::{self, Boost};
use super::tray::Presence;
use crate::desktop_locale::{self, Text, fill, phrase, text};
use crate::desktop_look::rows::{menu, note, switch_row};
use crate::desktop_look::{Look, bold, icons, marks, paint};
use crate::live_rate::RateUnit;
use crate::profile_json;
use eframe::egui::{self, Color32, Context, Rect, Sense, Ui, ViewportCommand};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWL_STYLE, GetClientRect, GetWindowLongPtrW, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION,
    HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, ICON_BIG, ICON_SMALL, IMAGE_ICON,
    IsIconic, IsWindowVisible, IsZoomed, LoadImageW, SM_CXICON, SM_CXSMICON, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageW, SetWindowLongPtrW,
    SetWindowPos, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_NCDESTROY, WM_NCHITTEST, WM_SETICON,
    WM_SETTINGCHANGE, WS_THICKFRAME,
};
use winit::platform::windows::WindowExtWindows;

/// Four buttons and the gaps between them.
const CONTROLS_WIDTH: f32 = 4.0 * CONTROL.x + 3.0 * CONTROL_GAP;
pub(super) const CAPTION_HEIGHT: f32 = 42.0;
const CAPTION_ICON_SIZE: f32 = 16.0;
const NARROW: f32 = 300.0;
const CAPTION_TITLE_GAP: f32 = 5.0;
const CAPTION_MARK_WIDTH: f32 = CAPTION_ICON_SIZE + DOT_WIDTH;
/// The live dot with the space before it.
const DOT_WIDTH: f32 = 5.0 + 4.0;
const CONTROL: egui::Vec2 = egui::vec2(34.0, 28.0);
/// Used beside the date tabs when the window is too narrow for the full size.
const SMALL_CONTROL: egui::Vec2 = egui::vec2(24.0, 24.0);
const CONTROL_GAP: f32 = 6.0;

#[derive(Clone, Copy, Default, Eq, PartialEq)]
struct CaptionPixels {
    controls: u16,
    height: u16,
    locked: bool,
    /// The end of the title mark, which takes clicks while it has a rate to show.
    mark: u16,
}

impl CaptionPixels {
    fn scaled(controls: f32, pixels_per_point: f32) -> Self {
        Self {
            controls: (controls * pixels_per_point).ceil() as u16,
            height: (CAPTION_HEIGHT * pixels_per_point).ceil() as u16,
            ..Self::default()
        }
    }

    fn pack(self) -> usize {
        usize::from(self.controls)
            | (usize::from(self.height) << 16)
            | (usize::from(self.locked) << 32)
            | (usize::from(self.mark) << 33)
    }

    fn unpack(data: usize) -> Self {
        Self {
            controls: data as u16,
            height: (data >> 16) as u16,
            locked: (data >> 32) & 1 != 0,
            mark: (data >> 33) as u16,
        }
    }
}

#[derive(Default)]
pub(super) struct Chrome {
    window: Option<HWND>,
    native_backdrop: NativeBackdrop,
    backdrop: Option<Presentation>,
    backdrop_retry_at: Option<Instant>,
    window_mode: WindowMode,
    /// The buttons of a narrow window are in the place of its date tabs.
    over_dates: bool,
    window_path: PathBuf,
    window_error: Option<&'static str>,
    keep_above_taskbar: bool,
    keep_above_path: PathBuf,
    keep_above_error: Option<&'static str>,
    above_taskbar: Option<taskbar::Above>,
    tray: Presence,
    hide_taskbar: bool,
    taskbar_path: PathBuf,
    taskbar_error: Option<&'static str>,
    applied_hide_taskbar: bool,
    next_taskbar_check: Option<Instant>,
    caption: CaptionPixels,
    /// Whether the totals are live, for the dot beside the title mark.
    pub(super) connected: bool,
    /// The average rate, which appears beside the title mark under the pointer.
    pub(super) rate: Option<(f64, RateUnit)>,
    boost: Boost,
    /// Whether the mark was clicked while it had a rate.
    pub(super) rate_clicked: bool,
    mark_right: f32,
}

impl Chrome {
    pub(super) fn open(root: &Path, ctx: &Context) -> Self {
        dashboard_backdrop::wake_on_policy_change(ctx);
        let window_path = root.join("window-mode.json");
        let (window_mode, window_error) = match profile_json::read_limited(&window_path, 4096) {
            Ok(mode) => (mode, None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (WindowMode::Normal, None),
            Err(_) => (
                WindowMode::Normal,
                Some("The saved window mode could not be read."),
            ),
        };
        let taskbar_path = root.join("hide-taskbar.json");
        let (hide_taskbar, taskbar_error) = match profile_json::read_limited(&taskbar_path, 4096) {
            Ok(hidden) => (hidden, None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (false, None),
            Err(_) => (false, Some("Could not read the taskbar setting.")),
        };
        let keep_above_path = root.join("keep-above-taskbar.json");
        let (keep_above_taskbar, keep_above_error) =
            match profile_json::read_limited(&keep_above_path, 4096) {
                Ok(enabled) => (enabled, None),
                Err(error) if error.kind() == io::ErrorKind::NotFound => (false, None),
                Err(_) => (false, Some("Could not read the taskbar setting.")),
            };
        if window_mode == WindowMode::Floating {
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(window_mode.level()));
        }
        if window_mode == WindowMode::Desktop {
            ctx.send_viewport_cmd(ViewportCommand::Resizable(false));
        }
        Self {
            window_mode,
            window_path,
            window_error,
            keep_above_taskbar,
            keep_above_path,
            keep_above_error,
            hide_taskbar,
            taskbar_path,
            taskbar_error,
            ..Self::default()
        }
    }

    pub(super) fn window(&self) -> Option<HWND> {
        self.window
    }

    pub(super) fn window_mode(&self) -> WindowMode {
        self.window_mode
    }

    pub(super) fn set_window_mode(&mut self, ctx: &Context, mode: WindowMode) -> bool {
        if self.window_mode == mode && self.window_error.is_none() {
            return true;
        }
        if profile_json::write(&self.window_path, &mode).is_err() {
            self.window_error = Some("Could not save the window mode.");
            return false;
        }
        self.window_error = None;
        self.window_mode = mode;
        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(mode.level()));
        if mode == WindowMode::Desktop {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
        }
        ctx.send_viewport_cmd(ViewportCommand::Resizable(mode.can_maximize()));
        self.sync_above_taskbar();
        true
    }

    /// The bubble stays above the taskbar in every window mode, the window only while it floats.
    pub(super) fn keeps_above_taskbar(&self) -> bool {
        self.keep_above_taskbar
    }

    fn sync_above_taskbar(&mut self) {
        let floats = self.window_mode == WindowMode::Floating;
        let target = self.window.filter(|_| floats && self.keep_above_taskbar);
        if self.above_taskbar.as_ref().map(taskbar::Above::window) != target {
            self.above_taskbar = None;
            self.above_taskbar = target.and_then(taskbar::Above::open);
        }
    }

    pub(super) fn window_settings(&mut self, ui: &mut Ui, bubble: bool) {
        let language = desktop_locale::language(ui);
        if let Some(index) = menu(
            ui,
            language.text(Text::DashboardDisplayMode),
            language.text(self.window_mode.label()),
            WindowMode::ALL
                .iter()
                .map(|mode| language.text(mode.label())),
        ) {
            self.set_window_mode(ui.ctx(), WindowMode::ALL[index]);
        }
        if self.window_mode == WindowMode::Desktop {
            note(
                ui,
                "Desktop pinned keeps the widget below other apps and locks drag/resize while staying clickable.",
            );
        }
        if self.window_mode == WindowMode::Floating || bubble {
            let mut keep_above = self.keep_above_taskbar;
            if switch_row(ui, "Keep above taskbar (Experimental)", &mut keep_above) {
                if profile_json::write(&self.keep_above_path, &keep_above).is_ok() {
                    self.keep_above_taskbar = keep_above;
                    self.keep_above_error = None;
                    self.sync_above_taskbar();
                } else {
                    self.keep_above_error = Some("Could not save the taskbar setting.");
                }
            }
            if let Some(error) = self.keep_above_error {
                ui.small(phrase(ui, error));
            }
        }
        if let Some(error) = self.window_error {
            ui.small(phrase(ui, error));
        }
    }

    pub(super) fn taskbar_settings(&mut self, ui: &mut Ui) {
        let mut hidden = self.hide_taskbar;
        if switch_row(ui, "Hide taskbar icon", &mut hidden) {
            self.save_taskbar_visibility(hidden);
            ui.ctx().request_repaint();
        }
        if self.taskbar_error.is_some() {
            self.taskbar_error_ui(ui);
        } else if self.hide_taskbar
            && self.next_taskbar_check.is_some()
            && !self.applied_hide_taskbar
        {
            ui.small(phrase(
                ui,
                "The taskbar icon stays visible while the tray is unavailable.",
            ));
        } else if self.hide_taskbar {
            note(
                ui,
                "The widget stays on the desktop; use the tray icon or the shortcut to bring it to the front.",
            );
        }
    }

    pub(super) fn taskbar_error_ui(&self, ui: &mut Ui) {
        if let Some(error) = self.taskbar_error {
            ui.small(phrase(ui, error));
        }
    }

    fn apply_presence(&mut self, ctx: &Context, presence: Presence, new_window: bool) {
        if new_window || presence.tray_only != self.tray.tray_only {
            // The tray window takes its size from its last use, so it can't be
            // maximized with a double-click, a snap or Win+Up either.
            ctx.send_viewport_cmd(ViewportCommand::EnableButtons {
                close: true,
                minimized: true,
                maximize: !presence.tray_only,
            });
            self.next_taskbar_check = None;
        }
        self.tray = presence;
        if !presence.show_icon && self.hide_taskbar {
            // Without a tray icon, the taskbar is the only place left to find the
            // window, even if this can't be saved.
            self.save_taskbar_visibility(false);
            self.hide_taskbar = false;
        }
    }

    fn save_taskbar_visibility(&mut self, hidden: bool) {
        if profile_json::write(&self.taskbar_path, &hidden).is_err() {
            self.taskbar_error = Some("Could not save the taskbar setting.");
            return;
        }
        self.hide_taskbar = hidden;
        self.taskbar_error = None;
        self.next_taskbar_check = None;
    }

    pub(super) fn sync(
        &mut self,
        ctx: &Context,
        frame: &eframe::Frame,
        tray: &super::tray::Surface,
        glass_style: Background,
        tint_alpha: u8,
    ) -> Option<Presentation> {
        let window = super::frame_window(frame)?;
        let dark = Palette::active(ctx).dark;
        let new_window = self.window != Some(window);
        if new_window {
            self.window = Some(window);
            self.applied_hide_taskbar = false;
            self.next_taskbar_check = None;
            self.caption = CaptionPixels::default();
            install_frame(window);
            set_icon(window);
            attribute(window, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND);
            self.sync_above_taskbar();
        }
        self.apply_presence(ctx, tray.presence(), new_window);
        self.sync_taskbar(ctx, frame, window, tray);
        let backdrop = self.native_backdrop.sync_window(
            window,
            glass_style,
            Background::Solid,
            dark,
            tint_alpha,
        );
        if backdrop.is_some() {
            self.backdrop_retry_at = None;
        } else if new_window || self.backdrop.is_some() {
            self.backdrop_retry_at = self.native_backdrop.retry_at();
        }
        if unsafe { IsWindowVisible(window) != 0 && IsIconic(window) == 0 } {
            if let Some(wait) = self.native_backdrop.policy_wait() {
                ctx.request_repaint_after(wait);
            }
            let now = Instant::now();
            if let Some(retry_at) = self.backdrop_retry_at.filter(|&retry_at| now < retry_at) {
                ctx.request_repaint_after(retry_at - now);
            } else {
                self.backdrop_retry_at = None;
            }
        }
        if self.backdrop == backdrop {
            return None;
        }
        self.backdrop = backdrop;
        ctx.request_repaint();
        backdrop
    }

    pub(super) fn refresh_native_on_show(&mut self) {
        self.next_taskbar_check = None;
        self.native_backdrop.refresh_policy();
    }

    fn sync_taskbar(
        &mut self,
        ctx: &Context,
        frame: &eframe::Frame,
        handle: HWND,
        tray: &super::tray::Surface,
    ) {
        let hide = self.hide_taskbar || self.tray.tray_only;
        if !hide && !self.applied_hide_taskbar {
            return;
        }
        if unsafe { IsWindowVisible(handle) } == 0 {
            // Reapply after the tray or shortcut shows the window again.
            self.next_taskbar_check = None;
            return;
        }
        let Some(window) = frame.winit_window() else {
            return;
        };
        let now = Instant::now();
        if let Some(next) = self.next_taskbar_check
            && now < next
        {
            ctx.request_repaint_after(next - now);
            return;
        }
        let hidden = hide && tray.is_registered();
        if hidden != self.applied_hide_taskbar || (hidden && self.next_taskbar_check.is_none()) {
            window.set_skip_taskbar(hidden);
            self.applied_hide_taskbar = hidden;
        }
        if hide {
            let interval = Duration::from_secs(5);
            self.next_taskbar_check = Some(now + interval);
            ctx.request_repaint_after(interval);
        }
    }

    pub(super) fn clear(&self) -> [f32; 4] {
        Color32::TRANSPARENT.to_normalized_gamma_f32()
    }

    pub(super) fn background(&self, palette: Palette) -> Color32 {
        palette.panel_fill(self.background_alpha())
    }

    pub(super) fn background_alpha(&self) -> u8 {
        self.backdrop.map_or(255, Presentation::alpha)
    }

    pub(super) fn window_background(&self) -> Background {
        self.backdrop
            .map_or(Background::Solid, Presentation::applied_background)
    }

    /// Whether Windows offers no Accent Blur, so Acrylic takes its place.
    pub(super) fn accent_missing(&self) -> bool {
        self.backdrop.is_some_and(Presentation::accent_missing)
    }

    /// Lets the whole top of the window move it, wherever no button or tab is. In a narrow
    /// window the title alone has almost no room for that. Goes before the widgets on it.
    pub(super) fn move_handle(&self, ui: &Ui) {
        if self.window_mode == WindowMode::Desktop {
            return;
        }
        let window = ui.ctx().viewport_rect();
        let end = ui.data(|data| data.get_temp::<f32>(handle_id()));
        let area = window.with_max_y(end.unwrap_or(window.top() + CAPTION_HEIGHT));
        // With both, a press on a button above it isn't taken for a drag right away.
        let handle = ui.interact(area, handle_id(), Sense::CLICK | Sense::DRAG);
        if handle.drag_started_by(egui::PointerButton::Primary) {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
    }

    /// The handle ends above the next widget.
    pub(super) fn end_handle(ui: &Ui) {
        let end = ui.next_widget_position().y;
        ui.data_mut(|data| data.insert_temp(handle_id(), end));
    }

    pub(super) fn header(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let width = (ui.available_width() - CONTROLS_WIDTH).max(0.0);
            let right = ui.next_widget_position().x + width - CONTROL_GAP;
            let mark = self.mark(ui, width, width);
            self.average_rate(ui, mark, right);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.window_buttons(ui, true, CONTROL);
            });
        });
        self.caption_controls(ui.ctx(), CONTROLS_WIDTH + 15.0);
    }

    /// The title bar with the date tabs, which move below it in a narrow window.
    pub(super) fn home_header(
        &mut self,
        ui: &mut Ui,
        date_width: f32,
        dates: impl FnOnce(&mut Ui),
    ) {
        let inline_width = |control: egui::Vec2| {
            let gaps = 2.0 * ui.spacing().item_spacing.x + 3.0 * CONTROL_GAP;
            CAPTION_MARK_WIDTH + 4.0 * control.x + gaps + date_width
        };
        let room = ui.available_width();
        let Some(size) = [CONTROL, SMALL_CONTROL]
            .into_iter()
            .find(|&size| inline_width(size) <= room)
        else {
            if CAPTION_MARK_WIDTH + 12.0 + date_width <= room {
                self.header_over_dates(ui, date_width, dates);
                return;
            }
            self.header(ui);
            let title_bottom = ui.ctx().viewport_rect().top() + CAPTION_HEIGHT;
            ui.add_space((title_bottom - ui.next_widget_position().y).max(0.0));
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), 28.0),
                egui::Layout::left_to_right(egui::Align::Center),
                dates,
            );
            return;
        };
        let window_right = ui.ctx().viewport_rect().right();
        let show_buttons = ui.rect_contains_pointer(Rect::from_min_max(
            ui.next_widget_position(),
            egui::pos2(ui.max_rect().right(), ui.next_widget_position().y + 30.0),
        ));
        let mark_width = room - inline_width(size) + CAPTION_MARK_WIDTH;
        let title = title(ui, Palette::workspace(ui).text);
        let title = title.map(|title| CAPTION_MARK_WIDTH + CAPTION_TITLE_GAP + title.size().x);
        // The name can take the place of the buttons until the pointer brings them back.
        let hidden = if show_buttons { 0.0 } else { 4.0 * size.x };
        let name_room = mark_width + hidden;
        let mark_width = title
            .filter(|title| *title <= mark_width)
            .unwrap_or(CAPTION_MARK_WIDTH);
        let left = ui
            .horizontal(|ui| {
                let mark = self.mark(ui, mark_width, name_room.max(mark_width));
                let right_to_left = egui::Layout::right_to_left(egui::Align::Center);
                let left = ui.with_layout(right_to_left, |ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(date_width, 28.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        dates,
                    );
                    self.window_buttons(ui, show_buttons, size);
                    ui.next_widget_position().x
                });
                self.average_rate(ui, mark, left.inner);
                left.inner
            })
            .inner;
        self.caption_controls(ui.ctx(), window_right - left);
    }

    /// The title of a narrow window, as in Javis: the date tabs stay beside the mark, and the
    /// window's buttons take their place while the pointer is in the corner beside them or the
    /// keyboard is on them.
    fn header_over_dates(&mut self, ui: &mut Ui, date_width: f32, dates: impl FnOnce(&mut Ui)) {
        let window = ui.ctx().viewport_rect();
        let row = Rect::from_min_size(
            ui.next_widget_position(),
            egui::vec2(ui.available_width(), CONTROL.y),
        );
        let corner = Rect::from_min_max(
            egui::pos2(row.right() - 14.0, window.top()),
            egui::pos2(window.right(), row.bottom()),
        );
        let name = phrase(ui, "Window controls");
        let hotspot = ui.interact(corner, egui::Id::unique("window-controls"), Sense::click());
        hotspot.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
        let pointer = ui.input(|input| input.pointer.hover_pos());
        let on = |area: Rect| pointer.is_some_and(|at| area.contains(at));
        // Between the corner and the tabs, so that a tab is never covered by surprise.
        let entered = on(corner) && !on(row);
        let buttons = Rect::from_min_max(
            egui::pos2(row.right() - CONTROLS_WIDTH - 8.0, window.top()),
            egui::pos2(window.right(), row.bottom() + 6.0),
        );
        let focused = ui
            .memory(|memory| memory.focused())
            .and_then(|id| ui.ctx().read_response(id))
            .is_some_and(|response| self.over_dates && buttons.contains_rect(response.rect));
        self.over_dates =
            entered || hotspot.has_focus() || focused || (self.over_dates && on(buttons));
        let over = self.over_dates;
        let mark_room = row.width() - date_width - 12.0;
        let left = ui
            .horizontal(|ui| {
                let mark = self.mark(ui, CAPTION_MARK_WIDTH, mark_room);
                let right_to_left = egui::Layout::right_to_left(egui::Align::Center);
                let left = ui.with_layout(right_to_left, |ui| {
                    if over {
                        self.window_buttons(ui, true, CONTROL);
                        ui.next_widget_position().x
                    } else {
                        let place = ui.allocate_ui_with_layout(
                            egui::vec2(date_width, 28.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            dates,
                        );
                        place.response.rect.left()
                    }
                });
                self.average_rate(ui, mark, left.inner);
                left.inner
            })
            .inner;
        self.caption_controls(ui.ctx(), window.right() - left);
    }

    /// The title or its mark, with a dot that takes the accent color while the totals are
    /// live. Returns the place of the mark.
    /// It takes up `width`, and its name can reach as far as `room`.
    fn mark(&self, ui: &mut Ui, width: f32, room: f32) -> Option<Rect> {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, CONTROL.y), Sense::hover());
        let palette = Palette::workspace(ui);
        let title = title(ui, palette.text)
            .filter(|title| CAPTION_MARK_WIDTH + CAPTION_TITLE_GAP + title.size().x <= room);
        // The date tabs beside it are a little taller than the row.
        let middle = rect.top() + 15.0;
        let icon = Rect::from_min_size(
            egui::pos2(rect.left(), middle - CAPTION_ICON_SIZE / 2.0),
            egui::Vec2::splat(CAPTION_ICON_SIZE),
        );
        marks::paint_sign(ui, icon, palette.text);
        let whole = title.is_some();
        let mut width = CAPTION_ICON_SIZE;
        if let Some(title) = title {
            width += CAPTION_TITLE_GAP;
            let place = egui::pos2(rect.left() + width, middle - title.mesh_bounds.center().y);
            width += title.size().x;
            ui.painter().galley(place, title, palette.text);
        }
        if Options::of(ui.ctx()).live_dot {
            let dot = egui::pos2(rect.left() + width + DOT_WIDTH - 2.0, middle + 3.0);
            let color = if self.connected {
                palette.accent
            } else {
                palette.secondary
            };
            ui.painter().circle_filled(dot, 2.0, color);
            width += DOT_WIDTH;
        }
        (!whole).then(|| Rect::from_min_size(icon.min, egui::vec2(width, icon.height())))
    }

    /// The rate appears between the mark and `right` while the pointer is over the mark.
    fn average_rate(&mut self, ui: &Ui, mark: Option<Rect>, right: f32) {
        self.rate_clicked = false;
        self.mark_right = 0.0;
        let (Some((rate, unit)), Some(mark)) = (self.rate, mark) else {
            self.boost = Boost::Rest;
            return;
        };
        let target = mark.expand2(egui::vec2(7.0, 0.0));
        self.mark_right = target.right() - ui.ctx().viewport_rect().left();
        let response = ui
            .interact(target, ui.scope_id().with("average-rate"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let value = token_rate::title_text(ui, (rate, unit));
        let name = fill(ui, "Average rate: {value}", &[("value", &value)]);
        let action = phrase(ui, "Switch tok/s and TPM");
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_description(action);
        });
        let held = response.is_pointer_button_down_on() && motion::allowed();
        let now = ui.input(|input| input.time);
        let (rate, long) = self.boost.step(held, rate, now);
        let racing = self.boost != Boost::Rest;
        let value = if racing {
            ui.ctx().request_repaint();
            token_rate::title_text(ui, (rate, unit))
        } else {
            value
        };
        self.rate_clicked = response.clicked() && !long;
        if response.has_focus() {
            let ring = egui::Stroke::new(1.5, Look::of(ui).accent);
            ui.painter()
                .rect_stroke(target, 6, ring, egui::StrokeKind::Inside);
        }
        let hovered = response.contains_pointer() || response.has_focus() || racing;
        let shown = motion::fade(ui, response.id, hovered, motion::allowed());
        let start = mark.right() + 6.0;
        if shown == 0.0 || right <= start {
            return;
        }
        let size = egui::TextStyle::Body.resolve(ui.style()).size * 10.0 / 11.0;
        let color = Look::of(ui).text.gamma_multiply(0.82 * shown);
        let text = egui::RichText::new(value).size(size).color(color);
        let text = egui::WidgetText::from(text).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            right - start,
            egui::TextStyle::Body,
        );
        let at = egui::pos2(start, mark.center().y - text.size().y / 2.0);
        ui.painter().galley(at, text, color);
    }

    fn caption_controls(&mut self, ctx: &Context, width: f32) {
        let caption = CaptionPixels {
            locked: self.window_mode == WindowMode::Desktop,
            mark: (self.mark_right * ctx.pixels_per_point()).ceil() as u16,
            ..CaptionPixels::scaled(width, ctx.pixels_per_point())
        };
        if let Some(window) = self.window
            && self.caption != caption
            // Updating an existing subclass replaces its reference data on this UI thread.
            && unsafe { SetWindowSubclass(window, Some(frame_hit_test), 1, caption.pack()) } != 0
        {
            self.caption = caption;
        }
    }

    fn window_buttons(&mut self, ui: &mut Ui, visible: bool, size: egui::Vec2) {
        let item_spacing = ui.spacing().item_spacing;
        ui.spacing_mut().item_spacing.x = CONTROL_GAP;
        let maximized = ui.input(|input| input.viewport().maximized == Some(true));
        let close = if self.tray.show_icon {
            "Close to tray"
        } else {
            "Close"
        };
        if control(ui, Control::Close, close, false, visible, size).clicked() {
            ui.ctx().send_viewport_cmd(ViewportCommand::Close);
        }
        if control(ui, Control::Minimize, "Minimize", false, visible, size).clicked() {
            // The tray window has no taskbar button to minimize to.
            ui.ctx().send_viewport_cmd(if self.tray.tray_only {
                ViewportCommand::Close
            } else {
                ViewportCommand::Minimized(true)
            });
        }
        // A narrow window stands at the side of the screen, and its title has little room.
        let narrow = !maximized && ui.ctx().viewport_rect().width() < NARROW;
        let can_maximize = self.window_mode.can_maximize() && !self.tray.tray_only && !narrow;
        if can_maximize
            && control(
                ui,
                Control::Maximize,
                if maximized {
                    "Restore window"
                } else {
                    "Maximize"
                },
                maximized,
                visible,
                size,
            )
            .clicked()
        {
            ui.ctx()
                .send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        }
        let mode = self.window_mode;
        let position = WindowMode::ALL.iter().position(|item| *item == mode);
        let next = WindowMode::ALL[position.map_or(0, |index| (index + 1) % 3)];
        let [current, following] = [mode, next].map(|mode| text(ui, mode.label()));
        let pinned = mode != WindowMode::Normal;
        let icon = Control::Pin(mode);
        let name = fill(
            ui,
            "{current}; click for {following}",
            &[("current", &current), ("following", &following)],
        );
        let pin = control(ui, icon, &name, pinned, visible || pinned, size);
        ui.spacing_mut().item_spacing = item_spacing;
        if pin.clicked() {
            self.set_window_mode(ui.ctx(), next);
        }
        if let Some(error) = self.window_error {
            pin.on_hover_text(error);
        }
    }
}

pub(super) fn attribute(window: HWND, name: i32, value: i32) -> bool {
    // The value is a four-byte DWM enum or BOOL for each attribute used here.
    unsafe { DwmSetWindowAttribute(window, name as u32, (&raw const value).cast(), 4) >= 0 }
}

enum Control {
    Close,
    Minimize,
    Maximize,
    Pin(WindowMode),
    Icon(icons::Icon),
}

/// The footer's icon buttons.
pub(super) const FOOTER_CONTROL: egui::Vec2 = egui::vec2(34.0, 30.0);

fn handle_id() -> egui::Id {
    egui::Id::unique("window-handle")
}

/// The app's name, unless its mark is wanted instead.
fn title(ui: &Ui, color: Color32) -> Option<Arc<egui::Galley>> {
    let wanted = !Options::of(ui.ctx()).title_icon_only;
    wanted.then(|| title_text(ui, "Token Monitor", color))
}

fn title_text(ui: &Ui, text: &str, color: Color32) -> Arc<egui::Galley> {
    let text = bold(ui, text).size(ui.text_style_height(&egui::TextStyle::Heading) * 0.96);
    egui::WidgetText::from(text.color(color)).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Heading,
    )
}

pub(super) fn settings_button(ui: &mut Ui, open: bool) -> egui::Response {
    settings_button_with(ui, open, true)
}

/// An invisible button still shows under the pointer and with the focus.
pub(super) fn settings_button_with(ui: &mut Ui, open: bool, visible: bool) -> egui::Response {
    let key = if open {
        Text::CloseSettings
    } else {
        Text::Settings
    };
    let name = desktop_locale::text(ui, key);
    let icon = Control::Icon(icons::SETTINGS);
    control(ui, icon, name, open, visible, FOOTER_CONTROL)
}

fn control(
    ui: &mut Ui,
    icon: Control,
    name: &str,
    selected: bool,
    visible: bool,
    size: egui::Vec2,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, name));
    if !visible && !response.hovered() && !response.has_focus() {
        return response;
    }
    let look = Look::of(ui);
    let painter = ui.painter();
    let focused = response.has_focus();
    let (fill, border) = if selected {
        (look.tint(look.accent, 0.08), look.tint(look.accent, 0.58))
    } else if response.hovered() || focused {
        (look.overlay(0.072), look.line(0.32))
    } else {
        let resting = ui.visuals().widgets.inactive;
        (resting.weak_bg_fill, resting.bg_stroke.color)
    };
    crate::desktop_look::bordered(painter, rect, 7, fill, egui::Stroke::new(1.0, border));
    painter.add(look.inset(rect, 7.0, 0.08));
    if focused {
        let ring = egui::Stroke::new(1.5, look.accent);
        painter.rect_stroke(rect, 7, ring, egui::StrokeKind::Inside);
    }
    let center = rect.center();
    let color = if selected { look.accent } else { look.text };
    let stroke = egui::Stroke::new(1.1, color);
    let line = |a: (f32, f32), b: (f32, f32)| {
        painter.line_segment(
            [center + egui::vec2(a.0, a.1), center + egui::vec2(b.0, b.1)],
            stroke,
        );
    };
    match icon {
        Control::Close => {
            line((-3.0, -3.0), (3.0, 3.0));
            line((-3.0, 3.0), (3.0, -3.0));
        }
        Control::Minimize => line((-4.0, 0.0), (4.0, 0.0)),
        Control::Maximize => {
            let box_at = |center| {
                painter.rect_stroke(
                    Rect::from_center_size(center, egui::vec2(7.0, 7.0)),
                    0,
                    stroke,
                    egui::StrokeKind::Inside,
                )
            };
            if selected {
                box_at(center + egui::vec2(1.5, -1.5));
            }
            box_at(center);
        }
        Control::Pin(mode) => {
            let icon = match mode {
                WindowMode::Normal => icons::CIRCLE,
                WindowMode::Floating => icons::ARROW_UP,
                WindowMode::Desktop => icons::ARROW_DOWN,
            };
            paint(
                painter,
                icon,
                rect.shrink2((size - egui::Vec2::splat(12.0)) / 2.0),
                color,
            );
        }
        Control::Icon(icon) => {
            paint(
                painter,
                icon,
                rect.shrink2((size - egui::Vec2::splat(14.0)) / 2.0),
                color,
            );
        }
    }
    response.on_hover_text(name)
}

/// Gives a window the icon of the exe, in the sizes for its screen. A window without one shows
/// that of Windows on the taskbar.
pub(super) fn set_icon(window: HWND) {
    static ICONS: OnceLock<[isize; 2]> = OnceLock::new();
    // The windows share them until the app ends.
    let icons = ICONS.get_or_init(|| unsafe {
        let (exe, dpi) = (GetModuleHandleW(std::ptr::null()), GetDpiForWindow(window));
        [SM_CXSMICON, SM_CXICON].map(|metric| {
            let size = GetSystemMetricsForDpi(metric, dpi);
            // The number is the one in `build.rs`.
            LoadImageW(exe, 1 as _, IMAGE_ICON, size, size, 0) as isize
        })
    });
    for (kind, icon) in [ICON_SMALL, ICON_BIG].into_iter().zip(icons) {
        unsafe { SendMessageW(window, WM_SETICON, kind as usize, *icon) };
    }
}

fn install_frame(window: HWND) {
    // The root window is owned by the current UI thread. Leave winit's own
    // non-client sizing procedure in the chain to keep the client frameless.
    unsafe {
        if SetWindowSubclass(window, Some(frame_hit_test), 1, 0) != 0 {
            let style = GetWindowLongPtrW(window, GWL_STYLE);
            SetWindowLongPtrW(window, GWL_STYLE, style | WS_THICKFRAME as isize);
            SetWindowPos(
                window,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

unsafe extern "system" fn frame_hit_test(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    subclass: usize,
    caption: usize,
) -> LRESULT {
    let caption = CaptionPixels::unpack(caption);
    if caption.locked {
        if is_pinned_command(message, wparam) {
            return 0;
        }
        if message == WM_NCHITTEST {
            return HTCLIENT as LRESULT;
        }
    }
    if message == WM_NCHITTEST
        && let Some(region) = hit_region(window, lparam, caption)
    {
        return region as LRESULT;
    }
    // The tray icon also follows the taskbar's colour and scale.
    if matches!(message, WM_SETTINGCHANGE | WM_DISPLAYCHANGE | WM_DPICHANGED) {
        dashboard_backdrop::settings_changed();
    }
    if message == WM_NCDESTROY {
        unsafe { RemoveWindowSubclass(window, Some(frame_hit_test), subclass) };
    }
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}

fn hit_region(window: HWND, cursor: LPARAM, caption: CaptionPixels) -> Option<u32> {
    let (POINT { x, y }, rect) = client_hit_point(window, cursor)?;
    let dpi = unsafe { GetDpiForWindow(window) }.max(96);
    if unsafe { IsZoomed(window) == 0 }
        && let Some(edge) = resize_hit_region(x, y, rect.right, rect.bottom, dpi)
    {
        return Some(edge);
    }
    let px = |logical| logical * dpi as i32 / 96;
    let controls = if caption.controls == 0 {
        px(CONTROLS_WIDTH as i32 + 15)
    } else {
        i32::from(caption.controls)
    };
    let title_height = if caption.height == 0 {
        px(CAPTION_HEIGHT as i32)
    } else {
        i32::from(caption.height)
    };
    let title = i32::from(caption.mark)..rect.right - controls;
    (y < title_height && title.contains(&x)).then_some(HTCAPTION)
}

pub(super) fn client_hit_point(window: HWND, cursor: LPARAM) -> Option<(POINT, RECT)> {
    let mut point = POINT {
        x: cursor as i16 as i32,
        y: (cursor >> 16) as i16 as i32,
    };
    let mut rect = RECT::default();
    // Both coordinates come from the same HWND and use physical Windows pixels.
    if unsafe { ScreenToClient(window, &mut point) == 0 || GetClientRect(window, &mut rect) == 0 } {
        return None;
    }
    let x = point.x;
    let y = point.y;
    if !(0..rect.right).contains(&x) || !(0..rect.bottom).contains(&y) {
        return None;
    }
    Some((point, rect))
}

pub(super) fn resize_hit_region(x: i32, y: i32, width: i32, height: i32, dpi: u32) -> Option<u32> {
    let edge = 6 * dpi as i32 / 96;
    let corner = 13 * dpi as i32 / 96;
    let left = x < edge;
    let right = x >= width - edge;
    let top = y < edge;
    let bottom = y >= height - edge;
    if (top && x < corner) || (left && y < corner) {
        Some(HTTOPLEFT)
    } else if (top && x >= width - corner) || (right && y < corner) {
        Some(HTTOPRIGHT)
    } else if (bottom && x < corner) || (left && y >= height - corner) {
        Some(HTBOTTOMLEFT)
    } else if (bottom && x >= width - corner) || (right && y >= height - corner) {
        Some(HTBOTTOMRIGHT)
    } else if top {
        Some(HTTOP)
    } else if bottom {
        Some(HTBOTTOM)
    } else if left {
        Some(HTLEFT)
    } else if right {
        Some(HTRIGHT)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::WindowLevel;

    #[test]
    fn the_total_moves_the_smallest_window_and_a_button_on_it_still_clicks() {
        let root = tempfile::tempdir().unwrap();
        #[derive(Clone, Copy)]
        enum Spot {
            Total,
            Tab,
            Page,
        }
        // Whether pulling there moves the window, and whether the button was clicked.
        let pull = |mode, spot, by: f32| {
            let ctx = Context::default();
            let mut chrome = Chrome::open(root.path(), &ctx);
            chrome.window_mode = mode;
            let (mut moved, mut clicked) = (false, false);
            let mut frame = |events| {
                let size = egui::Vec2::from(crate::windows::main_placement::SMALLEST);
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                    events,
                    ..Default::default()
                };
                let mut at = egui::Pos2::ZERO;
                let mut output = ctx.run_ui(input, |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    chrome.move_handle(ui);
                    chrome.header(ui);
                    let total = ui.label("Total tokens");
                    let tab = ui.button("Tab");
                    clicked |= tab.clicked();
                    Chrome::end_handle(ui);
                    let page = ui.label("Limits");
                    at = match spot {
                        Spot::Total => total.rect.center(),
                        Spot::Tab => tab.rect.center(),
                        Spot::Page => page.rect.center(),
                    };
                });
                output.textures_delta.clear();
                let root = &output.viewport_output[&egui::ViewportId::ROOT];
                moved |= root.commands.contains(&ViewportCommand::StartDrag);
                at
            };
            frame(vec![]);
            let from = frame(vec![]);
            let button = |pressed, pos| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(vec![egui::Event::PointerMoved(from)]);
            frame(vec![button(true, from)]);
            let to = from + egui::vec2(by, by);
            frame(vec![egui::Event::PointerMoved(to)]);
            frame(vec![button(false, to)]);
            (moved, clicked)
        };
        assert_eq!(pull(WindowMode::Normal, Spot::Total, 30.0), (true, false));
        assert_eq!(pull(WindowMode::Floating, Spot::Tab, 30.0), (true, false));
        assert_eq!(pull(WindowMode::Desktop, Spot::Total, 30.0), (false, false));
        // A click stays a click, and the page below the total doesn't move the window.
        assert_eq!(pull(WindowMode::Normal, Spot::Tab, 0.0), (false, true));
        assert_eq!(pull(WindowMode::Normal, Spot::Total, 0.0), (false, false));
        assert_eq!(pull(WindowMode::Normal, Spot::Page, 30.0), (false, false));
    }

    #[test]
    fn a_narrow_title_keeps_its_dates_until_the_pointer_is_in_the_corner() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        ctx.enable_accesskit();
        let mut chrome = Chrome::open(root.path(), &ctx);
        let mut frame = |events| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(240.0, 1084.0),
                )),
                events,
                ..Default::default()
            };
            let mut dates = false;
            let mut output = ctx.run_ui(input, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(14, 12))
                    .show(ui, |ui| {
                        chrome.home_header(ui, 146.0, |ui| {
                            dates = true;
                            ui.label("Day");
                        });
                    });
            });
            output.textures_delta.clear();
            let nodes = output.platform_output.accesskit_update.unwrap().nodes;
            let close = nodes
                .iter()
                .any(|(_, node)| node.label().is_some_and(|name| name.starts_with("Close")));
            (dates, close)
        };
        let at = |x, y| vec![egui::Event::PointerMoved(egui::pos2(x, y))];
        assert_eq!(frame(vec![]), (true, false));
        // Over the tabs they stay, and the corner beside them brings the buttons.
        frame(at(180.0, 26.0));
        assert_eq!(frame(vec![]), (true, false));
        frame(at(233.0, 20.0));
        assert_eq!(frame(vec![]), (false, true));
        // On the way to a button they stay.
        frame(at(150.0, 26.0));
        assert_eq!(frame(vec![]), (false, true));
        frame(at(120.0, 300.0));
        assert_eq!(frame(vec![]), (true, false));
    }

    #[test]
    fn the_keyboard_shows_the_title_rate_and_switches_its_unit() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        ctx.enable_accesskit();
        let mut chrome = Chrome::open(root.path(), &ctx);
        chrome.rate = Some((42.0, RateUnit::TokensPerSecond));
        let mut frame = |events| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(480.0, 200.0),
                )),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| chrome.header(ui));
            output.textures_delta.clear();
            let shown = output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text().contains("42"))
            });
            let nodes = output.platform_output.accesskit_update.unwrap().nodes;
            let named = nodes.iter().any(|(_, node)| {
                node.label() == Some("Average rate: ≈ 42 tok/s")
                    && node.description() == Some("Switch tok/s and TPM")
            });
            (shown, named, chrome.rate_clicked)
        };
        let press = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        assert_eq!(frame(vec![]), (false, true, false));
        frame(vec![press(egui::Key::Tab)]);
        for _ in 0..20 {
            frame(vec![]);
        }
        assert_eq!(frame(vec![]), (true, true, false));
        assert_eq!(frame(vec![press(egui::Key::Enter)]), (true, true, true));
    }

    #[test]
    fn the_title_is_written_out_only_when_wanted_and_there_is_room() {
        let ctx = Context::default();
        let root = tempfile::tempdir().unwrap();
        let titled = |json: &str, width| {
            std::fs::write(root.path().join("display.json"), json).unwrap();
            super::super::display_options::Settings::open(root.path(), &ctx, false);
            let mut chrome = Chrome::default();
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                chrome.rate = Some((42.0, RateUnit::TokensPerSecond));
                let mark = chrome.mark(ui, width, width);
                chrome.average_rate(ui, mark, width);
            });
            output.textures_delta.clear();
            let shows = |wanted: &str| {
                output.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == wanted)
                })
            };
            assert!(output.shapes.iter().any(|draw| {
                matches!(&draw.shape, egui::Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default())
            }));
            let shows_title = shows("Token Monitor");
            // The rate shows beside the mark only.
            assert_eq!(chrome.mark_right == 0.0, shows_title);
            shows_title
        };
        assert!(!titled("{}", 300.0));
        assert!(titled(r#"{"titleIconOnly":false}"#, 300.0));
        assert!(!titled(r#"{"titleIconOnly":false}"#, 60.0));
    }

    #[test]
    fn tray_only_mode_blocks_maximizing_and_updates_the_taskbar_at_once() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut chrome = Chrome::open(root.path(), &ctx);
        let mut apply = |tray_only| {
            chrome.next_taskbar_check = Some(Instant::now() + Duration::from_secs(5));
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let presence = Presence {
                    tray_only,
                    ..Presence::default()
                };
                chrome.apply_presence(ui.ctx(), presence, false);
            });
            output.textures_delta.clear();
            let maximize: Vec<_> = output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .filter_map(|command| match command {
                    ViewportCommand::EnableButtons { maximize, .. } => Some(*maximize),
                    _ => None,
                })
                .collect();
            (maximize, chrome.next_taskbar_check.is_some())
        };
        assert_eq!(apply(true), (vec![false], false));
        assert_eq!(apply(true), (vec![], true));
        assert_eq!(apply(false), (vec![true], false));
    }

    #[test]
    fn hiding_the_tray_icon_always_brings_back_the_taskbar_icon() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let hidden = Presence {
            show_icon: false,
            tray_only: false,
        };
        let path = root.path().join("hide-taskbar.json");
        std::fs::write(&path, "true").unwrap();
        let mut chrome = Chrome::open(root.path(), &ctx);
        chrome.apply_presence(&ctx, Presence::default(), true);
        assert!(chrome.hide_taskbar);
        chrome.apply_presence(&ctx, hidden, false);
        assert!(!chrome.hide_taskbar && chrome.taskbar_error.is_none());
        assert!(!Chrome::open(root.path(), &ctx).hide_taskbar);

        std::fs::write(&path, "true").unwrap();
        let mut chrome = Chrome::open(root.path(), &ctx);
        chrome.taskbar_path = root.path().to_owned();
        chrome.apply_presence(&ctx, hidden, true);
        assert!(!chrome.hide_taskbar && chrome.taskbar_error.is_some());
    }

    #[test]
    fn resize_regions_scale_with_monitor_dpi() {
        for (x, y, expected) in [
            (8, 18, Some(HTTOPLEFT)),
            (891, 18, Some(HTTOPRIGHT)),
            (8, 581, Some(HTBOTTOMLEFT)),
            (891, 581, Some(HTBOTTOMRIGHT)),
            (8, 300, Some(HTLEFT)),
            (891, 300, Some(HTRIGHT)),
            (450, 8, Some(HTTOP)),
            (450, 591, Some(HTBOTTOM)),
            (450, 300, None),
        ] {
            assert_eq!(resize_hit_region(x, y, 900, 600, 144), expected);
        }
        assert_eq!(resize_hit_region(8, 300, 900, 600, 96), None);
        assert_eq!(resize_hit_region(5, 300, 900, 600, 96), Some(HTLEFT));
    }

    #[test]
    fn saved_window_mode_applies_after_restart_and_survives_write_failure() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut chrome = Chrome::open(root.path(), &ctx);
        assert!(chrome.window_mode == WindowMode::Normal);
        assert!(chrome.window_error.is_none());

        fn levels(ctx: &Context, mut run: impl FnMut(&Context)) -> Vec<WindowLevel> {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| run(ui.ctx()));
            output.textures_delta.clear();
            output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .filter_map(|command| match command {
                    ViewportCommand::WindowLevel(level) => Some(*level),
                    _ => None,
                })
                .collect()
        }

        assert_eq!(
            levels(&ctx, |ctx| {
                assert!(chrome.set_window_mode(ctx, WindowMode::Floating));
            }),
            [WindowLevel::AlwaysOnTop]
        );
        let fresh = Context::default();
        let mut reopened = Chrome::open(root.path(), &fresh);
        assert_eq!(levels(&fresh, |_| {}), [WindowLevel::AlwaysOnTop]);
        let saved = reopened.window_path.clone();
        reopened.window_path = root.path().to_owned();
        assert!(
            levels(&fresh, |ctx| {
                assert!(!reopened.set_window_mode(ctx, WindowMode::Normal));
            })
            .is_empty()
        );
        assert!(reopened.window_mode == WindowMode::Floating);
        assert!(reopened.window_error.is_some());
        reopened.window_path = saved.clone();
        assert_eq!(
            levels(&fresh, |ctx| {
                assert!(reopened.set_window_mode(ctx, WindowMode::Normal));
            }),
            [WindowLevel::Normal]
        );
        assert!(Chrome::open(root.path(), &Context::default()).window_mode == WindowMode::Normal);
        let pinned = Context::default();
        let _ = levels(&pinned, |ctx| {
            assert!(reopened.set_window_mode(ctx, WindowMode::Desktop));
        });
        let reopened = Chrome::open(root.path(), &Context::default());
        assert!(reopened.window_mode == WindowMode::Desktop && reopened.window_error.is_none());
        std::fs::write(saved, b"null").unwrap();
        let unsupported = Chrome::open(root.path(), &Context::default());
        assert!(
            unsupported.window_mode == WindowMode::Normal && unsupported.window_error.is_some()
        );
    }

    #[test]
    fn taskbar_preference_survives_restart_and_keeps_its_last_value_when_saving_fails() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut chrome = Chrome::open(root.path(), &ctx);
        assert!(!chrome.hide_taskbar && chrome.taskbar_error.is_none());
        chrome.save_taskbar_visibility(true);
        let mut reopened = Chrome::open(root.path(), &ctx);
        assert!(reopened.hide_taskbar && reopened.taskbar_error.is_none());

        let saved = reopened.taskbar_path.clone();
        reopened.taskbar_path = root.path().to_owned();
        reopened.save_taskbar_visibility(false);
        assert!(reopened.hide_taskbar && reopened.taskbar_error.is_some());
        reopened.taskbar_path = saved.clone();
        reopened.save_taskbar_visibility(false);
        assert!(!Chrome::open(root.path(), &ctx).hide_taskbar);

        std::fs::write(saved, b"null").unwrap();
        let damaged = Chrome::open(root.path(), &ctx);
        assert!(!damaged.hide_taskbar && damaged.taskbar_error.is_some());
    }

    #[test]
    fn caption_metrics_scale_with_application_zoom_and_native_dpi() {
        let base = CaptionPixels::scaled(CONTROLS_WIDTH + 15.0, 1.25);
        assert_eq!((base.controls, base.height), (212, 53));
        let zoomed = CaptionPixels::scaled(CONTROLS_WIDTH + 15.0, 1.25 * 1.6);
        assert_eq!((zoomed.controls, zoomed.height), (338, 84));
        assert!(CaptionPixels::unpack(zoomed.pack()) == zoomed);
        let marked = CaptionPixels { mark: 61, ..base };
        assert!(CaptionPixels::unpack(marked.pack()) == marked);
        let locked = CaptionPixels {
            locked: true,
            ..zoomed
        };
        assert!(CaptionPixels::unpack(locked.pack()) == locked);
    }

    #[test]
    fn the_title_mark_is_in_the_middle_of_the_title_bar() {
        for zoom in [1.0, 1.25, 1.5] {
            let ctx = Context::default();
            ctx.set_zoom_factor(zoom);
            let mut middle = 0.0;
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                // The date tabs are 30 points tall and start with the row.
                middle = ui.cursor().top() + 15.0;
                Chrome::default().mark(ui, CAPTION_MARK_WIDTH, CAPTION_MARK_WIDTH);
            });
            output.textures_delta.clear();
            let mut icon = None;
            let mut dot = None;
            for draw in &output.shapes {
                match &draw.shape {
                    egui::Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default() => {
                        icon = Some(mesh.calc_bounds());
                    }
                    egui::Shape::Circle(circle) => dot = Some(circle.center.y),
                    _ => {}
                }
            }
            let icon = icon.unwrap();
            let center = icon.center().y;
            assert!(
                (center - middle).abs() <= 1.0 / zoom,
                "{zoom}: {center} beside {middle}"
            );
            assert_eq!(dot.unwrap(), middle + 3.0);
        }
    }
}
