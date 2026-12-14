use crate::desktop_ui::ThemeChoice;
use crate::edge_geometry::{DockSettings, Edge, Mode as DockMode};
use crate::notch_geometry::NotchMode;
use crate::profile_json;
use eframe::egui::{Context, Event, Key, Ui};
use global_hotkey::{
    GlobalHotKeyManager,
    hotkey::{HotKey, Modifiers},
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use super::bubble;
use super::edge_dock::Screen;
use super::readout::{Content, Layout, Period};

const DEFAULT_ZOOM: u8 = 100;
const MIN_ZOOM: u8 = 70;
const MAX_ZOOM: u8 = 160;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum WindowMode {
    #[default]
    Floating,
    Normal,
    Desktop,
}

impl WindowMode {
    fn label(self) -> &'static str {
        match self {
            Self::Floating => "Floating",
            Self::Normal => "Normal",
            Self::Desktop => "Desktop",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Saved {
    pub(super) theme: ThemeChoice,
    pub(super) zoom: u8,
    pub(super) home_mode: WindowMode,
    pub(super) dashboard_mode: WindowMode,
    pub(super) start_hidden: bool,
    pub(super) notch: NotchMode,
    pub(super) edge_dock: DockSettings,
    pub(super) bubble: bubble::Settings,
    pub(super) menu_readout: Layout,
    shortcut: Option<HotKey>,
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::System,
            zoom: DEFAULT_ZOOM,
            home_mode: WindowMode::Floating,
            dashboard_mode: WindowMode::Normal,
            start_hidden: false,
            notch: NotchMode::Off,
            edge_dock: DockSettings::default(),
            bubble: bubble::Settings::default(),
            menu_readout: Layout {
                content: Content::Tokens,
                ..Layout::default()
            },
            shortcut: None,
        }
    }
}

impl Saved {
    fn apply_theme(self, ctx: &Context) {
        ctx.set_theme(self.theme.preference());
        ctx.set_zoom_factor(f32::from(self.zoom) / 100.0);
    }
}

#[derive(Clone, Copy)]
pub(super) enum Zoom {
    In,
    Out,
    Reset,
}

impl Zoom {
    fn next(self, zoom: u8) -> u8 {
        match self {
            Self::In => (zoom + 10).min(MAX_ZOOM),
            Self::Out => (zoom - 10).max(MIN_ZOOM),
            Self::Reset => DEFAULT_ZOOM,
        }
    }
}

pub(super) struct Preferences {
    path: PathBuf,
    pub(super) saved: Saved,
    manager: Option<GlobalHotKeyManager>,
    registered: Option<HotKey>,
    capture: bool,
    pub(super) notice: Option<&'static str>,
}

impl Preferences {
    pub(super) fn read(root: &Path) -> std::io::Result<Saved> {
        profile_json::read(&root.join("appearance.json"))
    }

    pub(super) fn open(root: &Path, ctx: &Context, initial: std::io::Result<Saved>) -> Self {
        let path = root.join("appearance.json");
        let (mut saved, notice) = match initial {
            Ok(saved) => (saved, None),
            Err(_) => (
                Saved::default(),
                Some("Could not read the saved appearance settings."),
            ),
        };
        saved.zoom = saved.zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        saved.apply_theme(ctx);
        let mut settings = Self {
            path,
            saved,
            manager: None,
            registered: None,
            capture: false,
            notice,
        };
        if let Some(shortcut) = saved.shortcut {
            match settings.register(shortcut) {
                Ok(()) => settings.registered = Some(shortcut),
                Err(error) => settings.notice = Some(error),
            }
        }
        settings
    }

    pub(super) fn registered(&self) -> Option<HotKey> {
        self.registered
    }

    pub(super) fn cancel_capture(&mut self) {
        self.capture = false;
    }

    fn register(&mut self, shortcut: HotKey) -> Result<(), &'static str> {
        if !shortcut
            .mods
            .intersects(Modifiers::META | Modifiers::CONTROL | Modifiers::ALT)
        {
            return Err("Use Command, Control or Option with another key.");
        }
        if self.manager.is_none() {
            self.manager = Some(
                GlobalHotKeyManager::new().map_err(|_| "Could not start the shortcut listener.")?,
            );
        }
        self.manager
            .as_ref()
            .ok_or("Could not start the shortcut listener.")?
            .register(shortcut)
            .map_err(|_| "This shortcut is unavailable. Try another combination.")
    }

    pub(super) fn save(&mut self, ctx: &Context, next: Saved) {
        let changed = next.shortcut != self.saved.shortcut;
        if changed && let Some(shortcut) = next.shortcut {
            if let Err(error) = self.register(shortcut) {
                self.notice = Some(error);
                return;
            }
        }
        if profile_json::write(&self.path, &next).is_err() {
            if changed && let (Some(manager), Some(shortcut)) = (&self.manager, next.shortcut) {
                let _ = manager.unregister(shortcut);
            }
            self.notice = Some("Could not save the appearance settings.");
            return;
        }
        if changed {
            if let (Some(manager), Some(previous)) = (&self.manager, self.registered) {
                let _ = manager.unregister(previous);
            }
            self.registered = next.shortcut;
        }
        if next.theme != self.saved.theme || next.zoom != self.saved.zoom {
            next.apply_theme(ctx);
        }
        self.saved = next;
        self.notice = None;
        ctx.request_repaint();
    }

    pub(super) fn zoom(&mut self, ctx: &Context, action: Zoom) {
        let zoom = action.next(self.saved.zoom);
        if zoom != self.saved.zoom {
            self.save(ctx, Saved { zoom, ..self.saved });
        }
    }

    pub(super) fn set_shortcut(&mut self, ctx: &Context, shortcut: Option<HotKey>) {
        if shortcut == self.saved.shortcut
            && shortcut != self.registered
            && let Some(shortcut) = shortcut
        {
            match self.register(shortcut) {
                Ok(()) => {
                    self.registered = Some(shortcut);
                    self.notice = None;
                }
                Err(error) => self.notice = Some(error),
            }
            return;
        }
        self.save(
            ctx,
            Saved {
                shortcut,
                ..self.saved
            },
        );
    }

    pub(super) fn test_shortcut_conflict(&mut self, ctx: &Context, shortcut: HotKey) {
        if self.registered == Some(shortcut) {
            return;
        }
        if let Err(error) = self.register(shortcut) {
            self.notice = Some(error);
            return;
        }
        self.set_shortcut(ctx, Some(shortcut));
        if self.registered != Some(shortcut)
            && let Some(manager) = &self.manager
        {
            let _ = manager.unregister(shortcut);
        }
    }

    pub(super) fn keys(&mut self, ctx: &Context) {
        if self.capture {
            let key = ctx.input(|input| {
                input.events.iter().find_map(|event| match event {
                    Event::Key {
                        key,
                        physical_key,
                        modifiers,
                        pressed: true,
                        repeat: false,
                    } => Some((*key, physical_key.unwrap_or(*key), *modifiers)),
                    _ => None,
                })
            });
            let Some((key, physical, modifiers)) = key else {
                return;
            };
            self.capture = false;
            if key == Key::Escape && modifiers.is_none() {
                return;
            }
            if matches!(key, Key::Delete | Key::Backspace) && modifiers.is_none() {
                self.set_shortcut(ctx, None);
                return;
            }
            let Ok(key) = physical.name().parse::<HotKey>() else {
                self.notice = Some("Choose a supported key for the shortcut.");
                return;
            };
            let mut mods = Modifiers::empty();
            mods.set(Modifiers::META, modifiers.mac_cmd);
            mods.set(Modifiers::ALT, modifiers.alt);
            mods.set(Modifiers::CONTROL, modifiers.ctrl);
            mods.set(Modifiers::SHIFT, modifiers.shift);
            self.set_shortcut(ctx, Some(HotKey::new(Some(mods), key.key)));
            return;
        }
        let zoom = ctx.input(|input| {
            input.events.iter().find_map(|event| {
                let Event::Key {
                    key,
                    modifiers,
                    pressed: true,
                    ..
                } = event
                else {
                    return None;
                };
                if modifiers.alt || !(modifiers.command || modifiers.ctrl) {
                    return None;
                }
                match key {
                    Key::Plus | Key::Equals => Some(Zoom::In),
                    Key::Minus => Some(Zoom::Out),
                    Key::Num0 => Some(Zoom::Reset),
                    _ => None,
                }
            })
        });
        if let Some(zoom) = zoom {
            self.zoom(ctx, zoom);
        }
    }

    pub(super) fn ui(&mut self, ui: &mut Ui, screens: &[Screen]) {
        let mut next = self.saved;
        ui.heading("Appearance");
        ui.horizontal_wrapped(|ui| {
            ui.label("Theme");
            for theme in ThemeChoice::CHOICES {
                let language = crate::desktop_locale::language(ui);
                ui.selectable_value(
                    &mut next.theme,
                    theme,
                    theme.translated(language, "Follow macOS"),
                );
            }
        });
        ui.horizontal(|ui| {
            ui.label(format!("Zoom {}%", next.zoom));
            if ui.button("−").accessible_name("Zoom out").clicked() {
                next.zoom = Zoom::Out.next(next.zoom);
            }
            if ui.button("+").accessible_name("Zoom in").clicked() {
                next.zoom = Zoom::In.next(next.zoom);
            }
            if ui.button("Reset").accessible_name("Reset zoom").clicked() {
                next.zoom = DEFAULT_ZOOM;
            }
        });
        window_modes(ui, "Home", &mut next.home_mode);
        window_modes(ui, "Dashboard", &mut next.dashboard_mode);
        ui.checkbox(&mut next.start_hidden, "Start with the window hidden");
        ui.horizontal_wrapped(|ui| {
            ui.label("Notch Panel");
            for mode in NotchMode::CHOICES {
                ui.selectable_value(&mut next.notch, mode, mode.label());
            }
        });
        ui.separator();
        ui.heading("Menu bar");
        readout_settings(ui, &mut next.menu_readout);
        ui.separator();
        ui.heading("Floating bubble");
        ui.checkbox(&mut next.bubble.enabled, "Show floating bubble");
        if next.bubble.enabled {
            readout_settings(ui, &mut next.bubble.layout);
            if ui
                .add_enabled(
                    next.bubble.position.is_some(),
                    eframe::egui::Button::new("Reset position"),
                )
                .clicked()
            {
                next.bubble.position = None;
            }
        }
        ui.separator();
        edge_dock_settings(ui, &mut next.edge_dock, screens);
        ui.separator();
        ui.heading("Keyboard shortcut");
        ui.horizontal_wrapped(|ui| {
            let label = if self.capture {
                "Press a key combination…"
            } else {
                "Record shortcut"
            };
            if ui.button(label).clicked() {
                self.capture = true;
            }
            if let Some(shortcut) = next.shortcut {
                ui.label(shortcut.to_string());
                if ui.button("Clear").clicked() {
                    next.shortcut = None;
                }
            }
        });
        if next != self.saved {
            self.save(ui.ctx(), next);
        }
        if let Some(notice) = self.notice {
            ui.label(notice);
        }
    }
}

