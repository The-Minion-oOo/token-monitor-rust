//! The drawer over the right side of the Dashboard, which comes up from below in the main window,
//! and the rows it shares with the panels.
//! Everything here is plain painting, so another look only has to change this file.
//!
//! A page keeps one [`Drawer`] beside whatever says what is open. It calls [`Drawer::open`] with
//! the control that was used, then once per frame, after drawing the page behind, either
//! [`Drawer::show`] with any contents or [`Drawer::rest`] when nothing is open.

use super::appearance::Palette;
use super::device_icons;
use super::glass::{Glass, Pane};
use super::motion;
use super::theme;
use crate::desktop_locale::{self, Text};
use crate::desktop_look::{self, Look, bold, bold_font, heavy_font, icons, marks, rows, scaled};
use crate::device_kind::Kind;
use crate::usage::Tool;
use eframe::egui::{self, Align2, Color32, FontId, Rect, RichText, Ui, pos2, vec2};

#[derive(Clone, Copy)]
pub(super) enum Mark {
    Logo(marks::Mark<'static>),
    Swatch(Color32),
    Workspace,
    /// This computer.
    Device,
    /// Another one.
    Peer(Kind),
}

impl Mark {
    pub(super) fn tool(tool: Tool) -> Self {
        Self::Logo(marks::Mark::Tool(tool))
    }

    /// The logo of the company that made `model`, or `color` when it isn't known.
    pub(super) fn model(model: &str, color: Color32) -> Self {
        theme::model_vendor(model).map_or(Self::Swatch(color), |vendor| {
            Self::Logo(marks::Mark::Vendor(Some(vendor)))
        })
    }

    /// Paints the mark in the color of logos, which is stronger on a `lit` row.
    pub(super) fn paint(self, ui: &Ui, center: egui::Pos2, size: f32, lit: bool) {
        let paint = ui.painter();
        let place = |size| Rect::from_center_size(center, egui::Vec2::splat(size));
        let text = Palette::workspace(ui).text;
        let color = text.gamma_multiply(if lit { 0.94 } else { 0.78 });
        match self {
            Self::Logo(logo) => marks::paint(ui, logo, center, size, color),
            Self::Swatch(color) => {
                paint.rect_filled(place(8.0), 2, color);
            }
            Self::Workspace => icons::paint(paint, icons::PROJECT, place(size), color),
            Self::Device => {
                device_icons::paint(ui, device_icons::this(ui.ctx()), center, size, text)
            }
            Self::Peer(kind) => device_icons::paint(ui, kind, center, size, text),
        }
    }
}

pub(super) struct Head<'a> {
    pub(super) mark: Option<Mark>,
    pub(super) title: &'a str,
    /// Left out when empty.
    pub(super) subtitle: &'a str,
    /// Reaches the bottom of the window, however short its contents are.
    pub tall: bool,
    /// Holds a form, which a click on the page behind must not throw away.
    pub form: bool,
    /// Has the smaller head and margins of a form.
    pub sheet: bool,
    /// Comes up from the bottom over the whole width, as in the main window. It draws no title,
    /// and the first row of its contents leaves [`BESIDE`] for the close button.
    pub below: bool,
}

/// The space for the close button of a sheet from below.
pub(super) const BESIDE: f32 = 44.0;

/// A sheet that is let go further down than this closes, in points.
const PULLED: f32 = 80.0;

pub(super) struct Shown<T> {
    pub(super) contents: T,
    /// Escape, the close button, the dimmed page or `ui.close()` in the contents was used.
    pub(super) closed: bool,
}

/// What a drawer keeps between frames.
#[derive(Default)]
pub(super) struct Drawer {
    /// The control that opened it, which gets the focus back.
    opener: Option<egui::Id>,
    focus_close: bool,
    pane: Pane,
    /// The space beside its contents, above and under them.
    margin: [i8; 3],
    /// When a sheet from below started to come up.
    opened: Option<f64>,
    /// How far it is pulled down.
    pull: f32,
    height: f32,
    pub(super) scroll: f32,
    restore_scroll: Option<f32>,
}

impl Drawer {
    pub(super) fn open(&mut self, opener: egui::Id) {
        self.opener = Some(opener);
        (self.opened, self.pull) = (None, 0.0);
        self.turn_to(0.0);
    }

    /// Shows other content in the open drawer, scrolled to `scroll`.
    pub(super) fn turn_to(&mut self, scroll: f32) {
        self.focus_close = true;
        self.restore_scroll = Some(scroll);
    }

    /// Gives the focus back in the first frame without the drawer. While it shows, and for the
    /// controls drawn in the frame after, egui takes the focus from everything behind it.
    pub(super) fn rest(&mut self, ui: &Ui) {
        if let Some(opener) = self.opener.take() {
            ui.memory_mut(|memory| memory.request_focus(opener));
            ui.ctx().request_repaint();
        }
    }

    /// Draws the drawer with `contents` in a scroll area. The close button takes the focus
    /// when it opens, unless the contents ask for it.
    pub(super) fn show<T>(
        &mut self,
        ui: &Ui,
        head: Head<'_>,
        contents: impl FnOnce(&mut Ui) -> T,
    ) -> Shown<T> {
        self.panel(ui, head, |drawer, ui, height| {
            drawer.body(ui, height, contents)
        })
    }

