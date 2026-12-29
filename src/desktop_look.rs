//! The fonts, colors, icons and settings rows that give every window the same look.

#[cfg(windows)]
mod expand;
mod fallback;
pub(crate) mod fonts;
pub(crate) mod icons;
pub(crate) mod marks;
pub(crate) mod rows;

use eframe::egui::{self, Color32, Context, Id, Rect, Response, Shape, Stroke, Theme, Ui};
#[cfg(windows)]
pub(crate) use expand::follow_expand_requests;
pub(crate) use fonts::{bold, bold_font, display, font, install};
#[cfg(windows)]
pub(crate) use fonts::{
    capitals, draw_glyphs_anew, heavy_font, install_sans, is_sans, mark_font, outline, sans_style,
    scaled, set_text_scale,
};
pub(crate) use icons::paint;

/// The theme colors that the shared controls use.
#[derive(Clone, Copy)]
pub(crate) struct Look {
    pub(crate) accent: Color32,
    pub(crate) text: Color32,
    pub(crate) muted: Color32,
    pub(crate) panel: Color32,
    pub(crate) sunken: Color32,
    pub(crate) surface: Color32,
    pub(crate) overlay: Color32,
    pub(crate) line: Color32,
    /// Something that works or is on. It does not follow a custom accent.
    pub(crate) success: Color32,
}

fn look_id(theme: Theme) -> Id {
    Id::unique("desktop-look").with(theme)
}

impl Look {
    pub(crate) fn save(self, ctx: &Context, theme: Theme) {
        ctx.data_mut(|data| data.insert_temp(look_id(theme), self));
    }

    pub(crate) fn of(ui: &Ui) -> Self {
        // The theme takes the same lock as the data, so it has to be read first.
        let id = look_id(ui.ctx().theme());
        let saved = ui.data(|data| data.get_temp(id));
        saved.unwrap_or_else(|| {
            let visuals = ui.visuals();
            let text = visuals.strong_text_color();
            Self {
                accent: visuals.hyperlink_color,
                text,
                muted: visuals.weak_text_color(),
                panel: visuals.panel_fill,
                sunken: visuals.extreme_bg_color,
                surface: visuals.panel_fill,
                overlay: text,
                line: text,
                success: visuals.hyperlink_color,
            }
        })
    }

    pub(crate) fn tint(self, color: Color32, strength: f32) -> Color32 {
        let [red, green, blue, _] = color.to_array();
        Color32::from_rgba_unmultiplied(red, green, blue, (strength * 255.0).round() as u8)
    }

    /// The faint line under the top edge of a raised control.
    pub(crate) fn inset(self, rect: Rect, radius: f32, strength: f32) -> Shape {
        let line = Stroke::new(1.0, self.overlay(strength));
        Shape::hline(rect.x_range().shrink(radius), rect.top() + 1.5, line)
    }

    /// Muted text that stands on its own, such as a price or a second line.
    pub(crate) fn readable(self) -> Color32 {
        let mix = |muted: u8, text: u8| (f32::from(muted) * 0.78 + f32::from(text) * 0.22).round();
        let [red, green, blue] = [0, 1, 2]
            .map(|part| mix(self.muted.to_array()[part], self.text.to_array()[part]) as u8);
        Color32::from_rgb(red, green, blue)
    }

    pub(crate) fn overlay(self, strength: f32) -> Color32 {
        self.tint(self.overlay, strength)
    }

    pub(crate) fn line(self, strength: f32) -> Color32 {
        self.tint(self.line, strength)
    }

    pub(crate) fn surface(self, strength: f32) -> Color32 {
        self.tint(self.surface, strength)
    }
}

/// Draws a box whose outline lies on its fill, as in CSS. egui leaves the fill out under it, which
/// shows when both let the background through.
pub(crate) fn bordered(
    painter: &egui::Painter,
    rect: Rect,
    radius: impl Into<egui::CornerRadius>,
    fill: Color32,
    line: impl Into<Stroke>,
) {
    let radius = radius.into();
    painter.rect_filled(rect, radius, fill);
    painter.rect_stroke(rect, radius, line, egui::StrokeKind::Inside);
}

