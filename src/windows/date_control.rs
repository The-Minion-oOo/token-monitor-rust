//! The date tabs every view shares.

use super::footer::{menu_frame, menu_item, shaded};
use super::{Period, motion};
use crate::desktop_locale::{self, Language, Text};
use crate::desktop_look::{Look, pointer_last, rows::text_width};
use eframe::egui::{self, Key, Modifiers, Popup, RichText, SetOpenCommand, Ui};

const HEIGHT: f32 = 22.0;
const GAP: f32 = 2.0;
/// The bar's padding and border on each side.
const EDGE: f32 = 4.0;

pub(super) fn label(period: Period, language: Language) -> String {
    match period {
        Period::Today => language.text(Text::Day).to_uppercase(),
        Period::Month => language.text(Text::Month).to_uppercase(),
        Period::AllTime => language.text(Text::Total).to_uppercase(),
        Period::Yesterday => language.text(Text::DashboardRangeYesterday).into(),
        Period::Week => language.text(Text::DashboardRangeWeek).into(),
        Period::Last7 => "7D".into(),
        Period::Last30 => "30D".into(),
    }
}

/// Tabs of one width in a rounded bar.
pub(super) struct TabBar<T> {
    /// What each tab chooses, what it says and what it means.
    tabs: Vec<(T, String, String)>,
}

impl<T: Copy + PartialEq> TabBar<T> {
    pub(super) fn new(tabs: impl IntoIterator<Item = (T, String, String)>) -> Self {
        Self {
            tabs: tabs.into_iter().collect(),
        }
    }

    /// Every tab is as wide as the widest one needs.
    fn tab_width(&self, ui: &Ui) -> f32 {
        use egui::emath::GuiRounding;
        let count = self.tabs.len() as f32;
        let even = ((count * 44.0).max(148.0) - 2.0 * EDGE - (count - 1.0) * GAP) / count;
        let even = even.floor_ui();
        let padding = 2.0 * ui.spacing().button_padding.x;
        let widest = |width: f32, (_, label, _): &(T, String, String)| {
            width.max(galley(ui, label).size().x + padding)
        };
        self.tabs.iter().fold(even, widest)
    }

    pub(super) fn width(&self, ui: &Ui) -> f32 {
        let count = self.tabs.len() as f32;
        (count * self.tab_width(ui) + (count - 1.0) * GAP + 2.0 * EDGE).ceil()
    }