    /// Draws the drawer around contents that call [`Drawer::body`] themselves, to put something
    /// under it. They get the height that is left for both.
    pub(super) fn panel<T>(
        &mut self,
        ui: &Ui,
        head: Head<'_>,
        contents: impl FnOnce(&mut Self, &mut Ui, f32) -> T,
    ) -> Shown<T> {
        let id = ui.make_persistent_id("dashboard-drawer");
        let view = ui.ctx().content_rect();
        let palette = Palette::workspace(ui);
        let (width, tallest, corner, area) = if head.below {
            let now = ui.input(|input| input.time);
            let opened = *self.opened.get_or_insert(now);
            let down = self.height * motion::away(ui, opened, motion::allowed()) + self.pull;
            let area = egui::Modal::default_area(id)
                .constrain(false)
                .anchor(Align2::CENTER_BOTTOM, vec2(0.0, down));
            // A low window has no room to leave free above it.
            let tallest = (view.height() * 0.88).max(view.height().min(260.0));
            (view.width(), tallest - 8.0, 16, area)
        } else {
            let width = (view.width() - 28.0).clamp(100.0, 410.0);
            let area = egui::Modal::default_area(id).anchor(Align2::RIGHT_TOP, vec2(-14.0, 48.0));
            (width, view.height() - 70.0, 14, area)
        };
        let look = Look::of(ui);
        let shadow = egui::Shadow {
            offset: [0, 20],
            blur: 50,
            spread: 0,
            color: Color32::from_black_alpha(92),
        };
        let frame = egui::Frame::new().inner_margin(4);
        let glass = Glass {
            tint: palette.panel.gamma_multiply(0.46),
            light: look.overlay(1.0),
            shine: [0.075, 0.025],
            radius: f32::from(corner),
            fade: 1.0,
        };
        let modal = egui::Modal::new(id)
            .area(area)
            .frame(frame)
            .backdrop_color(Color32::from_black_alpha(41))
            .show(ui.ctx(), |ui| {
                let back = ui.painter().add(egui::Shape::Noop);
                ui.set_width(width - 8.0);
                // The area offers only its last height, which would keep longer contents cut off.
                ui.set_max_height(tallest);
                if head.tall {
                    ui.set_min_height(tallest);
                }
                ui.spacing_mut().item_spacing.y = 0.0;
                let top = ui.cursor().top();
                if head.below {
                    self.margin = [14, 0, 0];
                    self.grip(ui);
                } else {
                    let (side, above, under) = if head.sheet {
                        (16, 14, 14)
                    } else {
                        (18, 17, 15)
                    };
                    self.margin = [side, side - 2, side];
                    egui::Frame::new()
                        .inner_margin(egui::Margin {
                            left: side,
                            right: side,
                            top: above,
                            bottom: under,
                        })
                        .show(ui, |ui| self.head(ui, &head, view.height() * 0.3, palette));
                    let below = ui.cursor().top() + 0.5;
                    ui.painter()
                        .hline(ui.max_rect().x_range(), below, (1.0, line(ui)));
                    ui.add_space(1.0);
                }
                let output = contents(self, ui, tallest - (ui.cursor().top() - top));
                if head.below {
                    let right = ui.max_rect().right() - 10.0;
                    let place =
                        Rect::from_min_size(pos2(right - 34.0, top + 15.0), vec2(34.0, 28.0));
                    self.close(ui, place, palette);
                }
                let rect = ui.min_rect().expand(4.0);
                self.height = rect.height();
                let solid = || egui::Shape::rect_filled(rect, corner, palette.panel);
                let glass = self.pane.paint(ui.ctx(), rect, glass);
                let outline = egui::Stroke::new(1.0, look.line(0.18));
                let outline = egui::Shape::from(egui::epaint::RectShape::stroke(
                    rect,
                    corner,
                    outline,
                    egui::StrokeKind::Inside,
                ));
                // Light falls on the upper edge.
                let shine = if palette.dark { 0.05 } else { 0.45 };
                let shine = egui::Stroke::new(1.0, look.tint(Color32::WHITE, shine));
                let edge = rect.x_range().shrink(f32::from(corner));
                let edge = egui::Shape::hline(edge, rect.top() + 1.5, shine);
                let back_of = vec![glass.unwrap_or_else(solid), outline, edge];
                ui.painter().set(back, egui::Shape::Vec(back_of));
                shadow_beside(ui, rect, corner, shadow);
                output
            });
        // A click that only closes a menu of the contents keeps the drawer open.
        let kept = (modal.any_popup_open || head.form) && modal.backdrop_response.clicked();
        let closed = modal.should_close() && !kept;
        if closed {
            // The focus marks a control and opens its details, so after a click it stays away.
            if ui.input(|input| input.pointer.any_click()) {
                self.opener = None;
            }
            ui.ctx().request_repaint();
        }
        Shown {
            contents: modal.inner,
            closed,
        }
    }

