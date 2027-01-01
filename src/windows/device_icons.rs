//! The icon of a device: what kind of computer it is, or the kind chosen for it.

use super::atomic_file;
use crate::desktop_locale::phrase;
use crate::desktop_look::{Look, font, icons, marks, rows};
use crate::device_kind::{self, Kind};
use crate::profile_json;
use eframe::egui::{self, Align2, Color32, Context, Pos2, Rect, Ui, Vec2, vec2};
use eframe::emath::GuiRounding;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The kinds to choose from, in the order of the menu.
const CHOICES: [(Kind, &str); 7] = [
    (Kind::Desktop, "Desktop"),
    (Kind::Laptop, "Laptop"),
    (Kind::Mini, "Mini PC"),
    (Kind::Workstation, "Workstation"),
    (Kind::Linux, "Linux/WSL"),
    (Kind::Server, "Server"),
    (Kind::Cloud, "Cloud VM"),
];
const HUBS: usize = 128;
const DEVICES: usize = 256;

/// A device: the Hub that lists it, or none for this app, and its ID there.
#[derive(Clone, Copy)]
pub(super) struct Key<'a>(pub Option<u64>, pub &'a str);

impl Key<'_> {
    /// Its choice is the same wherever this computer is listed.
    pub(super) const THIS: Self = Self(None, "this");

    fn hub(self) -> String {
        self.0.map_or_else(|| "local".into(), |hub| hub.to_string())
    }
}

/// The chosen kinds by Hub and device. One from a newer version stays as it is.
type Chosen = BTreeMap<String, BTreeMap<String, String>>;

/// Every window reads the choices from here.
#[derive(Clone, Default)]
struct Shared {
    chosen: Arc<Chosen>,
    path: Arc<PathBuf>,
}

fn id() -> egui::Id {
    egui::Id::unique("device-icons")
}

fn shared(ctx: &Context) -> Shared {
    ctx.data(|data| data.get_temp(id())).unwrap_or_default()
}

pub(super) fn open(root: &Path, ctx: &Context) {
    let path = root.join("device-icons.json");
    let chosen = profile_json::read::<Chosen>(&path).unwrap_or_default();
    let shared = Shared {
        chosen: Arc::new(chosen),
        path: Arc::new(path),
    };
    ctx.data_mut(|data| data.insert_temp(id(), shared));
}

/// A computer that isn't known more exactly is shown as a desktop.
fn shown(kind: Kind) -> Kind {
    match kind {
        Kind::Computer => Kind::Desktop,
        kind => kind,
    }
}

/// The kind to show for a device that says it is a `detected` one.
pub(super) fn kind(ctx: &Context, device: Key<'_>, detected: Kind) -> Kind {
    let shared = shared(ctx);
    let chosen = || shared.chosen.get(&device.hub())?.get(device.1);
    shown(chosen().map_or(detected, |id| Kind::from_id(id)))
}

/// The kind of another computer, where only its ID is known. The first Hub with a choice for
/// that ID counts.
pub(super) fn peer(ctx: &Context, id: &str, detected: Kind) -> Kind {
    let shared = shared(ctx);
    let mut hubs = shared.chosen.iter().filter(|(hub, _)| *hub != "local");
    let chosen = hubs.find_map(|(_, devices)| devices.get(id));
    shown(chosen.map_or(detected, |id| Kind::from_id(id)))
}

pub(super) fn this(ctx: &Context) -> Kind {
    kind(ctx, Key::THIS, device_kind::host())
}

/// Keeps the choice for a device. The detected kind needs none.
fn choose(ctx: &Context, device: Key<'_>, kind: Kind, detected: Kind) -> std::io::Result<()> {
    let Shared { mut chosen, path } = shared(ctx);
    let hubs = Arc::make_mut(&mut chosen);
    let devices = hubs.entry(device.hub()).or_default();
    if kind == shown(detected) {
        devices.remove(device.1);
    } else {
        devices.insert(device.1.to_owned(), kind.id().to_owned());
    }
    hubs.retain(|_, devices| !devices.is_empty());
    if hubs.len() > HUBS || hubs.values().any(|devices| devices.len() > DEVICES) {
        return Err(std::io::ErrorKind::QuotaExceeded.into());
    }
    profile_json::recover(&path, profile_json::read::<Chosen>)?;
    atomic_file::write(&path, &serde_json::to_vec_pretty(&*chosen)?)?;
    ctx.data_mut(|data| data.insert_temp(id(), Shared { chosen, path }));
    ctx.request_repaint();
    Ok(())
}

