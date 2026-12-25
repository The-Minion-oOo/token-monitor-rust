use super::{
    Action, BenchmarkEvent, Pane, Period, Text, WindowContent, dashboard_dates,
    dashboard_display_mode, desktop_locale, emit_benchmark,
};
use crate::desktop_look::{Look, icons, paint, rows};
use eframe::egui::{self, Align, Layout, Rect, RichText, Ui, pos2, vec2};
use serde::Serialize;

const ROW_HEIGHT: f32 = 32.0;
const LABEL: f32 = 11.0;
const BUTTON_SIZE: f32 = 26.0;
const ACTION_GAP: f32 = 6.0;
const ACTIONS_WIDTH: f32 = 4.0 * BUTTON_SIZE + 3.0 * ACTION_GAP;
const GROUP_GAP: f32 = 10.0;
const STRIP_GAP: f32 = 2.0;
const STRIP_INSET: f32 = 3.0;
const BRAND_SIZE: f32 = 14.0;
const MIN_DATE_SLOT: f32 = 46.0;
const PLUGIN_TAB_MAX: f32 = 150.0;
const MORE_WIDTH: f32 = 28.0;

struct Tab<'a> {
    value: Pane,
    label: &'a str,
    width: f32,
}

struct Header {
    brand: Rect,
    dates: Rect,
    panes: Rect,
    actions: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub(in crate::windows) struct LayoutEvidence {
    viewport: [f32; 2],
    pixels_per_point: f32,
    brand: [f32; 4],
    dates: [f32; 4],
    panes: [f32; 4],
    settings: [f32; 4],
    dates_visible: bool,
    ranges: usize,
}

/// Which plugin tabs fit in `room`. The selected one gets its place first, and the rest go into
/// a menu whose button takes `more`.
fn fitting(widths: &[f32], selected: Option<usize>, room: f32, more: f32) -> Vec<bool> {
    let mut left = room;
    if widths.iter().sum::<f32>() > room {
        left -= more;
    }
    let selected = selected.filter(|&index| widths[index] <= left);
    left -= selected.map_or(0.0, |index| widths[index]);
    let tabs = widths.iter().enumerate();
    tabs.map(|(index, &width)| {
        let fits = selected == Some(index) || width <= left;
        if fits && selected != Some(index) {
            left -= width;
        }
        fits
    })
    .collect()
}

impl Header {
    /// The left and right edge of the header, and the room between the brand and the actions.
    fn edges(viewport: Rect, brand_width: f32) -> (f32, f32, f32) {
        let gutter = (22.0 + (viewport.width() - 1380.0).max(0.0) * 0.5)
            .min((viewport.width() - ACTIONS_WIDTH).max(0.0) * 0.5);
        let left = viewport.left() + gutter;
        let right = viewport.right() - gutter;
        let center = right - left - brand_width - ACTIONS_WIDTH - 2.0 * GROUP_GAP;
        (left, right, center.max(0.0))
    }