    /// The contents of the drawer in a scroll area that is at most `height` tall.
    pub(super) fn body<T>(
        &mut self,
        ui: &mut Ui,
        height: f32,
        contents: impl FnOnce(&mut Ui) -> T,
    ) -> T {
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("dashboard-drawer-body")
            .max_height(height.max(30.0));
        if let Some(offset) = self.restore_scroll.take() {
            scroll = scroll.vertical_scroll_offset(offset);
        }
        let [side, above, under] = self.margin;
        let output = scroll.show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin {
                    left: side,
                    right: side,
                    top: above,
                    bottom: under,
                })
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    contents(ui)
                })
                .inner
        });
        self.scroll = output.state.clamped_offset().y;
        output.inner
    }

    /// The bar at the top of a sheet from below. Pulled down far enough, it closes the sheet.
    fn grip(&mut self, ui: &mut Ui) {
        let size = vec2(ui.available_width(), 18.0);
        let (rect, grip) = ui.allocate_exact_size(size, egui::Sense::drag());
        let bar = Rect::from_center_size(pos2(rect.center().x, rect.top() + 5.0), vec2(36.0, 4.0));
        ui.painter().rect_filled(bar, 2, Look::of(ui).line(0.28));
        if grip.dragged() {
            self.pull = (self.pull + grip.drag_delta().y).max(0.0);
        } else if std::mem::take(&mut self.pull) > PULLED {
            ui.close();
        }
    }

    /// The close button over the contents of a sheet from below.
    fn close(&mut self, ui: &Ui, rect: Rect, palette: Palette) {
        let name = desktop_locale::text(ui, Text::DashboardActivityClose);
        let close = ui.interact(rect, ui.make_persistent_id("close"), egui::Sense::click());
        close.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
        if std::mem::take(&mut self.focus_close) {
            close.request_focus();
        }
        let look = Look::of(ui);
        let lit = close.hovered() || close.has_focus();
        let line = if desktop_look::outlined(&close) {
            look.accent
        } else {
            look.line(0.14)
        };
        let (paint, line) = (ui.painter(), egui::Stroke::new(1.0, line));
        // What scrolls under it stays faint, and the sheet still shows through.
        paint.rect_filled(rect, 7, look.tint(palette.panel, 0.35));
        let fill = look.overlay(if lit { 0.09 } else { 0.055 });
        desktop_look::bordered(paint, rect, 7, fill, line);
        let cross = Rect::from_center_size(rect.center(), egui::Vec2::splat(11.0));
        icons::paint(paint, icons::CLOSE, cross, look.text);
        if close.clicked() {
            ui.close();
        }
    }

    fn head(&mut self, ui: &mut Ui, head: &Head<'_>, tallest: f32, palette: Palette) {
        ui.horizontal_top(|ui| {
            if let Some(mark) = head.mark {
                let (icon, _) = ui.allocate_exact_size(vec2(25.0, 38.0), egui::Sense::hover());
                mark.paint(ui, icon.center(), 25.0, false);
                ui.add_space(2.0);
            }
            let width = (ui.available_width() - 24.0 - ui.spacing().item_spacing.x).max(40.0);
            let column = egui::Layout::top_down(egui::Align::Min);
            ui.allocate_ui_with_layout(vec2(width, 0.0), column, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("dashboard-drawer-title")
                    .max_height(tallest)
                    // The row around it has no height of its own to offer.
                    .min_scrolled_height(tallest)
                    .show(ui, |ui| {
                        ui.set_width(width);
                        let (size, gap) = if head.sheet { (14.0, 0.0) } else { (15.0, 3.0) };
                        ui.spacing_mut().item_spacing.y = gap;
                        ui.add(
                            egui::Label::new(bold(ui, head.title).font(heavy_font(ui, size)))
                                .wrap(),
                        );
                        if !head.subtitle.is_empty() {
                            let subtitle = RichText::new(head.subtitle).size(scaled(ui, 11.0));
                            ui.add(egui::Label::new(subtitle.color(palette.secondary)).wrap());
                        }
                    });
            });
            let name = desktop_locale::text(ui, Text::DashboardActivityClose);
            let back = ui.painter().add(egui::Shape::Noop);
            let close = rows::icon_button(ui, icons::CLOSE, name);
            let fill = Look::of(ui).overlay(0.055);
            let frame = close.rect.expand(3.0);
            ui.painter()
                .set(back, egui::Shape::rect_filled(frame, 7, fill));
            if std::mem::take(&mut self.focus_close) {
                close.request_focus();
            }
            if close.clicked() {
                ui.close();
            }
        });
    }
}

pub(super) fn line(ui: &Ui) -> Color32 {
    Look::of(ui).line(0.105)
}

/// The hover shade and the focus ring of a row.
pub(super) fn row_background(ui: &Ui, row: &egui::Response, radius: f32) {
    let look = Look::of(ui);
    if row.hovered() || row.has_focus() {
        let shade = look.overlay(0.055);
        ui.painter().rect_filled(row.rect, radius, shade);
    }
    if row.has_focus() {
        ui.painter().rect_stroke(
            row.rect,
            radius,
            (1.5, look.accent),
            egui::StrokeKind::Inside,
        );
    }
}