    /// Draws the tabs, then what belongs to them.
    pub(super) fn show<R>(
        &self,
        ui: &mut Ui,
        selected: &mut T,
        add: impl FnOnce(&mut Ui, &[egui::Response]) -> R,
    ) -> R {
        let look = Look::of(ui);
        let width = self.tab_width(ui);
        egui::Frame::new()
            .fill(look.overlay(0.026))
            .stroke(egui::Stroke::new(1.0, look.line(0.09)))
            .corner_radius(10)
            .inner_margin(3)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::splat(GAP);
                let visuals = ui.visuals_mut();
                visuals.selection.bg_fill = egui::Color32::TRANSPARENT;
                visuals.selection.stroke.color = look.accent;
                // The theme's own text color would win over the muted tabs.
                visuals.override_text_color = None;
                visuals.widgets.inactive.fg_stroke.color = look.muted;
                ui.horizontal_wrapped(|ui| {
                    let tabs = self.tabs_ui(ui, width, selected);
                    add(ui, &tabs)
                })
                .inner
            })
            .inner
    }

    fn tabs_ui(&self, ui: &mut Ui, width: f32, selected: &mut T) -> Vec<egui::Response> {
        let previous = *selected;
        // Javis blurs what lies behind each tab, which draws the surface a second time.
        let behind = ui.painter().add(egui::Shape::Noop);
        let marker = ui.painter().add(egui::Shape::Noop);
        let active = ui.visuals().widgets.active;
        let tabs: Vec<_> = self
            .tabs
            .iter()
            .map(|(value, label, title)| {
                let chosen = *value == previous;
                let tab = egui::Button::selectable(chosen, "").min_size(egui::vec2(width, HEIGHT));
                // egui outlines a focused button by itself.
                let clicked = pointer_last(ui.ctx());
                let plain = ui.visuals().widgets.inactive;
                let widgets = &mut ui.visuals_mut().widgets;
                widgets.active = if clicked { plain } else { active };
                let tab = ui.add(tab).on_hover_text(title);
                let enabled = ui.is_enabled();
                tab.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::Button, enabled, chosen, label)
                });
                // The button would center the line, which leaves capitals above the middle.
                let color = ui.style().interact_selectable(&tab, chosen).text_color();
                let text = galley(ui, label);
                let at = tab.rect.center() - text.rect.center().to_vec2();
                let at = egui::pos2(at.x, tab.rect.center().y - capital_middle(ui));
                ui.painter().galley(at, text, color);
                if tab.clicked() {
                    *selected = *value;
                    tab.request_focus();
                }
                tab
            })
            .collect();
        let look = Look::of(ui);
        let surface =
            |tab: &egui::Response| egui::Shape::rect_filled(tab.rect, 6, look.overlay(0.026));
        let surfaces = tabs.iter().map(surface).collect();
        ui.painter().set(behind, egui::Shape::Vec(surfaces));
        if let Some(index) = self.tabs.iter().position(|(value, ..)| value == selected) {
            let mut rect = tabs[index].rect;
            // The marker slides between tabs that share a line.
            let line = tabs.iter().all(|tab| tab.rect.top() == rect.top());
            let left = motion::slide(ui, "date-marker", rect.left(), line && motion::allowed());
            rect = rect.translate(egui::vec2(left - rect.left(), 0.0));
            let stroke = egui::Stroke::new(1.0, look.line(0.24));
            let fill = look.overlay(0.12);
            let shape =
                egui::epaint::RectShape::new(rect, 6, fill, stroke, egui::StrokeKind::Inside);
            let shapes = vec![shape.into(), look.inset(rect, 6.0, 0.15)];
            ui.painter().set(marker, egui::Shape::Vec(shapes));
        }
        tabs
    }
}

fn galley(ui: &Ui, label: &str) -> std::sync::Arc<egui::Galley> {
    let text = RichText::new(label).monospace().small();
    egui::WidgetText::from(text.color(egui::Color32::PLACEHOLDER)).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Button,
    )
}

/// How far below the top of its line the middle of a capital is.
fn capital_middle(ui: &Ui) -> f32 {
    galley(ui, "D").mesh_bounds.center().y
}

/// Three tabs, where the middle one opens the other ranges when it's already chosen, or
/// the tabs chosen in Settings.
pub(super) struct DateControl {
    tabs: Vec<Period>,
    /// Whether the middle tab opens the other ranges.
    menu: bool,
}

impl DateControl {
    pub(super) fn new(saved: &[Period], selected: Period, remembered: Period) -> Self {
        if !saved.is_empty() {
            return Self {
                tabs: saved.to_vec(),
                menu: false,
            };
        }
        let middle = if Period::MIDDLE.contains(&selected) {
            selected
        } else {
            remembered
        };
        Self {
            tabs: vec![Period::Today, middle, Period::AllTime],
            menu: true,
        }
    }

    fn bar(&self, ui: &Ui) -> TabBar<Period> {
        let language = desktop_locale::language(ui);
        let tab = |&period: &Period| {
            let title = language.text(period.title()).to_owned();
            (period, label(period, language), title)
        };
        TabBar::new(self.tabs.iter().map(tab))
    }

    pub(super) fn width(&self, ui: &Ui) -> f32 {
        self.bar(ui).width(ui)
    }

    /// Returns the range that the middle tab should remember.
    pub(super) fn show(&self, ui: &mut Ui, selected: &mut Period) -> Option<Period> {
        let previous = *selected;
        let choice = self.bar(ui).show(ui, selected, |ui, tabs| {
            let [day, middle, total] = tabs else {
                return None;
            };
            self.menu
                .then(|| range_menu(ui, middle, self.tabs[1], previous, [day, total]))
                .flatten()
        });
        if let Some(period) = choice {
            *selected = period;
        }
        choice
    }
}

