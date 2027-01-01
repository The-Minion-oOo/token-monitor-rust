//! What the Edge Dock shows of the monitor, put together once for each reading.

use super::charts::{Chart, Plot};
use super::facts::{Facts, Identity, display_name};
use super::{Metric, amount, look, panel, percent, size};
use crate::desktop_locale::Language;
use crate::desktop_look::marks::Mark;
use crate::system_monitor::service::{Monitor, Need};
use crate::system_monitor::{Field, Process, Reading};
use crate::windows::edge_dock::{Kind, Line, Meter};
use eframe::egui::{ColorImage, Context};
use std::collections::BTreeMap;
use std::sync::Arc;

/// A program that keeps this computer busy.
#[derive(Clone, Debug, PartialEq)]
struct Top {
    name: String,
    value: f64,
    icon: Option<Arc<ColorImage>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::windows) struct View {
    /// The name of this computer.
    own: String,
    local: Option<Reading>,
    history: Vec<Reading>,
    /// The busiest programs by processor, memory and what they read.
    top: [Vec<Top>; 3],
    /// The other devices with their names and the age of their readings in seconds.
    others: Vec<(String, i64, Reading)>,
}

/// Looks at the monitor while the Dock can be seen.
#[derive(Default)]
pub(in crate::windows) struct Watch {
    facts: Facts,
    /// The names of the other devices, read again when an unknown one comes.
    names: BTreeMap<String, String>,
    view: Arc<View>,
}

impl Watch {
    pub(in crate::windows) fn view(&self) -> Arc<View> {
        Arc::clone(&self.view)
    }

    /// Returns whether there is something new. `names` tells the names of the devices.
    pub(in crate::windows) fn follow(
        &mut self,
        ctx: &Context,
        monitor: &Monitor,
        need: Need,
        own: &str,
        names: impl FnOnce() -> BTreeMap<String, String>,
    ) -> bool {
        self.facts.follow();
        let found = look(monitor, ctx, "dock", need, |state| {
            let local = state.local().cloned();
            let history = state.history(state.device());
            let end = local.as_ref().map_or(0, |local| local.at);
            let recent = history.into_iter().flatten();
            let recent = recent.filter(|row| row.at >= end - 65_000).cloned();
            let now = chrono::Utc::now().timestamp_millis();
            let others = state.remote().map(|(id, reading)| {
                let age = (now - reading.at).max(0) / 1000;
                (id.to_owned(), age, reading.clone())
            });
            let others: Vec<_> = if need.fleet {
                others.collect()
            } else {
                Vec::new()
            };
            (
                local,
                recent.collect(),
                others,
                Arc::clone(&state.processes),
            )
        });
        let Some((local, history, mut others, processes)) = found else {
            let had = *self.view != View::default();
            *self = Self::default();
            return had;
        };
        if others.iter().any(|(id, ..)| !self.names.contains_key(id)) {
            self.names = names();
            for (id, ..) in &others {
                self.names.entry(id.clone()).or_insert_with(|| id.clone());
            }
        }
        for (name, ..) in &mut others {
            name.clone_from(&self.names[name.as_str()]);
        }
        let fields = [Field::Cpu, Field::Ram, Field::Read];
        let top = fields.map(|field| busiest(&processes, field));
        let wanted = top.iter().flatten().map(|process| (*process).clone());
        self.facts.ask(ctx, None, wanted, [false; 2]);
        let top = top.map(|top| {
            let fields = top.into_iter().map(|process| {
                let icon = self.facts.icon(Identity::of(process));
                (process, icon.cloned().flatten().map(Arc::new))
            });
            fields.collect::<Vec<_>>()
        });
        let mut top = top.into_iter().zip(fields).map(|(top, field)| {
            let rows = top.into_iter().map(|(process, icon)| Top {
                name: display_name(process),
                value: process.get(field).unwrap_or_default(),
                icon,
            });
            rows.collect()
        });
        let view = View {
            own: own.to_owned(),
            local,
            history,
            top: std::array::from_fn(|_| top.next().unwrap_or_default()),
            others,
        };
        let new = view != *self.view;
        if new {
            self.view = Arc::new(view);
        }
        new
    }
}

/// The two that do the most.
fn busiest(processes: &[Process], field: Field) -> Vec<&Process> {
    let mut rows: Vec<_> = processes
        .iter()
        .filter(|process| process.get(field).is_some_and(|value| value > 0.0))
        .collect();
    rows.sort_by(|a, b| {
        let value = |process: &Process| process.get(field).unwrap_or_default();
        value(b).total_cmp(&value(a))
    });
    rows.truncate(2);
    rows
}