/// How far the shade of a row reaches past its contents.
pub(super) const INSET: egui::Vec2 = vec2(8.0, 0.0);

/// A row that opens something. Its ID follows the item, so it keeps the focus when rows move.
pub(super) fn click_row(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    height: f32,
    name: &str,
) -> egui::Response {
    let id = ui.make_persistent_id(id);
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), scaled(ui, height)));
    let row = ui.interact(rect.expand2(INSET), id, egui::Sense::click());
    row.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    row_background(ui, &row, 9.0);
    row.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Whether a [`click_row`] is worth wording and drawing. Out of view only a screen reader reaches
/// it, and a long list of them would cost every frame too much.
pub(super) fn row_shown(ui: &Ui, row: &egui::Response) -> bool {
    ui.is_rect_visible(row.rect) || ui.ctx().has_accesskit_node(row.id)
}

/// Text on one line that is cut off at `width`. Returns where it was drawn.
pub(super) fn text(
    ui: &Ui,
    at: egui::Pos2,
    align: Align2,
    text: &str,
    font: FontId,
    color: Color32,
    width: f32,
) -> Rect {
    spaced(ui, at, align, text, (font, 0.0), color, width)
}

/// [`text`] with this many points between its letters.
pub(super) fn spaced(
    ui: &Ui,
    at: egui::Pos2,
    align: Align2,
    text: &str,
    (font, spacing): (FontId, f32),
    color: Color32,
    width: f32,
) -> Rect {
    let format = egui::TextFormat {
        extra_letter_spacing: spacing,
        ..egui::TextFormat::simple(font, color)
    };
    let mut job = egui::text::LayoutJob::single_section(text.to_owned(), format);
    job.break_on_newline = false;
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    let rect = align.anchor_size(at, galley.size());
    ui.painter().galley(rect.min, galley, color);
    rect
}

/// Text over as many lines as it needs at `width`. A word that is too long is broken.
pub(super) fn wrapped(
    ui: &Ui,
    text: &str,
    size: f32,
    color: Color32,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    let font = crate::desktop_look::font(ui, size);
    ui.painter().layout(text.to_owned(), font, color, width)
}

pub(super) fn bar(ui: &Ui, rect: Rect, fraction: f32, color: Color32) {
    let radius = rect.height() / 2.0;
    ui.painter()
        .rect_filled(rect, radius, Look::of(ui).overlay(0.08));
    let mut fill = rect;
    fill.set_width(rect.width() * fraction.clamp(0.0, 1.0));
    ui.painter().rect_filled(fill, radius, color);
}

/// A small rounded note that starts at `left`. Returns its right edge.
pub(super) fn pill(ui: &Ui, left: egui::Pos2, text: &str, color: Color32, fill: Color32) -> f32 {
    chip(ui, left, text, color, fill, 5.0)
}

/// A pill with a dot, for work that runs now.
pub(super) fn live_chip(ui: &Ui, left: egui::Pos2, text: &str, color: Color32) {
    chip(ui, left, text, color, color.gamma_multiply(0.14), 14.0);
    ui.painter()
        .circle_filled(left + vec2(8.0, 0.0), 2.25, color);
}

/// Everything outside `rect`, in four parts.
fn around(rect: Rect) -> [Rect; 4] {
    let all = Rect::EVERYTHING;
    let beside = Rect::from_x_y_ranges(all.x_range(), rect.y_range());
    [
        all.with_max_y(rect.top()),
        all.with_min_y(rect.bottom()),
        beside.with_max_x(rect.left()),
        beside.with_min_x(rect.right()),
    ]
}

/// The parts of `rect` outside its round corners, one for each row of pixels.
/// Inside a glass panel, its shadow would show through.
fn shadow_beside(ui: &Ui, rect: Rect, corner: u8, shadow: egui::Shadow) {
    let pixel = 1.0 / ui.ctx().pixels_per_point();
    let corners = beside_corners(rect, f32::from(corner), pixel);
    for around in around(rect).into_iter().chain(corners) {
        let painter = ui.painter().with_clip_rect(around);
        painter.add(shadow.as_shape(rect, corner));
    }
}

/// The room between the edge of a [`glass_hint`] and its text.
pub(super) const HINT: egui::Margin = egui::Margin::symmetric(9, 6);

/// Puts glass behind the text of a hint in a frame with only the margin [`HINT`].
pub(super) fn glass_hint<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    glass_hint_with(ui, HINT, 8, 0.58, add)
}