pub(super) fn paint(ui: &Ui, kind: Kind, center: Pos2, size: f32, color: Color32) {
    let icon = match shown(kind) {
        Kind::Linux => return marks::paint_named(ui, "os-linux", center, size, color),
        Kind::Laptop => icons::LAPTOP,
        Kind::Mini => icons::MINI,
        Kind::Workstation => icons::WORKSTATION,
        Kind::Server => icons::SERVER,
        Kind::Cloud => icons::CLOUD,
        Kind::Computer | Kind::Desktop => icons::DEVICES,
    };
    let place = Rect::from_center_size(center, Vec2::splat(size));
    icons::paint(ui.painter(), icon, place, color);
}

/// The mark of the operating system in "Windows 11 · Widget v1", or a monitor for another one.
pub(super) fn paint_system(ui: &Ui, system: &str, center: Pos2, size: f32, color: Color32) {
    let starts = |names: &[&str]| {
        let name = |name: &&str| {
            system
                .get(..name.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(name))
        };
        names.iter().any(name)
    };
    let logo = if starts(&["macos", "mac os", "darwin"]) {
        "os-apple"
    } else if system.to_ascii_lowercase().contains("linux")
        || starts(&[
            "ubuntu", "debian", "fedora", "arch", "opensuse", "pop!_os", "nixos",
        ])
    {
        "os-linux"
    } else {
        let place = Rect::from_center_size(center, Vec2::splat(size));
        if !starts(&["windows"]) {
            return icons::paint(ui.painter(), icons::DEVICES, place, color);
        }
        // Four panes on whole pixels, with the gap between them half filled.
        let place = place.round_to_pixels(ui.pixels_per_point());
        let pane = Vec2::splat(place.width() * 0.4);
        let painter = ui.painter();
        painter.rect_filled(place, 0, color.gamma_multiply(0.7));
        for corner in [
            Align2::LEFT_TOP,
            Align2::RIGHT_TOP,
            Align2::LEFT_BOTTOM,
            Align2::RIGHT_BOTTOM,
        ] {
            let at = corner.pos_in_rect(&place);
            painter.rect_filled(corner.anchor_size(at, pane), 0, color);
        }
        return;
    };
    marks::paint_named(ui, logo, center, size, color);
}

/// The width of a [`menu`] that names the choice.
pub(super) fn menu_width(ui: &Ui, device: Key<'_>, detected: Kind) -> f32 {
    rows::menu_width(ui, title(ui, device, detected)) + 20.0
}