impl View {
    /// The short value on the rail, and how far its ring is filled.
    pub(in crate::windows) fn rail(&self, metric: Metric) -> (String, Option<f64>) {
        let Some(local) = &self.local else {
            return ("—".to_owned(), None);
        };
        let (field, second) = metric.fields();
        let share = if second.is_some() {
            // The most of the last minute fills it.
            let values = self.history.iter().filter_map(|row| row.get(field));
            let most = values.fold(1.0, f64::max);
            local.get(field).map(|value| value / most * 100.0)
        } else {
            percent(metric, local)
        };
        (amount(field, local.get(field), true), share)
    }

    /// How many devices tell how busy they are.
    pub(in crate::windows) fn devices(&self) -> usize {
        usize::from(self.local.is_some()) + self.others.len()
    }

    /// The rows of the card of a metric.
    pub(in crate::windows) fn card(&self, metric: Metric, language: Language) -> Vec<Line> {
        let word = |text| language.phrase(text).to_owned();
        let Some(local) = &self.local else {
            return vec![word("Unavailable").into()];
        };
        let ink = metric.ink(true);
        if metric == Metric::Storage {
            let Some([total, free]) = local.storage else {
                return vec![word("Unavailable").into()];
            };
            let bar = Line {
                kind: Kind::Bar,
                meter: Some(Meter {
                    left: None,
                    shown: percent(metric, local).unwrap_or_default(),
                    color: Some(ink),
                    quiet: false,
                }),
                ..Line::default()
            };
            let used = format!("{} {} / {}", word("Used"), size(total - free), size(total));
            let rest = format!("{} {}", word("Available"), size(free));
            return vec![
                bar,
                Line::caption(used, String::new()),
                Line::caption(rest, String::new()),
            ];
        }
        let (field, second) = metric.fields();
        let value = |field| amount(field, local.get(field), false);
        let mut amounts = Line {
            kind: Kind::Amounts,
            ..Line::default()
        };
        if let Some((other, [name, other_name])) = second {
            amounts.pairs = vec![
                (word(name), value(field), Some(ink)),
                (
                    word(other_name),
                    value(other),
                    Some(super::second_ink(true)),
                ),
            ];
        } else {
            amounts.pairs = vec![(String::new(), value(field), None)];
            if metric == Metric::Memory {
                amounts.note = format!("/ {}", amount(field, Some(local.total), false));
            }
        }
        let chart = Chart {
            history: &self.history,
            minutes: 1,
            own: true,
            moves: false,
            glide: 1.0,
        };
        let plot = Line {
            kind: Kind::Plot,
            plot: Some(chart.plot(metric, language)),
            ..Line::default()
        };
        let read = |field| self.history.iter().filter_map(move |row| row.get(field));
        let average = |field| {
            let count = read(field).count();
            (count > 0).then(|| read(field).sum::<f64>() / count as f64)
        };
        let mut stats = Vec::new();
        let mut stat = |name, value| stats.push((name, amount(field, value, false), None));
        if let Some((other, names)) = second {
            for (field, name) in [field, other].into_iter().zip(names) {
                let name = format!("{} · {}", word("Average"), word(name));
                stat(name, average(field));
            }
        } else {
            stat(word("Average"), average(field));
            stat(word("Peak"), read(field).reduce(f64::max));
        }
        if metric == Metric::Memory {
            stat(word("Available"), Some(local.total - local.ram));
        }
        let stats = Line {
            kind: Kind::Stats,
            pairs: stats,
            ..Line::default()
        };
        let mut rows = vec![amounts, plot, stats];
        let top = match metric {
            Metric::Cpu => &self.top[0],
            Metric::Memory => &self.top[1],
            Metric::Disk => &self.top[2],
            Metric::Gpu | Metric::Network | Metric::Storage => return rows,
        };
        let quiet = |text| Line {
            kind: Kind::Quiet,
            ..word(text).into()
        };
        // Windows counts what a program reads from anywhere.
        if metric == Metric::Disk && cfg!(windows) {
            rows.push(quiet("I/O read"));
        }
        if top.is_empty() {
            rows.push(quiet("Waiting for readings"));
        }
        let most = top.first().map_or(1.0, |first| first.value);
        rows.extend(top.iter().map(|top| {
            let (mark, sign) = match panel::stand_in(&top.name) {
                Ok(tool) => (Some(Mark::Tool(tool)), String::new()),
                Err(sign) => (None, sign),
            };
            Line {
                kind: Kind::Task,
                icon: top.icon.clone(),
                mark,
                note: sign,
                value: amount(field, Some(top.value), false),
                meter: Some(Meter {
                    left: None,
                    shown: top.value / most * 100.0,
                    color: Some(ink),
                    quiet: false,
                }),
                ..top.name.clone().into()
            }
        }));
        rows
    }