/// The same with this margin, corner and strength.
pub(super) fn glass_hint_with<R>(
    ui: &mut Ui,
    margin: egui::Margin,
    corner: u8,
    strength: f32,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    let back = ui.painter().add(egui::Shape::Noop);
    let result = add(ui);
    let rect = ui.min_rect() + margin;
    let look = Look::of(ui);
    let panel = Palette::workspace(ui).panel;
    let glass = Glass {
        tint: panel.gamma_multiply(strength),
        light: look.overlay(1.0),
        shine: [0.0, 0.0],
        radius: f32::from(corner),
        fade: 1.0,
    };
    let pane = ui.data_mut(|data| {
        let id = egui::Id::unique("glass-hint");
        data.get_temp_mut_or_default::<Pane>(id).clone()
    });
    let glass = pane.paint(ui.ctx(), rect, glass);
    let glass = glass.unwrap_or_else(|| egui::Shape::rect_filled(rect, corner, panel));
    let edge = egui::Stroke::new(1.0, look.line(0.16));
    let edge = egui::epaint::RectShape::stroke(rect, corner, edge, egui::StrokeKind::Inside);
    let back_of = vec![glass, edge.into()];
    ui.painter().set(back, egui::Shape::Vec(back_of));
    let shadow = egui::Shadow {
        offset: [0, 10],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(46),
    };
    shadow_beside(ui, rect, corner, shadow);
    result
}

fn beside_corners(rect: Rect, radius: f32, pixel: f32) -> impl Iterator<Item = Rect> {
    let rows = (radius / pixel).ceil() as u32;
    (0..rows).flat_map(move |row| {
        let edge = row as f32 * pixel;
        let up = (radius - edge - pixel * 0.5).max(0.0);
        let inset = radius - (radius * radius - up * up).sqrt();
        let size = vec2((inset / pixel).round() * pixel, pixel);
        [
            rect.left_top() + vec2(0.0, edge),
            rect.right_top() + vec2(-size.x, edge),
            rect.left_bottom() + vec2(0.0, -edge - pixel),
            rect.right_bottom() + vec2(-size.x, -edge - pixel),
        ]
        .into_iter()
        .filter(move |_| size.x > 0.0)
        .map(move |corner| Rect::from_min_size(corner, size))
    })
}

fn chip(ui: &Ui, left: egui::Pos2, text: &str, color: Color32, fill: Color32, indent: f32) -> f32 {
    let font = desktop_look::font(ui, 9.5);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
    let size = vec2(galley.size().x + indent + 5.0, 15.0);
    let rect = Align2::LEFT_CENTER.anchor_size(left, size);
    ui.painter().rect_filled(rect, 7.5, fill);
    let at = Align2::LEFT_CENTER.anchor_size(left + vec2(indent, 0.0), galley.size());
    ui.painter().galley(at.min, galley, color);
    rect.right()
}

/// A name, a bar, an amount and its share.
pub(super) struct BarRow<'a> {
    pub(super) mark: Mark,
    pub(super) label: &'a str,
    /// A quieter note after the label.
    pub(super) note: &'a str,
    pub(super) fraction: f32,
    pub(super) color: Color32,
    pub(super) value: &'a str,
    pub(super) share: &'a str,
    /// The part of the name for each part of the bar, and the widths of the amount and the share.
    pub(super) columns: [f32; 3],
}

pub(super) const BAR_ROW: f32 = 31.0;
pub(super) const DRAWER_COLUMNS: [f32; 3] = [1.4, 58.0, 44.0];
pub(super) const OVERVIEW_COLUMNS: [f32; 3] = [1.35, 82.0, 44.0];

impl BarRow<'_> {
    pub(super) fn button(
        &self,
        ui: &mut Ui,
        id: impl std::hash::Hash + std::fmt::Debug,
        height: f32,
    ) -> egui::Response {
        let row = click_row(ui, id, height, &self.name());
        self.paint(ui, row.rect.shrink2(INSET), row.id, row.hovered());
        row
    }

    pub(super) fn label(&self, ui: &mut Ui, height: f32) {
        let size = vec2(ui.available_width(), scaled(ui, height));
        let (rect, row) = ui.allocate_exact_size(size, egui::Sense::hover());
        row.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, self.name()));
        self.paint(ui, rect, row.id, false);
    }

    fn name(&self) -> String {
        [self.label, self.note, self.value, self.share]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }

    fn paint(&self, ui: &Ui, rect: Rect, id: egui::Id, lit: bool) {
        let palette = Palette::workspace(ui);
        let columns = Columns::new(rect, self.columns);
        let y = rect.center().y;
        let (left, right) = (columns.name.min, columns.name.max);
        let mark = match self.mark {
            Mark::Swatch(_) => 8.0,
            _ => 13.0,
        };
        self.mark.paint(ui, pos2(left + mark / 2.0, y), mark, lit);
        let start = left + mark + 7.0;
        let font = desktop_look::font(ui, 12.0);
        let note = ui.painter().layout_no_wrap(
            self.note.to_owned(),
            desktop_look::font(ui, 10.5),
            palette.secondary,
        );
        let kept = if self.note.is_empty() {
            0.0
        } else {
            note.size().x + 6.0
        };
        let label = text(
            ui,
            pos2(start, y),
            Align2::LEFT_CENTER,
            self.label,
            font.clone(),
            palette.text,
            right - start - kept,
        );
        let at = Align2::LEFT_CENTER.anchor_size(pos2(label.right() + 6.0, y), note.size());
        ui.painter().galley(at.min, note, palette.secondary);
        let track = Rect::from_x_y_ranges(columns.bar, y - 2.5..=y + 2.5);
        let fraction = motion::bar(ui, id, self.fraction, motion::watched(ui));
        bar(ui, track, fraction, self.color);
        // In a panel, the figures step back behind the names.
        let [value_ink, share_ink] = if self.columns == DRAWER_COLUMNS {
            [0.88, 0.56].map(|strength| palette.text.gamma_multiply(strength))
        } else {
            [palette.text, palette.secondary]
        };
        for (range, value, font, color) in [
            (columns.value, self.value, font, value_ink),
            (
                columns.share,
                self.share,
                desktop_look::font(ui, 11.0),
                share_ink,
            ),
        ] {
            let at = pos2(range.max, y);
            text(
                ui,
                at,
                Align2::RIGHT_CENTER,
                value,
                font,
                color,
                range.span(),
            );
        }
    }
}

