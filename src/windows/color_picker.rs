//! A swatch that opens the saturation, brightness, hue and HEX picker.

use super::appearance::Palette;
use super::theme;
use crate::desktop_locale::{self, Text};
use eframe::egui::{
    self, Color32, EventFilter, Key, Mesh, Rect, Response, RichText, Sense, Stroke, Ui,
    ecolor::{hsv_from_rgb, rgb_from_hsv},
    pos2, vec2,
};

fn from_hsv(hsv: (f32, f32, f32)) -> Color32 {
    let [r, g, b] = rgb_from_hsv(hsv).map(|channel| (channel * 255.0).round() as u8);
    Color32::from_rgb(r, g, b)
}

#[derive(Clone)]
struct Editor {
    color: Color32,
    /// Kept apart from the colour so greys do not lose their hue.
    hsv: (f32, f32, f32),
    text: String,
    invalid: bool,
}

impl Editor {
    fn new(color: Color32) -> Self {
        let [r, g, b, _] = color.to_normalized_gamma_f32();
        Self {
            color,
            hsv: hsv_from_rgb([r, g, b]),
            text: format!("#{}", theme::digits(color)),
            invalid: false,
        }
    }

    fn set_hsv(&mut self, hsv: (f32, f32, f32)) {
        *self = Self {
            hsv,
            ..Self::new(from_hsv(hsv))
        };
    }

    fn set_text(&mut self) {
        match theme::parse_hex(&self.text) {
            Some(color) => {
                *self = Self {
                    text: std::mem::take(&mut self.text),
                    ..Self::new(color)
                }
            }
            None => self.invalid = true,
        }
    }

    fn ui(&mut self, ui: &mut Ui, name: &str) {
        let language = desktop_locale::language(ui);
        let width = 268.0_f32.min(ui.ctx().content_rect().width() - 40.0);
        ui.set_width(width);
        ui.horizontal(|ui| {
            ui.strong(name);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(22.0, 16.0), Sense::hover());
                ui.painter().rect_filled(rect, 3, self.color);
            });
        });
        self.plane(ui, width, language.text(Text::ColorPlane));
        self.hue(ui, width, language.text(Text::ColorHue));
        ui.columns(2, |columns| {
            let label = columns[0].small("HEX");
            let field = egui::TextEdit::singleline(&mut self.text)
                .char_limit(7)
                .font(egui::TextStyle::Monospace);
            if columns[0].add(field).labelled_by(label.id).changed() {
                self.set_text();
            }
            let [r, g, b, _] = self.color.to_array();
            let label = columns[1].small("RGB");
            columns[1]
                .add(
                    egui::TextEdit::singleline(&mut format!("{r}, {g}, {b}").as_str())
                        .font(egui::TextStyle::Monospace),
                )
                .labelled_by(label.id);
        });
        if self.invalid {
            let message = RichText::new(language.text(Text::InvalidHex)).small();
            ui.label(message.color(Palette::workspace(ui).error));
        }
    }

    fn plane(&mut self, ui: &mut Ui, width: f32, label: &str) {
        let (rect, response) = track(ui, vec2(width, 100.0), label);
        let (hue, mut saturation, mut value) = self.hsv;
        if let Some(pointer) = pressed_at(&response) {
            saturation = ((pointer.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
            value = 1.0 - ((pointer.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
        }
        let [left, right, up, down] = arrows(ui, &response, 0.025, 0.1);
        saturation = (saturation + right - left).clamp(0.0, 1.0);
        value = (value + up - down).clamp(0.0, 1.0);
        if (hue, saturation, value) != self.hsv {
            self.set_hsv((hue, saturation, value));
        }
        let full = from_hsv((hue, 1.0, 1.0));
        let mut mesh = Mesh::default();
        quad(
            &mut mesh,
            rect,
            [Color32::WHITE, full, Color32::WHITE, full],
        );
        let clear = Color32::TRANSPARENT;
        quad(
            &mut mesh,
            rect,
            [clear, clear, Color32::BLACK, Color32::BLACK],
        );
        ui.painter().add(mesh);
        let handle = pos2(
            rect.left() + saturation * rect.width(),
            rect.top() + (1.0 - value) * rect.height(),
        );
        paint_handle(ui, &response, handle, self.color);
    }

    fn hue(&mut self, ui: &mut Ui, width: f32, label: &str) {
        const LAST: f32 = 359.0;
        let (rect, response) = track(ui, vec2(width, 12.0), label);
        let (hue, saturation, value) = self.hsv;
        let mut degrees = (hue * 360.0).min(LAST);
        if let Some(pointer) = pressed_at(&response) {
            degrees = (((pointer.x - rect.left()) / rect.width()).clamp(0.0, 1.0) * LAST).round();
        }
        let [left, right, up, down] = arrows(ui, &response, 1.0, 10.0);
        degrees = (degrees + right + up - left - down).clamp(0.0, LAST);
        if degrees != (hue * 360.0).min(LAST) {
            self.set_hsv((degrees / 360.0, saturation, value));
        }
        let color = |step: f32| from_hsv((step / 6.0, 1.0, 1.0));
        let mut mesh = Mesh::default();
        let step = rect.width() / 6.0;
        for index in 0..6 {
            let index = index as f32;
            let part = Rect::from_min_size(
                pos2(rect.left() + index * step, rect.top() + 1.5),
                vec2(step, 9.0),
            );
            let (start, end) = (color(index), color(index + 1.0));
            quad(&mut mesh, part, [start, end, start, end]);
        }
        ui.painter().add(mesh);
        let handle = pos2(rect.left() + degrees / LAST * rect.width(), rect.center().y);
        paint_handle(ui, &response, handle, color(degrees / 60.0));
    }
}

fn track(ui: &mut Ui, size: egui::Vec2, label: &str) -> (Rect, Response) {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Slider, true, label));
    if response.has_focus() {
        ui.memory_mut(|memory| {
            memory.set_focus_lock_filter(
                response.id,
                EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    ..Default::default()
                },
            );
        });
    }
    (rect, response)
}