    fn arrange(
        viewport: Rect,
        top: f32,
        brand_width: f32,
        dates_width: f32,
        panes_width: f32,
    ) -> Self {
        let (left, right, max_center) = Self::edges(viewport, brand_width);
        let min_dates = dates_width.min(MIN_DATE_SLOT).min(max_center / 3.0);
        let reserve = if min_dates > 0.0 {
            min_dates + GROUP_GAP
        } else {
            0.0
        };
        let panes_width = panes_width.min((max_center - reserve).max(0.0));
        let dates_width = dates_width.min((max_center - panes_width - GROUP_GAP).max(0.0));
        let gap = if dates_width > 0.0 { GROUP_GAP } else { 0.0 };
        let center_width = dates_width + gap + panes_width;
        let last_center = right - ACTIONS_WIDTH - GROUP_GAP - center_width;
        let first_center = (left + brand_width + GROUP_GAP).min(last_center);
        let start = (viewport.center().x - center_width * 0.5).clamp(first_center, last_center);
        let row = |x, width| Rect::from_min_size(pos2(x, top), vec2(width, ROW_HEIGHT));
        Self {
            brand: row(left, (start - left - GROUP_GAP).max(0.0)),
            dates: row(start, dates_width),
            panes: row(start + dates_width + gap, panes_width),
            actions: row(right - ACTIONS_WIDTH, ACTIONS_WIDTH),
        }
    }
}

pub(super) fn draw(
    ui: &mut Ui,
    content: &mut WindowContent,
    pane: &mut Pane,
    period: &mut Period,
    send: &impl Fn(Action),
    benchmark: bool,
) -> bool {
    let rendered_pane = *pane;
    let language = desktop_locale::language(ui);
    let tab = |value, label| Tab {
        value,
        label,
        width: rows::segment_width(ui, LABEL, label) + 4.0,
    };
    let mut tabs = vec![
        tab(Pane::Overview, language.text(Text::Overview)),
        tab(Pane::Trends, language.text(Text::Trends)),
        tab(Pane::Subscriptions, language.text(Text::Subscriptions)),
        tab(Pane::Recap, language.phrase("Recap")),
    ];
    let pages = content.pages.iter();
    let pages = pages.map(|&page| tab(Pane::Plugin(page), language.phrase(page.title())));
    let pages: Vec<_> = pages.collect();
    let date_widths: [f32; dashboard_dates::ORDER.len()] = std::array::from_fn(|index| {
        content.range_buttons.get(index).map_or(0.0, |&range| {
            rows::segment_width(ui, LABEL, dashboard_dates::label(range, language)).max(30.0)
        })
    });
    let date_sizes = date_widths.iter().sum::<f32>();
    let date_width = if date_sizes > 0.0 {
        date_sizes
            + content.range_buttons.len().saturating_sub(1) as f32 * STRIP_GAP
            + 2.0 * STRIP_INSET
    } else {
        0.0
    };
    let (_, row) = ui.allocate_space(vec2(ui.available_width(), ROW_HEIGHT));
    let device_label = (rendered_pane != Pane::Subscriptions)
        .then(|| content.devices.label(language))
        .flatten();
    let device_font = egui::TextStyle::Body.resolve(ui.style());
    let device_width = device_label.map_or(0.0, |label| {
        let text = egui::WidgetText::from(RichText::new(label).font(device_font.clone()))
            .into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Body,
            );
        (text.size().x + 2.0 * ui.spacing().button_padding.x + 2.0)
            .ceil()
            .clamp(60.0, 240.0)
            .min((ui.available_width() - 350.0).max(60.0))
    });
    let brand_width = BRAND_SIZE
        + if device_width > 0.0 {
            GROUP_GAP + device_width
        } else {
            0.0
        };
    let viewport = ui.ctx().viewport_rect();
    let mut hidden = Vec::new();
    if !pages.is_empty() {
        // The date strip scrolls, so it keeps at most half of the room.
        let (_, _, room) = Header::edges(viewport, brand_width);
        let room = room - date_width.min(room / 2.0) - GROUP_GAP;
        let built_in: f32 = tabs.iter().map(|tab| tab.width + STRIP_GAP).sum();
        let room = room - built_in - 2.0 * STRIP_INSET;
        let widths: Vec<_> = pages
            .iter()
            .map(|tab| tab.width.min(PLUGIN_TAB_MAX) + STRIP_GAP)
            .collect();
        let selected = pages.iter().position(|tab| tab.value == *pane);
        let fits = fitting(&widths, selected, room, MORE_WIDTH + STRIP_GAP);
        for (mut tab, fits) in pages.into_iter().zip(fits) {
            tab.width = tab.width.min(PLUGIN_TAB_MAX);
            if fits { &mut tabs } else { &mut hidden }.push(tab);
        }
    }
    let more_width = if hidden.is_empty() {
        0.0
    } else {
        MORE_WIDTH + STRIP_GAP
    };
    let fixed_width = (tabs.len() - 1) as f32 * STRIP_GAP + 2.0 * STRIP_INSET + more_width;
    let pane_width = tabs.iter().map(|tab| tab.width).sum::<f32>() + fixed_width;
    let bounds = Header::arrange(viewport, row.top(), brand_width, date_width, pane_width);
    let mut left = scope(ui, "brand", bounds.brand);
    left.spacing_mut().item_spacing.x = GROUP_GAP;
    let (mark, response) =
        left.allocate_exact_size(vec2(BRAND_SIZE, BRAND_SIZE), egui::Sense::hover());
    let sigma = [
        (11.5, 1.0),
        (2.5, 1.0),
        (7.1, 7.0),
        (2.5, 13.0),
        (11.5, 13.0),
    ]
    .map(|(x, y)| mark.min + vec2(x, y));
    left.painter().add(egui::Shape::line(
        sigma.to_vec(),
        egui::Stroke::new(1.8, left.visuals().text_color()),
    ));
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Image, true, language.text(Text::Dashboard))
    });
    let (device, choice, device_menu_open) = if device_width > 0.0 {
        content
            .devices
            .draw(&mut left, device_width, *period, device_font)
    } else {
        (Rect::ZERO, None, false)
    };
    if let Some(choice) = choice
        && content.devices.select(choice)
    {
        content.clear_scope();
    }

    let date_bounds = bounds.dates.shrink2(vec2(0.0, 0.5));
    let dates_visible = rendered_pane.dated() && date_bounds.width() > 0.0;
    if dates_visible {
        rows::segment_strip(ui, date_bounds);
        let mut ranges = scope(ui, "ranges", date_bounds.shrink(STRIP_INSET));
        egui::ScrollArea::horizontal()
            .id_salt("dashboard-range-strip")
            .min_scrolled_width(0.0)
            .auto_shrink([false, true])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(&mut ranges, |ui| {
                // A row starts at this height, so shorter would push the buttons down.
                ui.spacing_mut().interact_size.y = date_bounds.height() - 2.0 * STRIP_INSET;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = STRIP_GAP;
                    for (&value, width) in content.range_buttons.iter().zip(date_widths) {
                        let label = dashboard_dates::label(value, language);
                        let selected = *period == value;
                        let response = rows::segment_button(ui, LABEL, label, selected, width);
                        if response.gained_focus() {
                            response.scroll_to_me(None);
                        }
                        if response.clicked() {
                            *period = value;
                        }
                    }
                });
            });
    }
    rows::segment_strip(ui, bounds.panes);
    let mut navigation = scope(ui, "panes", bounds.panes.shrink2(vec2(STRIP_INSET, 0.0)));
    navigation.spacing_mut().item_spacing.x = STRIP_GAP;
    let scale = ((bounds.panes.width() - fixed_width) / (pane_width - fixed_width)).clamp(0.0, 1.0);
    for tab in tabs {
        let width = tab.width * scale;
        let selected = *pane == tab.value;
        if rows::segment_button(&mut navigation, LABEL, tab.label, selected, width).clicked() {
            *pane = tab.value;
        }
    }
    if !hidden.is_empty() {
        more_tabs(&mut navigation, pane, &hidden);
    }
    let mut actions = scope(ui, "actions", bounds.actions);
    actions.spacing_mut().item_spacing.x = ACTION_GAP;
    let refresh = icon(
        &mut actions,
        Icon::Refresh,
        language.text(Text::RefreshUsage),
    );
    let settings = content.draw_settings(&mut actions, send, benchmark);
    if icon(
        &mut actions,
        Icon::Minimize,
        language.text(Text::DashboardMinimizeWindow),
    ) {
        send(Action::MinimizeDashboardWindow);
    }
    if icon(
        &mut actions,
        Icon::Close,
        language.text(Text::DashboardCloseWindow),
    ) {
        send(Action::CloseDashboardWindow);
    }
    let ctx = ui.ctx();
    let caption = if content.settings_popup.is_open() || device_menu_open {
        None
    } else {
        ctx.input(|input| input.viewport().native_pixels_per_point)
            .map(|native_scale| {
                dashboard_display_mode::Caption::new(
                    viewport,
                    row.bottom() + row.top() - viewport.top(),
                    [bounds.dates.union(bounds.panes), bounds.actions, device],
                    ctx.pixels_per_point(),
                    (native_scale * 96.0).round() as u32,
                )
            })
    };
    if content.caption != caption {
        content.caption = caption;
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
    if benchmark {
        let rect = |bounds: Rect| [bounds.left(), bounds.top(), bounds.width(), bounds.height()];
        let layout = LayoutEvidence {
            viewport: [viewport.width(), viewport.height()],
            pixels_per_point: ui.ctx().pixels_per_point(),
            brand: rect(mark),
            dates: rect(date_bounds),
            panes: rect(bounds.panes),
            settings: rect(settings),
            dates_visible,
            ranges: content.range_buttons.len(),
        };
        if content.reported_header != Some((rendered_pane, layout)) {
            content.reported_header = Some((rendered_pane, layout));
            emit_benchmark(BenchmarkEvent::DashboardHeaderLayout {
                pane: rendered_pane,
                layout,
            });
        }
    }
    refresh
}