/// Whether the pointer was used after the keyboard. A focused control needs no outline then.
pub(crate) fn pointer_last(ctx: &Context) -> bool {
    let id = Id::unique("pointer-last");
    let key = |event: &egui::Event| matches!(event, egui::Event::Key { pressed: true, .. });
    let (key, pointer) = ctx.input(|input| {
        let key = input.events.iter().any(key);
        (
            key,
            input.pointer.any_pressed() || input.pointer.any_click(),
        )
    });
    ctx.data_mut(|data| {
        let last = data.get_temp_mut_or_default::<bool>(id);
        *last = !key && (*last || pointer);
        *last
    })
}

/// Whether to outline a control because the keyboard put the focus on it.
pub(crate) fn outlined(response: &Response) -> bool {
    response.has_focus() && !pointer_last(&response.ctx)
}

#[cfg(test)]
mod tests {
    use super::Look;
    use eframe::egui::{Context, RawInput};
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, mpsc};
    use std::thread;
    use std::time::Duration;

    #[test]
    fn repaint_requests_from_other_threads_do_not_block_the_look() {
        let ctx = Context::default();
        let stop = Arc::new(AtomicBool::new(false));
        for _ in 0..2 {
            let (ctx, stop) = (ctx.clone(), stop.clone());
            thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    ctx.request_repaint();
                }
            });
        }
        let looks = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&looks);
        let (send, done) = mpsc::channel();
        // A blocked frame never returns, so it can't run on the test's own thread.
        thread::spawn(move || {
            let mut output = ctx.run_ui(RawInput::default(), |ui| {
                for _ in 0..20_000 {
                    Look::of(ui);
                    count.fetch_add(1, Ordering::Relaxed);
                }
            });
            output.textures_delta.clear();
            let _ = send.send(());
        });
        // A busy computer can take long, but only a blocked frame stops counting.
        let mut before = None;
        let blocked = loop {
            if done.recv_timeout(Duration::from_secs(8)).is_ok() {
                break false;
            }
            let now = Some(looks.load(Ordering::Relaxed));
            if now == before {
                break true;
            }
            before = now;
        };
        stop.store(true, Ordering::Relaxed);
        assert!(!blocked, "the frame is blocked");
    }

    #[test]
    fn a_click_focuses_without_an_outline_until_a_key_is_pressed() {
        use eframe::egui::{Event, Key, Modifiers, PointerButton, Rect, Sense, pos2, vec2};
        let ctx = Context::default();
        let draw = |events| {
            let input = RawInput {
                events,
                ..Default::default()
            };
            let mut shown = (false, false);
            let mut output = ctx.run_ui(input, |ui| {
                let area = Rect::from_min_size(pos2(10.0, 10.0), vec2(40.0, 40.0));
                let response = ui.allocate_rect(area, Sense::click());
                if response.clicked() {
                    response.request_focus();
                }
                shown = (response.has_focus(), super::outlined(&response));
            });
            output.textures_delta.clear();
            shown
        };
        let button = |pressed| Event::PointerButton {
            pos: pos2(20.0, 20.0),
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        draw(vec![]);
        draw(vec![Event::PointerMoved(pos2(20.0, 20.0)), button(true)]);
        draw(vec![button(false)]);
        assert_eq!(draw(vec![]), (true, false));
        let key = Event::Key {
            key: Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        assert_eq!(draw(vec![key]), (true, true));
        assert_eq!(draw(vec![]), (true, true));
    }

    /// The methods that hold egui's lock while their closure runs.
    const LOCKED: [&str; 23] = [
        "accesskit_node_builder",
        "all_styles_mut",
        "data",
        "data_mut",
        "fonts",
        "fonts_mut",
        "global_style_mut",
        "graphics",
        "graphics_mut",
        "input",
        "input_mut",
        "memory",
        "memory_mut",
        "options",
        "options_mut",
        "output",
        "output_mut",
        "style_mut_of",
        "tessellation_options",
        "tessellation_options_mut",
        "viewport",
        "viewport_for",
        "widget_info",
    ];
    /// What a `Ui` answers from its own fields.
    const UNLOCKED: [&str; 10] = [
        "available_width",
        "clip_rect",
        "cursor",
        "id",
        "is_enabled",
        "is_visible",
        "max_rect",
        "scope_id",
        "style",
        "visuals",
    ];
    /// A `Response` asks the context for these.
    const RESPONSE: [&str; 4] = ["has_focus", "gained_focus", "lost_focus", "request_focus"];

    fn word(text: &str) -> &str {
        let end = text.find(|c: char| !c.is_ascii_alphanumeric() && c != '_');
        &text[..end.unwrap_or(text.len())]
    }

    /// The rest of a call's arguments, up to its closing parenthesis.
    fn arguments(text: &str) -> &str {
        let mut depth = 0;
        let end = text.char_indices().find(|(_, c)| {
            depth += match c {
                '(' => 1,
                ')' => -1,
                _ => 0,
            };
            depth < 0
        });
        &text[..end.map_or(text.len(), |(index, _)| index)]
    }

    /// The names in `body` that take egui's lock again. Any use of a `Ui` or a `Context`
    /// counts, because a function that gets one can take the lock too.
    fn relocks<'a>(parameter: &str, body: &'a str) -> Vec<&'a str> {
        let starts = body.char_indices().filter(|&(index, _)| {
            let before = body[..index].chars().next_back();
            before.is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_')
        });
        starts
            .filter_map(|(index, _)| {
                let name = word(&body[index..]);
                let rest = &body[index + name.len()..];
                let before = body[..index].trim_end();
                let uses_context = matches!(name, "ui" | "ctx")
                    && name != parameter
                    && !rest.starts_with(':')
                    && rest
                        .strip_prefix('.')
                        .is_none_or(|call| !UNLOCKED.contains(&word(call)));
                let asks_response = RESPONSE.contains(&name)
                    && rest.starts_with('(')
                    && before
                        .strip_suffix('.')
                        .is_some_and(|owner| !owner.trim_end().ends_with(parameter));
                (uses_context || asks_response).then_some(name)
            })
            .collect()
    }

    /// Every place in `source` that takes egui's lock while it is already held.
    fn nested_locks(source: &str) -> Vec<(usize, &str)> {
        let mut found = Vec::new();
        for (index, _) in source.match_indices('.') {
            let name = word(&source[index + 1..]);
            let after = &source[index + 1 + name.len()..];
            let Some(arguments) = after.strip_prefix('(').map(arguments) else {
                continue;
            };
            // A closure is the last argument, after at most an id.
            let Some((first, closure)) = arguments.split_once('|') else {
                continue;
            };
            if !LOCKED.contains(&name) || first.contains('{') || first.contains('"') {
                continue;
            }
            let Some((parameter, body)) = closure.split_once('|') else {
                continue;
            };
            let parameter = parameter.split(':').next().unwrap().trim();
            let line = source[..index].lines().count();
            found.extend(relocks(parameter, body).iter().map(|&name| (line, name)));
        }
        found
    }

    /// egui's lock is not reentrant. Taking it twice blocks for good as soon as another
    /// thread asks for a repaint in between.
    #[test]
    fn no_closure_takes_the_context_lock_again() {
        for bad in [
            "ui.data(|data| data.get_temp(look_id(ui.ctx().theme())))",
            "ui.input(|input| ctx.viewport_rect().contains(input.pos))",
            "button.widget_info(|| WidgetInfo::labeled(Role::Button, true, phrase(ui, label)))",
            "ui.ctx().accesskit_node_builder(id, |node| node.set_label(text(ui, Text::Home)))",
            "ui.input_mut(|input| button.has_focus() && input.consume_key(NONE, KEY))",
        ] {
            assert!(!nested_locks(bad).is_empty(), "{bad}");
        }
        for good in [
            "ui.memory_mut(|memory| memory.request_focus(id))",
            "button.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), label))",
            "ui.data(|data| data.get_temp(ui.scope_id().with(1))); ui.ctx().theme()",
        ] {
            assert_eq!(nested_locks(good), [], "{good}");
        }
        let mut folders = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        let mut found = Vec::new();
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if path.extension().is_some_and(|kind| kind == "rs") {
                    let source = std::fs::read_to_string(&path).unwrap();
                    // The samples above would match.
                    let tests = path.ends_with("src/desktop_look.rs");
                    let end = source.find("#[cfg(test)]").filter(|_| tests);
                    let locks = nested_locks(&source[..end.unwrap_or(source.len())]);
                    found.extend(
                        locks
                            .into_iter()
                            .map(|(line, name)| format!("{}:{line}: {name}", path.display())),
                    );
                }
            }
        }
        assert!(found.is_empty(), "{found:#?}");
    }
}