fn pressed_at(response: &Response) -> Option<egui::Pos2> {
    if response.is_pointer_button_down_on() {
        response.request_focus();
    }
    (response.is_pointer_button_down_on() || response.clicked())
        .then(|| response.interact_pointer_pos())
        .flatten()
}

/// How far each arrow key moves the focused control. Shift takes the larger step.
fn arrows(ui: &Ui, response: &Response, step: f32, large: f32) -> [f32; 4] {
    if !response.has_focus() {
        return [0.0; 4];
    }
    ui.input(|input| {
        let step = if input.modifiers.shift { large } else { step };
        [
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::ArrowUp,
            Key::ArrowDown,
        ]
        .map(|key| input.num_presses(key) as f32 * step)
    })
}

/// Colours run top left, top right, bottom left, bottom right.
fn quad(mesh: &mut Mesh, rect: Rect, colors: [Color32; 4]) {
    let first = mesh.vertices.len() as u32;
    let corners = [
        rect.left_top(),
        rect.right_top(),
        rect.left_bottom(),
        rect.right_bottom(),
    ];
    for (corner, color) in corners.into_iter().zip(colors) {
        mesh.colored_vertex(corner, color);
    }
    mesh.add_triangle(first, first + 1, first + 2);
    mesh.add_triangle(first + 1, first + 2, first + 3);
}

fn paint_handle(ui: &Ui, response: &Response, center: egui::Pos2, color: Color32) {
    let painter = ui.painter();
    painter.circle(center, 5.0, color, Stroke::new(2.0, Color32::WHITE));
    painter.circle_stroke(center, 6.5, Stroke::new(1.0, Color32::BLACK));
    if response.has_focus() {
        let accent = Palette::workspace(ui).accent;
        let outline = Stroke::new(1.0, accent);
        painter.rect_stroke(response.rect, 3, outline, egui::StrokeKind::Outside);
    }
}