/// The ranges behind the middle tab. `beside` are the tabs that Tab moves to from the menu.
fn range_menu(
    ui: &mut Ui,
    tab: &egui::Response,
    middle: Period,
    selected: Period,
    beside: [&egui::Response; 2],
) -> Option<Period> {
    let language = desktop_locale::language(ui);
    let menu = Popup::menu(tab);
    let open = menu.is_open();
    let pressed = |ui: &mut Ui, key| ui.input_mut(|input| input.consume_key(Modifiers::NONE, key));
    let down = tab.has_focus() && pressed(ui, Key::ArrowDown);
    let up = tab.has_focus() && pressed(ui, Key::ArrowUp);
    let escape = open && ui.input(|input| input.key_pressed(Key::Escape));
    let leave = open && ui.input(|input| input.key_pressed(Key::Tab));
    if escape {
        tab.request_focus();
    }
    if leave {
        ui.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
        let back = ui.input(|input| input.modifiers.shift);
        beside[usize::from(!back)].request_focus();
    }
    let toggled = tab.clicked() && selected == middle;
    let command = if escape || leave || (tab.clicked() && !toggled) {
        Some(SetOpenCommand::Bool(false))
    } else if down || up {
        Some(SetOpenCommand::Bool(true))
    } else {
        toggled.then_some(SetOpenCommand::Toggle)
    };
    let focus = if down {
        Some(0)
    } else if up {
        Some(Period::MIDDLE.len() - 1)
    } else {
        Period::MIDDLE
            .iter()
            .position(|&period| toggled && !open && period == middle)
    };
    menu.open_memory(command)
        .align(egui::RectAlign::BOTTOM_END)
        .gap(6.0)
        .frame(menu_frame(ui))
        .show(|ui| {
            shaded(ui, |ui| {
                let labels = Period::MIDDLE.map(|period| {
                    let label = language.text(period.title());
                    // The other languages already write these like a sentence.
                    let (first, rest) =
                        label.split_at(label.chars().next().map_or(0, char::len_utf8));
                    format!("{first}{}", rest.to_lowercase())
                });
                let widths = labels
                    .each_ref()
                    .map(|label| 14.0 + text_width(ui, label).ceil());
                let width = widths.into_iter().fold(122.0, f32::max);
                ui.spacing_mut().item_spacing.y = 2.0;
                let mut index = 0;
                let items = labels.map(|label| {
                    index += 1;
                    menu_item(ui, width, None, &label, Period::MIDDLE[index - 1] == middle)
                });
                if let Some(index) = items.iter().position(egui::Response::clicked) {
                    ui.close();
                    tab.request_focus();
                    return Some(Period::MIDDLE[index]);
                }
                menu_keys(ui, &items, focus);
                None
            })
        })
        .and_then(|popup| popup.inner)
}

/// Moves the focus through an open menu with the arrow keys, Home and End. `focus` is the
/// item that takes the focus as the menu opens.
pub(super) fn menu_keys(ui: &mut Ui, items: &[egui::Response], focus: Option<usize>) {
    let target = focus.or_else(|| {
        let index = items.iter().position(egui::Response::has_focus)?;
        let last = items.len() - 1;
        let next = (index + 1) % items.len();
        let previous = index.checked_sub(1).unwrap_or(last);
        let keys = [
            (Key::ArrowDown, next),
            (Key::ArrowRight, next),
            (Key::ArrowUp, previous),
            (Key::ArrowLeft, previous),
            (Key::Home, 0),
            (Key::End, last),
        ];
        ui.input_mut(|input| {
            keys.into_iter()
                .find_map(|(key, to)| input.consume_key(Modifiers::NONE, key).then_some(to))
        })
    });
    if let Some(index) = target {
        // The arrow keys also move the focus on their own.
        ui.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
        items[index].request_focus();
    }
}

#[cfg(test)]
mod tests {
    use super::super::chrome::{CAPTION_HEIGHT, Chrome};
    use super::*;
    use eframe::egui::Context;