struct Columns {
    name: egui::Rangef,
    bar: egui::Rangef,
    value: egui::Rangef,
    share: egui::Rangef,
}

impl Columns {
    fn new(row: Rect, [name, value, share]: [f32; 3]) -> Self {
        const GAP: f32 = 10.0;
        let share = egui::Rangef::new(row.right() - share, row.right());
        let value = egui::Rangef::new(share.min - GAP - value, share.min - GAP);
        let rest = (value.min - row.left() - 2.0 * GAP).max(0.0);
        let bar = egui::Rangef::new(value.min - GAP - rest / (1.0 + name), value.min - GAP);
        Self {
            name: egui::Rangef::new(row.left(), bar.min - GAP),
            bar,
            value,
            share,
        }
    }
}

/// Faint copies of the rows a panel will have. They say nothing, so they are only painted.
pub(super) fn ghost_rows(ui: &mut Ui, count: usize, height: f32, paint: impl Fn(&Ui, Rect, Ghost)) {
    let color = Palette::workspace(ui).secondary;
    for row in 0..count {
        let fade = 1.0 - 0.7 * row as f32 / count as f32;
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), scaled(ui, height)));
        paint(
            ui,
            rect,
            Ghost {
                even: row % 2 == 1,
                color: color.gamma_multiply(0.16 * fade),
            },
        );
    }
}

#[derive(Clone, Copy)]
pub(super) struct Ghost {
    pub(super) even: bool,
    color: Color32,
}

impl Ghost {
    pub(super) fn block(self, ui: &Ui, at: egui::Pos2, align: Align2, size: egui::Vec2) {
        let rect = align.anchor_size(at, size);
        ui.painter()
            .rect_filled(rect, size.y.min(8.0) / 2.0, self.color);
    }
}

pub(super) fn ghost_bar_row(ui: &Ui, rect: Rect, ghost: Ghost) {
    let columns = Columns::new(rect, OVERVIEW_COLUMNS);
    let y = rect.center().y;
    let left = columns.name.min;
    let name = if ghost.even { 68.0 } else { 92.0_f32 };
    let name = name.min(columns.name.span() - 15.0).max(0.0);
    ghost.block(ui, pos2(left, y), Align2::LEFT_CENTER, vec2(8.0, 8.0));
    ghost.block(
        ui,
        pos2(left + 15.0, y),
        Align2::LEFT_CENTER,
        vec2(name, 7.0),
    );
    bar(
        ui,
        Rect::from_x_y_ranges(columns.bar, y - 2.5..=y + 2.5),
        0.0,
        ghost.color,
    );
    for (range, width) in [(columns.value, 34.0), (columns.share, 24.0)] {
        ghost.block(
            ui,
            pos2(range.max, y),
            Align2::RIGHT_CENTER,
            vec2(width, 7.0),
        );
    }
}