/// Shows the colour and returns the new one after an edit.
pub(super) fn swatch(ui: &mut Ui, name: &str, color: Color32) -> Option<Color32> {
    let (rect, response) = ui.allocate_exact_size(vec2(32.0, 24.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), name));
    let visuals = ui.style().interact(&response);
    let border = if response.has_focus() {
        Stroke::new(1.5, Palette::workspace(ui).accent)
    } else {
        visuals.bg_stroke
    };
    let painter = ui.painter();
    painter.rect(
        rect,
        6,
        visuals.weak_bg_fill,
        border,
        egui::StrokeKind::Inside,
    );
    painter.rect_filled(rect.shrink(4.0), 3, color);
    let id = response.id.with("editor");
    if response.clicked() {
        // Each opening starts from the current colour.
        ui.data_mut(|data| data.remove::<Editor>(id));
    }
    egui::Popup::menu(&response)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            let mut editor = ui
                .data(|data| data.get_temp::<Editor>(id))
                .filter(|editor| editor.color == color)
                .unwrap_or_else(|| Editor::new(color));
            editor.ui(ui, name);
            let next = editor.color;
            ui.data_mut(|data| data.insert_temp(id, editor));
            (next != color).then_some(next)
        })
        .and_then(|popup| popup.inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_edits_keep_the_last_valid_color_and_the_typed_text() {
        let mut editor = Editor::new(theme::hex(0x73bdf5));
        assert_eq!(editor.text, "#73BDF5");
        editor.text = "#12".into();
        editor.set_text();
        assert!(editor.invalid);
        assert_eq!(editor.color, theme::hex(0x73bdf5));
        editor.text = "b7ead4".into();
        editor.set_text();
        assert!(!editor.invalid);
        assert_eq!(editor.color, theme::hex(0xb7ead4));
        assert_eq!(editor.text, "b7ead4");
    }

    #[test]
    fn a_grey_keeps_its_hue_until_saturation_returns() {
        let mut editor = Editor::new(theme::hex(0x73bdf5));
        let hue = editor.hsv.0;
        editor.set_hsv((hue, 0.0, 0.5));
        assert_eq!(editor.color, theme::hex(0x808080));
        editor.set_hsv((editor.hsv.0, 1.0, 1.0));
        assert!((editor.hsv.0 - hue).abs() < 1e-6);
    }

    #[test]
    fn the_picker_stays_open_through_an_edit_and_forgets_bad_text_when_closed() {
        let ctx = egui::Context::default();
        let mut color = theme::hex(0x73bdf5);
        let mut frame = |events| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 400.0))),
                events,
                ..Default::default()
            };
            let mut hex = None;
            let mut output = ctx.run_ui(input, |ui| {
                if let Some(next) = swatch(ui, "Accent", color) {
                    color = next;
                }
            });
            output.textures_delta.clear();
            for shape in &output.shapes {
                if let egui::Shape::Text(text) = &shape.shape
                    && text.galley.job.text.starts_with('#')
                {
                    hex = Some((text.galley.job.text.clone(), text.pos));
                }
            }
            (color, hex)
        };
        let pointer = |pos, pressed: Option<bool>| {
            let mut events = vec![egui::Event::PointerMoved(pos)];
            events.extend(pressed.map(|pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }));
            events
        };
        let button = pos2(10.0, 10.0);
        frame(pointer(button, None));
        frame(pointer(button, Some(true)));
        frame(pointer(button, Some(false)));
        frame(pointer(button, None));
        let (_, hex) = frame(pointer(button, None));
        // The plane sits above the HEX field.
        let plane = hex.unwrap().1 - vec2(-30.0, 80.0);
        frame(pointer(plane, None));
        let (first, _) = frame(pointer(plane, Some(true)));
        let (second, _) = frame(pointer(plane + vec2(20.0, 5.0), None));
        frame(pointer(plane + vec2(20.0, 5.0), Some(false)));
        let (last, hex) = frame(pointer(plane, None));
        assert_ne!(first, theme::hex(0x73bdf5));
        assert_ne!(first, second);
        assert_eq!(last, second);
        let text = format!("#{}", theme::digits(second));
        assert_eq!(hex.as_ref().unwrap().0, text);

        let field = hex.unwrap().1 + vec2(20.0, 4.0);
        frame(pointer(field, Some(true)));
        frame(pointer(field, Some(false)));
        frame(vec![egui::Event::Key {
            key: Key::Backspace,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        let (unchanged, hex) = frame(Vec::new());
        assert_eq!((unchanged, hex.unwrap().0.len()), (second, 6));
        let mut click = || {
            let mut last_hex = None;
            for pressed in [Some(true), Some(false), None, None] {
                last_hex = frame(pointer(button, pressed)).1;
            }
            last_hex
        };
        assert!(click().is_none());
        assert_eq!(click().unwrap().0, text);
    }
}
