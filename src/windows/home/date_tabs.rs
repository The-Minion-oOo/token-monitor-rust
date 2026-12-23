use super::super::{Period, date_control};
use crate::desktop_locale;
use crate::desktop_locale::phrase;
use crate::desktop_look::{Look, rows::note};
use eframe::egui::{self, Key, Modifiers, Ui};
use serde::{Deserialize, Deserializer};

const MIN_TABS: usize = 3;
const MAX_TABS: usize = 6;

pub(super) fn deserialize_order<'de, D>(deserializer: D) -> Result<Vec<Period>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    let mut order = Vec::new();
    if let serde_json::Value::Array(values) = value {
        for period in values
            .into_iter()
            .filter(serde_json::Value::is_string)
            .filter_map(|value| serde_json::from_value(value).ok())
        {
            if !order.contains(&period) {
                order.push(period);
            }
            if order.len() == MAX_TABS {
                break;
            }
        }
    }
    if order.len() < MIN_TABS {
        order.clear();
    }
    Ok(order)
}

pub(super) fn visible_range(order: &[Period], selected: Period) -> Period {
    match order.first() {
        Some(&first) if !order.contains(&selected) => first,
        _ => selected,
    }
}

#[derive(Clone, Copy)]
enum Edit {
    Toggle(Period),
    Move { period: Period, target: usize },
    Reset,
}

impl Edit {
    fn apply(self, order: &mut Vec<Period>) -> Period {
        match self {
            Self::Toggle(period) => {
                if let Some(index) = order.iter().position(|&tab| tab == period) {
                    order.remove(index);
                } else {
                    order.push(period);
                }
                period
            }
            Self::Move { period, target } => {
                if let Some(index) = order.iter().position(|&tab| tab == period) {
                    order.remove(index);
                }
                order.insert(target, period);
                period
            }
            Self::Reset => {
                order.clear();
                Period::Today
            }
        }
    }
}

fn date_tab_drop(ui: &Ui, chip: &egui::Response, shown: &[Period], target: Period) -> Option<Edit> {
    let dragged = *chip.dnd_hover_payload::<Period>()?;
    if dragged == target {
        return None;
    }
    let source = shown.iter().position(|&tab| tab == dragged);
    let (edit, edge) = match shown.iter().position(|&tab| tab == target) {
        Some(index) if source.is_some() || shown.len() < MAX_TABS => {
            let before = ui.input(|input| {
                input
                    .pointer
                    .hover_pos()
                    .is_some_and(|point| point.x < chip.rect.center().x)
            });
            let insertion = index + usize::from(!before);
            let target = insertion - usize::from(source.is_some_and(|from| from < insertion));
            let edge = if before {
                chip.rect.left()
            } else {
                chip.rect.right()
            };
            (
                Edit::Move {
                    period: dragged,
                    target,
                },
                edge,
            )
        }
        None if source.is_some() && shown.len() > MIN_TABS => {
            (Edit::Toggle(dragged), chip.rect.left())
        }
        _ => return None,
    };
    ui.painter()
        .vline(edge, chip.rect.y_range(), ui.visuals().selection.stroke);
    chip.dnd_release_payload::<Period>().map(|_| edit)
}

pub(super) fn edit(
    ui: &mut Ui,
    saved: &[Period],
    remembered: Period,
    selected: Period,
) -> Option<Vec<Period>> {
    let middle = if Period::MIDDLE.contains(&selected) {
        selected
    } else {
        remembered
    };
    let default = [Period::Today, middle, Period::AllTime];
    let shown = if saved.is_empty() {
        &default[..]
    } else {
        saved
    };
    let language = desktop_locale::language(ui);
    let focus_key = ui.make_persistent_id("date-tab-settings-focus");
    let focus = ui.data_mut(|data| data.remove_temp::<Option<Period>>(focus_key).flatten());
    let mut change = None;

    ui.label(phrase(ui, "Date tabs"));
    for visible in [true, false] {
        note(ui, if visible { "Shown" } else { "Available" });
        ui.horizontal_wrapped(|ui| {
            tab_style(ui);
            let candidates = if visible { shown } else { &Period::HOME };
            for &period in candidates {
                if !visible && shown.contains(&period) {
                    continue;
                }
                let change_count = if visible {
                    shown.len() > MIN_TABS
                } else {
                    shown.len() < MAX_TABS
                };
                let chip = ui
                    .push_id(period.label(), |ui| {
                        ui.add(
                            egui::Button::selectable(
                                visible,
                                date_control::label(period, language),
                            )
                            .sense(egui::Sense::click_and_drag()),
                        )
                        .on_hover_text(language.text(period.title()))
                    })
                    .inner;
                if focus == Some(period) {
                    chip.request_focus();
                }
                if change_count && chip.clicked() {
                    change = Some(Edit::Toggle(period));
                }
                if visible && chip.has_focus() {
                    let mut movement = None;
                    if ui.input_mut(|input| input.consume_key(Modifiers::ALT, Key::ArrowLeft)) {
                        movement = Some(-1);
                    } else if ui
                        .input_mut(|input| input.consume_key(Modifiers::ALT, Key::ArrowRight))
                    {
                        movement = Some(1);
                    }
                    if let Some(target) = movement
                        .and_then(|offset| {
                            shown
                                .iter()
                                .position(|&tab| tab == period)?
                                .checked_add_signed(offset)
                        })
                        .filter(|&target| target < shown.len())
                    {
                        change = Some(Edit::Move { period, target });
                    }
                }
                if visible || change_count {
                    chip.dnd_set_drag_payload(period);
                }
                if let Some(dropped) = date_tab_drop(ui, &chip, shown, period) {
                    change = Some(dropped);
                }
            }
        });
    }

    note(
        ui,
        "Choose 3 to 6 tabs. Drag or use Alt+Left and Alt+Right to reorder.",
    );
    if !saved.is_empty() && ui.button(phrase(ui, "Reset date tabs")).clicked() {
        change = Some(Edit::Reset);
    }
    let change = change?;
    let mut next = shown.to_vec();
    let focus = change.apply(&mut next);
    if next == saved || (saved.is_empty() && next == shown) {
        return None;
    }
    ui.data_mut(|data| data.insert_temp(focus_key, Some(focus)));
    Some(next)
}