/// The two totals of a drawer with up to two smaller figures below. `partial` says that some of
/// the tokens have no price.
pub(super) fn summary(
    ui: &mut Ui,
    tokens: &str,
    cost: &str,
    partial: bool,
    details: &[(Text, Option<String>)],
) {
    let palette = Palette::workspace(ui);
    let language = desktop_locale::language(ui);
    egui::Frame::new()
        .fill(Look::of(ui).overlay(0.048))
        .stroke(egui::Stroke::new(1.0, line(ui)))
        .corner_radius(13)
        .inner_margin(egui::Margin {
            left: 16,
            right: 16,
            top: 13,
            bottom: 14,
        })
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let half = ui.available_width() / 2.0;
            let pair = |ui: &mut Ui, height: f32, cells: &mut dyn FnMut(&mut Ui, usize)| {
                let (_, rect) = ui.allocate_space(vec2(ui.available_width(), scaled(ui, height)));
                for cell in 0..2 {
                    let left = rect.left() + cell as f32 * (half + 20.0);
                    let area = Rect::from_min_max(
                        pos2(left, rect.top()),
                        pos2(rect.left() + half * (cell + 1) as f32, rect.bottom()),
                    );
                    cells(
                        &mut ui.new_child(egui::UiBuilder::new().max_rect(area)),
                        cell,
                    );
                }
                rect
            };
            let totals = [
                (icons::LAYERS, Text::DashboardActivityTokens, tokens),
                (icons::COINS, Text::DashboardActivityCost, cost),
            ];
            let rect = pair(ui, 53.0, &mut |ui, cell| {
                let (icon, label, value) = totals[cell];
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.spacing_mut().interact_size.y = 0.0;
                    let (place, _) = ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::hover());
                    let color = palette.secondary.gamma_multiply(0.85);
                    icons::paint(ui.painter(), icon, place, color);
                    let label = bold(ui, language.text(label)).size(scaled(ui, 12.0));
                    ui.label(label.color(palette.text.gamma_multiply(0.73)));
                });
                ui.add_space(5.0 - ui.spacing().item_spacing.y);
                let size = if value.chars().count() > 10 {
                    18.0
                } else {
                    24.0
                };
                let number = value.find(|c: char| c.is_ascii_digit() || c == '-');
                let (symbol, number) = value.split_at(number.unwrap_or(0));
                let mut job = egui::text::LayoutJob::default();
                let gap = if symbol.is_empty() { 0.0 } else { 2.0 };
                let small = size * 0.73;
                let mut format = egui::TextFormat::simple(bold_font(ui, small), palette.secondary);
                // Keeps the smaller symbol on the baseline of the number.
                let line = small * 1.33 + (size - small) * 0.25;
                format.line_height = Some(scaled(ui, line));
                job.append(symbol, 0.0, format);
                let mut format = egui::TextFormat::simple(bold_font(ui, size), palette.text);
                format.line_height = Some(scaled(ui, size * 1.17));
                format.extra_letter_spacing = scaled(ui, size) * -0.035;
                job.append(number, gap, format);
                ui.add(egui::Label::new(job).truncate());
            });
            ui.painter().vline(
                rect.left() + half,
                rect.shrink2(vec2(0.0, 4.0)).y_range(),
                (1.0, line(ui)),
            );
            let details: Vec<_> = details
                .iter()
                .filter_map(|(label, value)| Some((language.text(*label), value.as_deref()?)))
                .collect();
            if details.is_empty() {
                return;
            }
            ui.add_space(17.0);
            ui.painter()
                .hline(rect.x_range(), ui.cursor().top(), (1.0, line(ui)));
            ui.add_space(10.0);
            pair(ui, 16.0, &mut |ui, cell| {
                if let Some((label, value)) = details.get(cell) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.spacing_mut().interact_size.y = 0.0;
                        ui.label(
                            RichText::new(*label)
                                .size(scaled(ui, 11.5))
                                .color(palette.secondary),
                        );
                        ui.add(
                            egui::Label::new(RichText::new(*value).size(scaled(ui, 11.5)))
                                .truncate(),
                        );
                    });
                }
            });
        });
    if partial {
        partly_priced(ui);
    }
}

/// Tokens and cost in two small cards. `partial` says that some of the tokens have no price.
pub(super) fn totals(ui: &mut Ui, tokens: &str, cost: &str, partial: bool) {
    let look = Look::of(ui);
    let language = desktop_locale::language(ui);
    let area = ui
        .allocate_space(vec2(ui.available_width(), scaled(ui, 55.0)))
        .1;
    let size = vec2((area.width() - 10.0) / 2.0, area.height());
    for (left, label, value) in [
        (area.left(), Text::DashboardActivityTokens, tokens),
        (area.right() - size.x, Text::DashboardActivityCost, cost),
    ] {
        let card = Rect::from_min_size(pos2(left, area.top()), size);
        let (fill, line) = (look.overlay(0.035), (1.0, line(ui)));
        let inside = egui::StrokeKind::Inside;
        ui.painter().rect(card, 9, fill, line, inside);
        let inner = egui::UiBuilder::new().max_rect(card.shrink2(vec2(11.0, 9.0)));
        let mut ui = ui.new_child(inner);
        ui.spacing_mut().item_spacing.y = 3.0;
        let label = RichText::new(language.text(label).to_uppercase()).size(scaled(&ui, 10.0));
        ui.label(label.color(look.muted));
        ui.add(egui::Label::new(bold(&ui, value).font(heavy_font(&ui, 15.0))).truncate());
    }
    if partial {
        partly_priced(ui);
    }
}

fn partly_priced(ui: &mut Ui) {
    ui.add_space(8.0);
    let note = RichText::new(desktop_locale::text(ui, Text::DashboardActivityPartial));
    ui.label(
        note.size(scaled(ui, 11.0))
            .color(Palette::workspace(ui).secondary),
    );
}

/// Starts a part of the drawer below a line.
pub(super) fn section(ui: &mut Ui, title: &str, controls: impl FnOnce(&mut Ui)) {
    ui.add_space(16.0);
    ui.painter()
        .hline(ui.max_rect().x_range(), ui.cursor().top(), (1.0, line(ui)));
    ui.add_space(16.0);
    heading(ui, title, controls);
}