    #[test]
    fn date_middle_selects_first_and_opens_its_menu_on_the_second_click() {
        use egui::{Event, Modifiers, PointerButton, Pos2};

        fn frame(
            ctx: &Context,
            periods: &mut (Period, Period),
            events: Vec<Event>,
        ) -> egui::FullOutput {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(340.0, 390.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let dates = DateControl::new(&[], periods.0, periods.1);
                    if let Some(choice) = dates.show(ui, &mut periods.0) {
                        periods.1 = choice;
                    }
                },
            );
            output.textures_delta.clear();
            output
        }

        fn label(output: &egui::FullOutput, expected: &str) -> Option<Pos2> {
            output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::epaint::Shape::Text(text) if text.galley.text() == expected => {
                    Some(text.pos + text.galley.rect.center().to_vec2())
                }
                _ => None,
            })
        }

        fn click(ctx: &Context, periods: &mut (Period, Period), pos: Pos2) -> egui::FullOutput {
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(ctx, periods, vec![Event::PointerMoved(pos), button(true)]);
            frame(ctx, periods, vec![button(false)]);
            frame(ctx, periods, Vec::new())
        }

        fn key_with_modifiers(
            ctx: &Context,
            periods: &mut (Period, Period),
            key: egui::Key,
            modifiers: Modifiers,
        ) -> egui::FullOutput {
            let event = |pressed| Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            };
            frame(
                ctx,
                periods,
                vec![Event::ModifiersChanged(modifiers), event(true)],
            );
            frame(
                ctx,
                periods,
                vec![event(false), Event::ModifiersChanged(Modifiers::NONE)],
            );
            frame(ctx, periods, Vec::new())
        }

        fn key(ctx: &Context, periods: &mut (Period, Period), key: egui::Key) -> egui::FullOutput {
            key_with_modifiers(ctx, periods, key, Modifiers::NONE)
        }

        let ctx = Context::default();
        let mut periods = (Period::Today, Period::Week);
        let output = frame(&ctx, &mut periods, Vec::new());
        let output = click(&ctx, &mut periods, label(&output, "WEEK").unwrap());
        assert_eq!(periods.0, Period::Week);
        assert!(label(&output, "Last 30 days").is_none());

        let output = click(&ctx, &mut periods, label(&output, "WEEK").unwrap());
        let item = label(&output, "Last 30 days").unwrap();
        let output = click(&ctx, &mut periods, item);
        assert_eq!(periods, (Period::Last30, Period::Last30));
        assert!(label(&output, "Last 30 days").is_none());

        let output = click(&ctx, &mut periods, label(&output, "DAY").unwrap());
        assert_eq!(periods, (Period::Today, Period::Last30));
        assert!(label(&output, "30D").is_some());

        // Keep Day selected when the focused middle tab opens via the keyboard.
        key(&ctx, &mut periods, egui::Key::Tab);
        let output = key(&ctx, &mut periods, egui::Key::ArrowDown);
        assert_eq!(periods.0, Period::Today);
        assert!(label(&output, "Last 30 days").is_some());
        key(&ctx, &mut periods, egui::Key::Enter);
        assert_eq!(periods, (Period::Month, Period::Month));

        key(&ctx, &mut periods, egui::Key::ArrowDown);
        key(&ctx, &mut periods, egui::Key::ArrowDown);
        key(&ctx, &mut periods, egui::Key::Enter);
        assert_eq!(periods, (Period::Yesterday, Period::Yesterday));

        key(&ctx, &mut periods, egui::Key::ArrowUp);
        key(&ctx, &mut periods, egui::Key::Enter);
        assert_eq!(periods, (Period::Last30, Period::Last30));

        key(&ctx, &mut periods, egui::Key::ArrowDown);
        key(&ctx, &mut periods, egui::Key::End);
        key(&ctx, &mut periods, egui::Key::Home);
        key(&ctx, &mut periods, egui::Key::ArrowUp);
        let output = key(&ctx, &mut periods, egui::Key::Escape);
        assert!(label(&output, "Last 30 days").is_none());
        let output = key(&ctx, &mut periods, egui::Key::Enter);
        assert!(label(&output, "Last 30 days").is_some());
        let output = key(&ctx, &mut periods, egui::Key::Tab);
        assert!(label(&output, "Last 30 days").is_none());
        let output = key(&ctx, &mut periods, egui::Key::Enter);
        assert_eq!(periods, (Period::AllTime, Period::Last30));

        click(&ctx, &mut periods, label(&output, "30D").unwrap());
        key(&ctx, &mut periods, egui::Key::ArrowUp);
        let output = key_with_modifiers(&ctx, &mut periods, egui::Key::Tab, Modifiers::SHIFT);
        assert!(label(&output, "Last 30 days").is_none());
        key(&ctx, &mut periods, egui::Key::Enter);
        assert_eq!(periods, (Period::Today, Period::Last30));
    }

    #[test]
    fn date_tabs_fit_every_window_at_larger_text() {
        use Period::*;
        use egui::epaint::Shape;

        let six = [Week, Last7, Today, Last30, AllTime, Month];
        for (order, labels) in [
            (
                &six[..],
                &["WEEK", "7D", "DAY", "30D", "TOTAL", "MONTH"][..],
            ),
            (&[], &["DAY", "MONTH", "TOTAL"]),
        ] {
            for theme in [egui::ThemePreference::Dark, egui::ThemePreference::Light] {
                for width in [212.5, 320.0, 340.0, 900.0] {
                    let ctx = Context::default();
                    ctx.set_theme(theme);
                    let viewport =
                        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 400.0));
                    let mut below = false;
                    let mut selected = Month;
                    let input = egui::RawInput {
                        screen_rect: Some(viewport),
                        ..Default::default()
                    };
                    let mut output = ctx.run_ui(input, |ui| {
                        for font in ui.style_mut().text_styles.values_mut() {
                            font.size *= 1.2;
                        }
                        let frame = egui::Frame::new().inner_margin(egui::Margin::symmetric(15, 9));
                        frame.show(ui, |ui| {
                            let dates = DateControl::new(order, selected, Month);
                            let width = dates.width(ui);
                            Chrome::default().home_header(ui, width, |ui| {
                                below = ui.next_widget_position().y >= CAPTION_HEIGHT;
                                dates.show(ui, &mut selected);
                            });
                        });
                    });
                    output.textures_delta.clear();
                    assert_eq!(selected, Month);
                    // Three tabs stay in the title bar at the width the app opens with.
                    assert!(below || width >= 320.0);
                    assert!(!below || width < 900.0);
                    for label in labels {
                        let visible = output.shapes.iter().any(|draw| {
                            let Shape::Text(text) = &draw.shape else {
                                return false;
                            };
                            let bounds = text.galley.rect.translate(text.pos.to_vec2());
                            let clip = viewport.intersect(draw.clip_rect).expand(0.5);
                            text.galley.text() == *label && clip.contains_rect(bounds)
                        });
                        assert!(visible, "{theme:?}, {width}: {label} is missing or clipped");
                    }
                }
            }
        }
    }

    #[test]
    fn the_capitals_are_in_the_middle_of_their_tab() {
        for zoom in [1.0, 1.25, 1.5] {
            let ctx = Context::default();
            ctx.enable_accesskit();
            ctx.set_zoom_factor(zoom);
            crate::desktop_look::install(&ctx, None, &[]);
            let mut selected = Period::Today;
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                DateControl::new(&[], selected, Period::Month).show(ui, &mut selected);
            });
            output.textures_delta.clear();
            let nodes = output.platform_output.accesskit_update.unwrap().nodes;
            for label in ["DAY", "MONTH", "TOTAL"] {
                let node = nodes.iter().find(|(_, node)| node.label() == Some(label));
                let bounds = node.unwrap().1.bounds().unwrap();
                let tab = (bounds.y0 + bounds.y1) as f32 / 2.0;
                let ink = output.shapes.iter().find_map(|draw| match &draw.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some(text.visual_bounding_rect().center().y)
                    }
                    _ => None,
                });
                let off = ink.unwrap() - tab;
                assert!(off.abs() <= 0.75 / zoom, "{label} is {off} off at {zoom}");
            }
        }
    }
}
