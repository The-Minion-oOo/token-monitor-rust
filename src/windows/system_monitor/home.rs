//! The monitor on Home: three shares with the last minute, what goes over the network and the
//! disk, and how full the disk is.

use super::{Metric, Spark, amount, cut, look, on_line, percent, put, size};
use crate::desktop_locale::phrase;
use crate::desktop_look::{Look, bold, font};
use crate::system_monitor::Field;
use crate::system_monitor::service::{Monitor, Need};
use crate::windows::appearance::Palette;
use crate::windows::home::{section_open, usage_lines};
use eframe::egui::{Align2, Rect, Stroke, Ui, pos2, vec2};

const GAP: f32 = 14.0;

/// Returns true to open the monitor in the Dashboard.
pub(in crate::windows) fn show(ui: &mut Ui, monitor: &Monitor) -> bool {
    let need = Need {
        io: true,
        ..Need::default()
    };
    let history = look(monitor, ui.ctx(), "home", need, |state| {
        let local = state.local()?;
        let from = local.at - 62_000;
        let history = state.history(state.device())?;
        let recent = history.iter().skip_while(|row| row.at < from);
        Some(recent.cloned().collect::<Vec<_>>())
    });
    let panel = ui.vertical(|ui| {
        usage_lines::heading_line(ui, |ui| {
            let title = bold(ui, phrase(ui, "System").to_uppercase());
            ui.label(title.color(ui.visuals().strong_text_color()));
        });
        let quiet = Palette::workspace(ui).secondary;
        let history = history.flatten().unwrap_or_default();
        let Some(reading) = history.last() else {
            usage_lines::empty(ui, phrase(ui, "Unavailable"));
            return;
        };
        let small = font(ui, 11.0);
        let text = Look::of(ui).text;
        let width = (ui.available_width() - 2.0 * GAP) / 3.0;
        let column = |row: Rect, index: usize| {
            let left = row.left() + index as f32 * (width + GAP);
            Rect::from_min_size(pos2(left, row.top()), vec2(width, row.height()))
        };
        let (_, row) = ui.allocate_space(vec2(ui.available_width(), 68.0));
        let metrics = [Metric::Cpu, Metric::Memory, Metric::Gpu];
        for (index, metric) in metrics.into_iter().enumerate() {
            let place = column(row, index);
            let name = cut(ui, phrase(ui, metric.name()), small.clone(), quiet, width);
            put(ui, place.min, Align2::LEFT_TOP, name);
            let share = amount(Field::Cpu, percent(metric, reading), false);
            let share = cut(ui, &share, font(ui, 18.0), text, width);
            on_line(ui, place.min + vec2(0.0, 34.0), share);
            let plot = place.with_min_y(place.bottom() - 26.0);
            let line = Stroke::new(1.0, Look::of(ui).line(0.08));
            ui.painter().hline(plot.x_range(), plot.bottom(), line);
            let spark = Spark {
                ink: quiet,
                width: 1.25,
                filled: true,
                fades: false,
                far: 3000,
            };
            spark.draw(ui, plot, &history, |row| percent(metric, row));
        }
        // Where a direction and its figure don't fit beside each other, they are two lines.
        let pairs = [
            (
                Metric::Network,
                [(Field::Received, "Download"), (Field::Sent, "Upload")],
            ),
            (
                Metric::Disk,
                [(Field::Read, "Read"), (Field::Written, "Write")],
            ),
        ];
        let pairs = pairs.map(|(metric, sides)| {
            let sides = sides.map(|(field, name)| (name, amount(field, reading.get(field), false)));
            (metric, sides)
        });
        let free = reading.storage.map(|[_, free]| size(free));
        let storage = [
            (
                "Used",
                amount(Field::Storage, reading.get(Field::Storage), false),
            ),
            ("Available", free.unwrap_or_else(|| "—".to_owned())),
        ];
        let pairs = pairs.into_iter().chain([(Metric::Storage, storage)]);
        let pairs = pairs.map(|(metric, sides)| {
            let sides = sides.map(|(name, value)| {
                let name = cut(ui, phrase(ui, name), font(ui, 10.0), quiet, width);
                (name, cut(ui, &value, small.clone(), text, width))
            });
            (metric, sides)
        });
        let pairs: Vec<_> = pairs.collect();
        let stacked = pairs
            .iter()
            .flat_map(|(_, sides)| sides)
            .any(|(name, value)| {
                // The figure of the next moment may be longer.
                name.size().x + value.size().x.max(49.0) + 6.0 > width
            });
        ui.add_space(10.0 - ui.spacing().item_spacing.y);
        for (metric, sides) in pairs {
            let height = if stacked { 27.0 } else { 14.0 };
            let (_, row) = ui.allocate_space(vec2(ui.available_width(), height));
            let middle = row.top() + 7.0;
            let name = cut(ui, phrase(ui, metric.name()), small.clone(), quiet, width);
            put(ui, pos2(row.left(), middle), Align2::LEFT_CENTER, name);
            for (index, (name, value)) in sides.into_iter().enumerate() {
                let place = column(row, index + 1);
                put(ui, pos2(place.left(), middle), Align2::LEFT_CENTER, name);
                if stacked {
                    let at = pos2(place.left(), middle + 13.0);
                    put(ui, at, Align2::LEFT_CENTER, value);
                } else {
                    let at = pos2(place.right(), middle);
                    put(ui, at, Align2::RIGHT_CENTER, value);
                }
            }
            ui.add_space(10.0 - ui.spacing().item_spacing.y);
        }
    });
    let label = phrase(ui, "System monitor");
    section_open(ui, panel.response.rect, "home-system", label)
}
