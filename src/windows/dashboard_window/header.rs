use super::{
    Action, BenchmarkEvent, Pane, Period, Text, WindowContent, dashboard_dates,
    dashboard_display_mode, desktop_locale, emit_benchmark,
};
use eframe::egui::{self, Align, FontId, Layout, Rect, RichText, Ui, pos2, vec2};
use serde::Serialize;

const ROW_HEIGHT: f32 = 32.0;
const BUTTON_SIZE: f32 = 26.0;
const ACTION_GAP: f32 = 6.0;
const ACTIONS_WIDTH: f32 = 4.0 * BUTTON_SIZE + 3.0 * ACTION_GAP;
const GROUP_GAP: f32 = 10.0;
const STRIP_GAP: f32 = 2.0;
const STRIP_INSET: f32 = 3.0;
const BRAND_SIZE: f32 = 14.0;
const MIN_DATE_SLOT: f32 = 46.0;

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

impl Header {
    fn arrange(
        viewport: Rect,
        top: f32,
        brand_width: f32,
        dates_width: f32,
        panes_width: f32,
    ) -> Self {
        let gutter = (22.0 + (viewport.width() - 1380.0).max(0.0) * 0.5)
            .min((viewport.width() - ACTIONS_WIDTH).max(0.0) * 0.5);
        let left = viewport.left() + gutter;
        let right = viewport.right() - gutter;
        let max_center = (right - left - brand_width - ACTIONS_WIDTH - 2.0 * GROUP_GAP).max(0.0);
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
    let tabs = [
        (Pane::Overview, language.text(Text::Overview)),
        (Pane::Trends, language.text(Text::Trends)),
        (Pane::Subscriptions, language.text(Text::Subscriptions)),
    ];
    let label_font = FontId::proportional(11.0);
    let measure = |ui: &Ui, text: &str, padding| {
        ui.fonts_mut(|fonts| {
            fonts
                .layout_no_wrap(text.to_owned(), label_font.clone(), egui::Color32::WHITE)
                .size()
                .x
        }) + padding
    };
    let date_widths: [f32; dashboard_dates::ORDER.len()] = std::array::from_fn(|index| {
        content.range_buttons.get(index).map_or(0.0, |&range| {
            let label = dashboard_dates::label(range, language);
            let letter_spacing = label.chars().count().saturating_sub(1) as f32 * 0.22;
            measure(ui, label, 22.0 + letter_spacing).max(30.0)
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
    let pane_sizes = tabs.map(|(_, label)| measure(ui, label, 26.0));
    let total_tab_gaps = (tabs.len() - 1) as f32 * STRIP_GAP + 2.0 * STRIP_INSET;
    let pane_width = pane_sizes.iter().sum::<f32>() + total_tab_gaps;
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
    let bounds = Header::arrange(
        ui.ctx().viewport_rect(),
        row.top(),
        BRAND_SIZE
            + if device_width > 0.0 {
                GROUP_GAP + device_width
            } else {
                0.0
            },
        date_width,
        pane_width,
    );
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
    let dates_visible = rendered_pane != Pane::Subscriptions && date_bounds.width() > 0.0;
    if dates_visible {
        paint_strip(ui, date_bounds);
        let mut ranges = scope(ui, "ranges", date_bounds.shrink2(vec2(STRIP_INSET, 0.0)));
        egui::ScrollArea::horizontal()
            .id_salt("dashboard-range-strip")
            .min_scrolled_width(0.0)
            .auto_shrink([false, true])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(&mut ranges, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = STRIP_GAP;
                    for (&value, width) in content.range_buttons.iter().zip(date_widths) {
                        let response = ui.add_sized(
                            [width, BUTTON_SIZE - 1.0],
                            egui::Button::selectable(
                                *period == value,
                                RichText::new(dashboard_dates::label(value, language))
                                    .font(label_font.clone()),
                            )
                            .frame_when_inactive(false),
                        );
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
    paint_strip(ui, bounds.panes);
    let mut navigation = scope(ui, "panes", bounds.panes.shrink2(vec2(STRIP_INSET, 0.0)));
    navigation.spacing_mut().item_spacing.x = STRIP_GAP;
    let scale =
        ((bounds.panes.width() - total_tab_gaps) / (pane_width - total_tab_gaps)).clamp(0.0, 1.0);
    for ((value, title), size) in tabs.into_iter().zip(pane_sizes) {
        let width = size * scale;
        let selected = navigation
            .allocate_ui_with_layout(
                vec2(width, BUTTON_SIZE),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.add_sized(
                        [width, BUTTON_SIZE],
                        egui::Button::selectable(
                            *pane == value,
                            RichText::new(title).font(label_font.clone()),
                        )
                        .truncate()
                        .frame_when_inactive(false),
                    )
                    .accessible_name(title)
                    .clicked()
                },
            )
            .inner;
        if selected {
            *pane = value;
        }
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
    let viewport = ctx.viewport_rect();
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

fn paint_strip(ui: &Ui, rect: Rect) {
    let color = ui.visuals().text_color();
    ui.painter().rect(
        rect,
        9,
        color.gamma_multiply(0.045),
        egui::Stroke::new(1.0, color.gamma_multiply(0.085)),
        egui::StrokeKind::Inside,
    );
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

enum Icon {
    Refresh,
    Minimize,
    Close,
}

fn icon(ui: &mut Ui, icon: Icon, title: &str) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(vec2(BUTTON_SIZE, BUTTON_SIZE), egui::Sense::click());
    let style = ui.style().interact(&response);
    let painter = ui.painter();
    if response.hovered() || response.has_focus() {
        painter.rect(
            rect,
            7,
            style.bg_fill,
            style.bg_stroke,
            egui::StrokeKind::Inside,
        );
    }
    let center = rect.center();
    let stroke = egui::Stroke::new(1.1, style.fg_stroke.color);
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
            painter.line_segment([center - vec2(4.5, 0.0), center + vec2(4.5, 0.0)], stroke);
        }
        Icon::Close => {
            for y in [-4.2, 4.2] {
                let diagonal = vec2(4.2, y);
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
}