    /// The rows of the card with all devices.
    pub(in crate::windows) fn fleet(&self, language: Language) -> Vec<Line> {
        let own = self.local.as_ref().map(|local| {
            let here = language.phrase("This device").to_owned();
            (self.own.clone(), here, local)
        });
        let others = self
            .others
            .iter()
            .map(|(name, age, reading)| (name.clone(), format!("{age} s"), reading));
        let mut rows = Vec::new();
        for (name, status, reading) in own.into_iter().chain(others) {
            rows.push(Line {
                kind: Kind::Device,
                value: status,
                ..name.into()
            });
            let values = Metric::ALL.map(|metric| {
                let field = metric.fields().0;
                (metric, amount(field, reading.get(field), true))
            });
            rows.push(Line {
                kind: Kind::Strip,
                strip: values.into(),
                ..Line::default()
            });
        }
        if rows.is_empty() {
            rows.push(language.phrase("Unavailable").to_owned().into());
        }
        rows
    }
}

impl Metric {
    /// The colour on the Dock, which is the one for dark grounds in every theme.
    pub(in crate::windows) fn dock_ink(self) -> eframe::egui::Color32 {
        self.ink(true)
    }

    /// Whether its card lists the busiest programs.
    pub(in crate::windows) fn has_programs(self) -> bool {
        matches!(self, Self::Cpu | Self::Memory | Self::Disk)
    }

    pub(in crate::windows) fn logo(self) -> &'static str {
        self.mark()
    }
}

/// The line of a card.
pub(in crate::windows) type CardPlot = Plot;

#[cfg(test)]
pub(in crate::windows) mod tests {
    use super::*;

    fn reading(at: i64, received: f64) -> Reading {
        Reading {
            at,
            cpu: Some(40.0),
            ram: 4.0 * 1_073_741_824.0,
            total: 8.0 * 1_073_741_824.0,
            received: Some(received),
            sent: Some(10.0),
            storage: Some([2e12, 5e11]),
            ..Reading::default()
        }
    }

    pub(in crate::windows) fn view() -> View {
        View {
            own: "laptop".into(),
            local: Some(reading(2000, 500.0)),
            history: vec![reading(1000, 2000.0), reading(2000, 500.0)],
            top: [
                vec![Top {
                    name: "cargo".into(),
                    value: 30.0,
                    icon: None,
                }],
                Vec::new(),
                Vec::new(),
            ],
            others: vec![("tower".into(), 4, reading(0, 1.0))],
        }
    }

    #[test]
    fn the_rail_has_short_values_and_a_share() {
        let view = view();
        assert_eq!(view.rail(Metric::Cpu), ("40%".into(), Some(40.0)));
        assert_eq!(view.rail(Metric::Memory), ("4G".into(), Some(50.0)));
        assert_eq!(view.rail(Metric::Network), ("500B".into(), Some(25.0)));
        assert_eq!(view.rail(Metric::Gpu), ("—".into(), None));
        assert_eq!(View::default().rail(Metric::Cpu), ("—".into(), None));
        assert_eq!((view.devices(), View::default().devices()), (2, 0));
    }

    #[test]
    fn a_card_has_the_line_the_figures_and_the_busiest_programs() {
        let words = |rows: &[Line]| -> Vec<_> { rows.iter().map(Line::whole).collect() };
        let language = Language::English;
        let cpu = view().card(Metric::Cpu, language);
        let expected = [
            "40%",
            "100% · Now",
            "Average 40% · Peak 40%",
            "cargo · 30% · ›_",
        ];
        assert_eq!(words(&cpu), expected);
        let memory = words(&view().card(Metric::Memory, language));
        assert_eq!(memory[0], "4 GiB · / 8 GiB");
        assert!(memory[2].ends_with("Available 4 GiB"));
        assert_eq!(memory[3..], ["Waiting for readings"]);
        let network = words(&view().card(Metric::Network, language));
        assert_eq!(network[0], "Download 500 B/s · Upload 10 B/s");
        let averages = "Average · Download 1.2 KB/s · Average · Upload 10 B/s";
        assert_eq!(network[2..], [averages]);
        let storage = words(&view().card(Metric::Storage, language));
        assert_eq!(storage[1..], ["Used 1500 GB / 2000 GB", "Available 500 GB"]);
        assert_eq!(view().rail(Metric::Storage), ("75%".into(), Some(75.0)));
        assert_eq!(
            words(&View::default().card(Metric::Cpu, language)),
            ["Unavailable"]
        );
        let fleet = view().fleet(language);
        let expected = ["laptop · This device", "40% 4G — 75% 500B —", "tower · 4 s"];
        assert_eq!(words(&fleet)[..3], expected);
        assert_eq!(fleet[1].strip.len(), 6);
    }
}
