//! The fonts, colors, icons and settings rows that give every window the same look.

mod fonts;
pub(crate) mod icons;
pub(crate) mod rows;

use eframe::egui::{Color32, Context, Id, Theme, Ui};
pub(crate) use fonts::{bold, definitions, display};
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
}

fn look_id(theme: Theme) -> Id {
    Id::unique("desktop-look").with(theme)
}

impl Look {
    pub(crate) fn save(self, ctx: &Context, theme: Theme) {
        ctx.data_mut(|data| data.insert_temp(look_id(theme), self));
    }

    pub(crate) fn of(ui: &Ui) -> Self {
        let saved = ui.data(|data| data.get_temp(look_id(ui.ctx().theme())));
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
            }
        })
    }

    pub(crate) fn tint(self, color: Color32, strength: f32) -> Color32 {
        let [red, green, blue, _] = color.to_array();
        Color32::from_rgba_unmultiplied(red, green, blue, (strength * 255.0).round() as u8)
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