fn scope(ui: &mut Ui, label: &'static str, bounds: Rect) -> Ui {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .scope_id(ui.make_persistent_id(("dashboard-header", label)))
            .max_rect(bounds)
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.set_clip_rect(child.clip_rect().intersect(bounds));
    child
}

/// The button at the end of the tabs with a menu of those that don't fit.
fn more_tabs(ui: &mut Ui, pane: &mut Pane, hidden: &[Tab<'_>]) {
    let selected = hidden.iter().any(|tab| tab.value == *pane);
    let button = rows::segment_button(ui, LABEL, "", selected, MORE_WIDTH);
    let label = desktop_locale::phrase(ui, "More options");
    let role = egui::Role::Button;
    button.widget_info(|| egui::WidgetInfo::selected(role, true, selected, label));
    let look = Look::of(ui);
    let mark = Rect::from_center_size(button.rect.center(), vec2(12.0, 12.0));
    paint(ui.painter(), icons::MORE, mark, look.text);
    egui::Popup::menu(&button).show(|ui| {
        for tab in hidden {
            let color = if tab.value == *pane {
                look.accent
            } else {
                look.text
            };
            if ui.button(RichText::new(tab.label).color(color)).clicked() {
                *pane = tab.value;
            }
        }
    });
}

enum Icon {
    Refresh,
    Minimize,
    Close,
}

/// Draws the square of a button in the header and returns the color of its icon.
pub(super) fn action_background(ui: &Ui, button: &egui::Response) -> egui::Color32 {
    let look = Look::of(ui);
    let (shade, line) = if button.hovered() || button.has_focus() {
        (0.12, look.line(0.14))
    } else {
        (0.055, egui::Color32::TRANSPARENT)
    };
    let line = if button.has_focus() {
        look.accent
    } else {
        line
    };
    ui.painter().rect(
        button.rect,
        7,
        look.overlay(shade),
        (1.0, line),
        egui::StrokeKind::Inside,
    );
    look.text
}

fn icon(ui: &mut Ui, icon: Icon, title: &str) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(vec2(BUTTON_SIZE, BUTTON_SIZE), egui::Sense::click());
    let color = action_background(ui, &response);
    let painter = ui.painter();
    let center = rect.center();
    let stroke = egui::Stroke::new(1.1, color);
    match icon {
        Icon::Refresh => {
            let end = -0.9;
            let arc: Vec<_> = (0..=16)
                .map(|step| {
                    center + egui::Vec2::angled(end - 4.9 * (1.0 - step as f32 / 16.0)) * 5.0
                })
                .collect();
            let tip = center + egui::Vec2::angled(end) * 5.0;
            painter.add(egui::Shape::line(arc, stroke));
            painter.add(egui::Shape::line(
                vec![tip + vec2(-2.7, 0.4), tip, tip + vec2(-0.2, -2.8)],
                stroke,
            ));
        }
        Icon::Minimize => {
            painter.line_segment([center - vec2(3.5, 0.0), center + vec2(3.5, 0.0)], stroke);
        }
        Icon::Close => {
            for y in [-3.2, 3.2] {
                let diagonal = vec2(3.2, y);
                painter.line_segment([center - diagonal, center + diagonal], stroke);
            }
        }
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), title));
    response.on_hover_text(title).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_keeps_actions_fixed_and_clips_only_the_date_strip_at_compact_widths() {
        for (width, gear_x) in [(760.0, 648.0), (1120.0, 1008.0), (1440.0, 1298.0)] {
            let viewport = Rect::from_min_size(pos2(0.0, 0.0), vec2(width, 760.0));
            let bounds = Header::arrange(viewport, 9.0, 116.0, 490.0, 190.0);
            assert_eq!(bounds.actions.left() + BUTTON_SIZE + ACTION_GAP, gear_x);
            assert_eq!(bounds.panes.width(), 190.0);
            assert!(bounds.brand.right() <= bounds.dates.left());
            assert!(bounds.panes.right() <= bounds.actions.left());
            assert_eq!(bounds.dates.width() == 490.0, width >= 1120.0);
        }
        let viewport = Rect::from_min_size(pos2(0.0, 0.0), vec2(450.0, 400.0));
        let bounds = Header::arrange(viewport, 9.0, BRAND_SIZE, 490.0, 233.0);
        assert_eq!(bounds.dates.width(), MIN_DATE_SLOT);
        assert!(bounds.panes.width() < 233.0);
        assert!(bounds.panes.right() + GROUP_GAP <= bounds.actions.left());
    }

    #[test]
    fn plugin_tabs_that_do_not_fit_move_into_the_menu_after_the_selected_one_has_its_place() {
        let widths = [100.0, 60.0, 80.0];
        assert_eq!(fitting(&widths, None, 240.0, 30.0), [true, true, true]);
        assert_eq!(fitting(&widths, None, 239.0, 30.0), [true, true, false]);
        assert_eq!(fitting(&widths, Some(2), 239.0, 30.0), [true, false, true]);
        assert_eq!(fitting(&widths, Some(0), 100.0, 30.0), [false, true, false]);
        assert_eq!(fitting(&widths, None, -20.0, 30.0), [false; 3]);
    }

    #[test]
    fn a_plugin_tab_appears_with_its_plugin_and_ends_in_the_overview() {
        use crate::desktop_plugins::DashboardPage;
        use std::collections::BTreeSet;
        let ctx = egui::Context::default();
        crate::desktop_look::install(&ctx, None, &[]);
        crate::desktop_look::install_sans(&ctx);
        let labels = |content: &mut WindowContent, width: f32| {
            ctx.enable_accesskit();
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(width, 500.0))),
                ..Default::default()
            };
            let mut pane = content.pane;
            let mut period = content.period;
            let mut output = ctx.run_ui(input, |ui| {
                draw(ui, content, &mut pane, &mut period, &|_| (), false);
            });
            output.textures_delta.clear();
            let tree = output.platform_output.accesskit_update.unwrap();
            let labels = tree.nodes.iter();
            labels
                .filter_map(|(_, node)| node.label().map(str::to_owned))
                .collect::<BTreeSet<_>>()
        };
        let preferences = super::super::Preferences::default();
        let mut content = WindowContent::new(preferences, Period::Today, vec![Period::Today]);
        assert!(!labels(&mut content, 1180.0).contains("Model Intelligence"));
        content.pages = vec![DashboardPage::ModelIntelligence];
        let wide = labels(&mut content, 1180.0);
        assert!(wide.contains("Model Intelligence") && !wide.contains("More options"));
        let narrow = labels(&mut content, 420.0);
        assert!(!narrow.contains("Model Intelligence") && narrow.contains("More options"));
        content.pages.clear();
        assert!(!labels(&mut content, 420.0).contains("More options"));
    }
}