fn title(ui: &Ui, device: Key<'_>, detected: Kind) -> &'static str {
    let now = kind(ui.ctx(), device, detected);
    let title = CHOICES.iter().find(|(kind, _)| *kind == now);
    phrase(ui, title.expect("Kind").1)
}

/// The menu with the kinds. A `named` one says the kind beside its icon.
pub(super) fn menu(ui: &mut Ui, device: Key<'_>, detected: Kind, name: &str, named: bool) {
    let look = Look::of(ui);
    let now = kind(ui.ctx(), device, detected);
    let title = title(ui, device, detected);
    let width = if named {
        menu_width(ui, device, detected)
    } else {
        42.0
    };
    let salt = ("device-icon", device.hub(), device.1);
    // The icon has its place before the name.
    let mut text = egui::text::LayoutJob::default();
    if named {
        let style = egui::TextFormat::simple(egui::TextStyle::Body.resolve(ui.style()), look.text);
        text.append(title, 18.0, style);
    }
    let mut chosen = None;
    let menu = rows::combo(salt, text).width(width).truncate();
    let menu = menu.show_ui(ui, |ui| {
        ui.set_min_width(180.0);
        for (kind, label) in CHOICES {
            let row = egui::Button::selectable(kind == now, "");
            let row = ui.add_sized(vec2(ui.available_width(), 26.0), row);
            let note = match detected {
                Kind::Computer if kind == Kind::Desktop => Some("Default"),
                _ if kind == detected => Some("Detected"),
                _ => None,
            };
            let (label, note) = (phrase(ui, label), note.map(|note| phrase(ui, note)));
            row.widget_info(|| {
                let label = note.map_or(label.into(), |note| format!("{label} · {note}"));
                egui::WidgetInfo::selected(egui::Role::Button, true, kind == now, label)
            });
            let inside = row.rect.shrink2(vec2(8.0, 0.0));
            let mark = inside.left_center() + vec2(6.0, 0.0);
            paint(ui, kind, mark, 12.0, look.text);
            let (at, size) = (inside.left_center() + vec2(20.0, 0.0), font(ui, 12.0));
            ui.painter()
                .text(at, Align2::LEFT_CENTER, label, size, look.text);
            if let Some(note) = note {
                let (at, size) = (inside.right_center(), font(ui, 10.0));
                ui.painter()
                    .text(at, Align2::RIGHT_CENTER, note, size, look.muted);
            }
            if row.clicked() {
                chosen = Some(kind);
                ui.close();
            }
        }
    });
    let button = menu.response;
    let left = button.rect.left() + if named { 14.0 } else { 11.0 };
    let mark = egui::pos2(left, button.rect.center().y);
    paint(ui, now, mark, 12.0, look.text);
    ui.ctx().accesskit_node_builder(button.id, |node| {
        node.set_label(name.to_owned());
        node.set_value(title.to_owned());
    });
    let failed = button.id.with("failed");
    if let Some(kind) = chosen {
        let kept = choose(ui.ctx(), device, kind, detected).is_ok();
        ui.data_mut(|data| data.insert_temp(failed, !kept));
    }
    if ui.data(|data| data.get_temp(failed).unwrap_or(false)) {
        let sorry = phrase(ui, "Could not save appearance. Try again.");
        ui.colored_label(ui.visuals().error_fg_color, sorry);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_is_kept_until_the_detected_kind_is_chosen_again() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let path = root.path().join("device-icons.json");
        let old = r#"{"local":{"this":"tablet"},"7":{"a":"server"}}"#;
        std::fs::write(&path, old).unwrap();
        open(root.path(), &ctx);
        // A kind from a newer version is a desktop here and stays in the file.
        assert_eq!(kind(&ctx, Key::THIS, Kind::Laptop), Kind::Desktop);
        assert_eq!(kind(&ctx, Key(Some(7), "a"), Kind::Computer), Kind::Server);
        assert_eq!(kind(&ctx, Key(Some(8), "a"), Kind::Computer), Kind::Desktop);
        assert_eq!(kind(&ctx, Key(Some(8), "a"), Kind::Mini), Kind::Mini);

        let other = Key(Some(8), "a");
        choose(&ctx, other, Kind::Cloud, Kind::Computer).unwrap();
        assert_eq!(kind(&ctx, other, Kind::Computer), Kind::Cloud);
        let next = Context::default();
        open(root.path(), &next);
        assert_eq!(kind(&next, other, Kind::Computer), Kind::Cloud);
        assert!(std::fs::read_to_string(&path).unwrap().contains("tablet"));

        choose(&next, other, Kind::Desktop, Kind::Computer).unwrap();
        choose(&next, Key::THIS, Kind::Laptop, Kind::Laptop).unwrap();
        let kept: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(kept, serde_json::json!({"7": {"a": "server"}}));
    }

    #[test]
    fn an_unreadable_file_is_kept_beside_the_next_one() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("device-icons.json"), "{").unwrap();
        let ctx = Context::default();
        open(root.path(), &ctx);
        choose(&ctx, Key::THIS, Kind::Mini, Kind::Computer).unwrap();
        let kept = root.path().join("device-icons.unreadable-1.json");
        assert_eq!(std::fs::read_to_string(kept).unwrap(), "{");
    }

    #[test]
    fn a_choice_that_cannot_be_saved_does_not_count() {
        let ctx = Context::default();
        assert!(choose(&ctx, Key::THIS, Kind::Cloud, Kind::Laptop).is_err());
        assert_eq!(kind(&ctx, Key::THIS, Kind::Laptop), Kind::Laptop);
    }
}