pub(super) fn heading(ui: &mut Ui, title: &str, controls: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.label(bold(ui, title).size(scaled(ui, 12.0)));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), controls);
    });
    ui.add_space(8.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_have_the_logo_of_their_company_or_a_color() {
        for (model, vendor) in [("glm-5", "zai"), ("gemini-3-pro-preview", "gemini")] {
            let mark = Mark::model(model, Color32::RED);
            let Mark::Logo(marks::Mark::Vendor(shown)) = mark else {
                panic!("{model}");
            };
            assert_eq!(shown, Some(vendor));
        }
        let unknown = Mark::model("example-lab-1", Color32::RED);
        assert!(matches!(unknown, Mark::Swatch(Color32::RED)));
    }

    #[test]
    fn the_shadow_reaches_the_round_corners_and_stays_out_of_the_panel() {
        let rect = Rect::from_min_size(pos2(10.0, 20.0), vec2(100.0, 60.0));
        for pixel in [1.0, 0.5] {
            let parts: Vec<_> = beside_corners(rect, 14.0, pixel).collect();
            assert!(parts.iter().all(|part| rect.contains_rect(*part)));
            let covers = |x, y| parts.iter().any(|part| part.contains(pos2(x, y)));
            for x in [10.2, 109.8] {
                assert!(covers(x, 20.2) && covers(x, 79.8));
                assert!(!covers(x, 50.0));
            }
            // Inside the curve.
            assert!(!covers(15.0, 25.0) && !covers(105.0, 75.0));
            // What a square leaves outside a circle.
            let area: f32 = parts.iter().map(|part| part.area()).sum();
            let expected = (4.0 - std::f32::consts::PI) * 14.0 * 14.0;
            assert!((area - expected).abs() < 14.0, "{area} {expected}");
        }
    }

    #[test]
    fn any_contents_can_grow_take_the_focus_and_answer() {
        let ctx = egui::Context::default();
        let mut drawer = Drawer::default();
        let mut text = "19.99".to_owned();
        let field = egui::Id::unique("price");
        let mut draw = |rows: usize, first: bool, close: bool, outside: Option<bool>| {
            let form = outside == Some(true);
            let mut events = Vec::new();
            for pressed in [true, false].into_iter().filter(|_| outside.is_some()) {
                events.push(egui::Event::PointerMoved(pos2(20.0, 300.0)));
                events.push(egui::Event::PointerButton {
                    pos: pos2(20.0, 300.0),
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                });
            }
            let input = egui::RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(700.0, 600.0))),
                ..Default::default()
            };
            let mut shown = None;
            let mut output = ctx.run_ui(input, |ui| {
                let opener = ui.button("Edit").id;
                if first {
                    drawer.open(opener);
                }
                let head = Head {
                    mark: None,
                    title: "Example plan",
                    subtitle: "",
                    tall: false,
                    form,
                    sheet: form,
                    below: false,
                };
                let result = drawer.show(ui, head, |ui| {
                    let edit = ui.add(egui::TextEdit::singleline(&mut text).id(field));
                    if first {
                        edit.request_focus();
                    }
                    if close {
                        ui.close();
                    }
                    ui.allocate_space(vec2(10.0, rows as f32 * 20.0));
                    let last = ui.label("Last row").rect;
                    ui.clip_rect().contains_rect(last)
                });
                shown = Some(result);
            });
            output.textures_delta.clear();
            let shown = shown.unwrap();
            (
                shown.contents,
                shown.closed,
                ctx.memory(|memory| memory.focused()),
            )
        };
        draw(1, true, false, None);
        assert_eq!(draw(1, false, false, None), (true, false, Some(field)));
        draw(15, false, false, None);
        assert!(
            draw(15, false, false, None).0,
            "longer contents stay cut off"
        );
        assert!(draw(1, false, true, None).1);
        assert!(draw(1, false, false, Some(false)).1);
        assert!(
            !draw(1, false, false, Some(true)).1,
            "a click outside closed a form"
        );
    }

    #[test]
    fn only_a_drawer_closed_without_the_mouse_gives_the_focus_back() {
        let pointer = |pressed| egui::Event::PointerButton {
            pos: pos2(40.0, 500.0),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let escape = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        for (events, returns) in [
            (vec![vec![pointer(true)], vec![pointer(false)]], false),
            (vec![vec![escape]], true),
        ] {
            let ctx = egui::Context::default();
            let mut drawer = Drawer::default();
            let mut open = true;
            let mut opener = None;
            let frames = [vec![], vec![egui::Event::PointerMoved(pos2(40.0, 500.0))]];
            let rest = [vec![], vec![], vec![]];
            for events in frames.into_iter().chain(events).chain(rest) {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(700.0, 600.0))),
                    events,
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| {
                    let button = ui.button("Edit").id;
                    if opener.replace(button).is_none() {
                        drawer.open(button);
                    }
                    if open {
                        let head = Head {
                            mark: None,
                            title: "Example plan",
                            subtitle: "",
                            tall: false,
                            form: false,
                            sheet: false,
                            below: false,
                        };
                        open = !drawer.show(ui, head, |_| ()).closed;
                    } else {
                        drawer.rest(ui);
                    }
                });
                output.textures_delta.clear();
            }
            assert!(!open);
            let focused = ctx.memory(|memory| memory.focused());
            assert_eq!(focused == opener, returns, "{focused:?}");
        }
    }
}