fn readout_settings(ui: &mut Ui, layout: &mut Layout) {
    ui.horizontal_wrapped(|ui| {
        for content in Content::ALL {
            ui.selectable_value(&mut layout.content, content, content.label());
        }
    });
    if layout.content != Content::Icon {
        ui.horizontal_wrapped(|ui| {
            for period in Period::ALL {
                ui.selectable_value(&mut layout.period, period, period.label());
            }
        });
    }
    if layout.content == Content::TokensAndCost {
        ui.checkbox(&mut layout.cost_first, "Show cost first");
    }
}

fn edge_dock_settings(ui: &mut Ui, settings: &mut DockSettings, screens: &[Screen]) {
    ui.heading("Edge Dock");
    ui.horizontal_wrapped(|ui| {
        for mode in DockMode::CHOICES {
            ui.selectable_value(&mut settings.mode, mode, mode.label());
        }
    });
    if settings.mode == DockMode::Off {
        return;
    }
    ui.horizontal(|ui| {
        ui.label("Screen edge");
        for edge in [Edge::Left, Edge::Right] {
            ui.selectable_value(&mut settings.edge, edge, edge.label());
        }
    });
    let selected = settings.display.map_or("Primary display", |id| {
        screens
            .iter()
            .find(|screen| screen.display.id == Some(id))
            .map_or("Saved display unavailable", |screen| screen.name.as_str())
    });
    eframe::egui::ComboBox::from_id_salt("edge-dock-display")
        .selected_text(selected)
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut settings.display, None, "Primary display");
            for screen in screens.iter().filter(|screen| screen.display.id.is_some()) {
                ui.selectable_value(&mut settings.display, screen.display.id, &screen.name);
            }
        });
    ui.add(
        eframe::egui::Slider::new(&mut settings.offset, 0..=100)
            .suffix("%")
            .text("Offset from top"),
    );
}

fn window_modes(ui: &mut Ui, name: &str, mode: &mut WindowMode) {
    ui.horizontal_wrapped(|ui| {
        ui.label(name);
        for value in [
            WindowMode::Floating,
            WindowMode::Normal,
            WindowMode::Desktop,
        ] {
            ui.selectable_value(mode, value, value.label());
        }
    });
}