/// Round chips. The shown ones are filled.
fn tab_style(ui: &mut Ui) {
    let look = Look::of(ui);
    let spacing = ui.spacing_mut();
    spacing.button_padding = egui::vec2(8.0, 5.0);
    spacing.interact_size.y = 24.0;
    let visuals = ui.visuals_mut();
    visuals.selection.bg_fill = look.overlay(0.12);
    visuals.selection.stroke.color = look.text;
    let widgets = &mut visuals.widgets;
    for state in [
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
    ] {
        state.corner_radius = 255.into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Period::*;
    use egui::{Context, Event, PointerButton, Pos2, Rect, epaint::Shape};

    #[test]
    fn date_tabs_editor_accepts_pointer_and_keyboard_changes() {
        fn frame(ctx: &Context, saved: &mut Vec<Period>, events: Vec<Event>) -> egui::FullOutput {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(340.0, 350.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    if let Some(order) = edit(ui, saved, Last30, Today) {
                        *saved = order;
                    }
                },
            );
            output.textures_delta.clear();
            output
        }

        fn label(frame: &egui::FullOutput, expected: &str) -> Rect {
            frame
                .shapes
                .iter()
                .find_map(|draw| match &draw.shape {
                    Shape::Text(text) if text.galley.text() == expected => {
                        Some(text.galley.rect.translate(text.pos.to_vec2()))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing {expected}"))
        }

        fn button(pos: Pos2, pressed: bool) -> Event {
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }
        }

        fn click(ctx: &Context, saved: &mut Vec<Period>, text: &str) -> egui::FullOutput {
            let output = frame(ctx, saved, Vec::new());
            let pos = label(&output, text).center();
            frame(
                ctx,
                saved,
                vec![Event::PointerMoved(pos), button(pos, true)],
            );
            frame(ctx, saved, vec![button(pos, false)])
        }

        fn drag(ctx: &Context, saved: &mut Vec<Period>, source: &str, target: &str) {
            let output = frame(ctx, saved, Vec::new());
            let start = label(&output, source).center();
            let target = label(&output, target).left_center() + egui::vec2(1.0, 0.0);
            frame(
                ctx,
                saved,
                vec![Event::PointerMoved(start), button(start, true)],
            );
            frame(ctx, saved, vec![Event::PointerMoved(target)]);
            frame(ctx, saved, vec![button(target, false)]);
        }

        let ctx = Context::default();
        let mut saved = Vec::new();
        click(&ctx, &mut saved, "DAY");
        assert!(saved.is_empty());
        click(&ctx, &mut saved, "WEEK");
        assert_eq!(saved, [Today, Last30, AllTime, Week]);

        frame(&ctx, &mut saved, Vec::new());
        let key = |pressed| Event::Key {
            key: Key::ArrowLeft,
            physical_key: Some(Key::ArrowLeft),
            pressed,
            repeat: false,
            modifiers: Modifiers::ALT,
        };
        frame(
            &ctx,
            &mut saved,
            vec![Event::ModifiersChanged(Modifiers::ALT), key(true)],
        );
        frame(
            &ctx,
            &mut saved,
            vec![key(false), Event::ModifiersChanged(Modifiers::NONE)],
        );
        assert_eq!(saved, [Today, Last30, Week, AllTime]);

        drag(&ctx, &mut saved, "MONTH", "WEEK");
        assert_eq!(saved, [Today, Last30, Month, Week, AllTime]);
        drag(&ctx, &mut saved, "WEEK", "DAY");
        assert_eq!(saved, [Week, Today, Last30, Month, AllTime]);
        drag(&ctx, &mut saved, "DAY", "YDAY");
        assert_eq!(saved, [Week, Last30, Month, AllTime]);

        click(&ctx, &mut saved, "7D");
        click(&ctx, &mut saved, "YDAY");
        assert_eq!(saved.len(), MAX_TABS);
        click(&ctx, &mut saved, "DAY");
        assert_eq!(saved.len(), MAX_TABS);
        click(&ctx, &mut saved, "Reset date tabs");
        assert!(saved.is_empty());
    }
}
