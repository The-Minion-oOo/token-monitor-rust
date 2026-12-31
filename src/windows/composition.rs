//! A composed readout for the floating bubble and the tray icon: the saved
//! items, their settings, and the parts to draw from the app's readings.

pub(super) mod draw;

use crate::desktop_locale::{fill, phrase};
use crate::desktop_look::marks;
use crate::desktop_look::rows::{self, choices, menu, note};
pub(super) use draw::{Look, Picture, fit, picture};

use super::{
    appearance::Palette,
    bubble::TokenPeriod,
    currency,
    limit_readings::{self, AccountChoice, Choice, Provider, Quota, Window},
    limit_settings, ordered_rows,
    surface_facts::{self, Facts, period_name},
};
use crate::usage::Tool;
use chrono::{DateTime, TimeDelta, Utc};
use eframe::egui::{self, Ui};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

pub(super) const MAX_ITEMS: usize = 12;
const MAX_TEXT: usize = 40;
const MISSING: &str = "--";

/// The displays that replace the text with a drawing.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Drawn {
    Limits,
    LiveRate,
    SessionBars,
    WeeklyBars,
    FirstBars,
    LowestBars,
    Custom,
}

impl Drawn {
    pub(super) const PRESETS: [(Self, &str); 6] = [
        (
            Self::Limits,
            "Limits: first two tools' primary quotas (12% · 34%)",
        ),
        (Self::LiveRate, "Live rate (tok/s)"),
        (Self::SessionBars, "Limit bars: lowest session remaining"),
        (Self::WeeklyBars, "Limit bars: lowest weekly remaining"),
        (
            Self::FirstBars,
            "Limit bars: first two tools' primary quotas",
        ),
        (Self::LowestBars, "Limit bars: lowest remaining limit"),
    ];

    pub(super) fn shows_usage(self, items: &[Item]) -> bool {
        self == Self::Custom
            && items.iter().any(|item| {
                item.shown_rows()
                    .iter()
                    .any(|row| matches!(row.metric, Metric::Tokens | Metric::Cost))
            })
    }

    /// The Codex quota, the Claude quota and the live rate, when it shows them.
    pub(super) fn wants(self, items: &[Item]) -> [bool; 3] {
        match self {
            Self::LiveRate => [false, false, true],
            Self::Custom => items.iter().fold([false; 3], |mut wanted, item| {
                if item.follows_usage() {
                    return wanted;
                }
                for row in item.shown_rows() {
                    let limits = |provider| {
                        row.metric.is_limit() && row.provider.is_none_or(|own| own == provider)
                    };
                    wanted[0] |= limits(Provider::CODEX);
                    wanted[1] |= limits(Provider::CLAUDE);
                    wanted[2] |= row.metric == Metric::LiveRate;
                }
                wanted
            }),
            _ => [true, true, false],
        }
    }
}

/// Reads a saved display and ignores one from a newer version.
pub(super) fn known_drawn<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Drawn>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(Drawn::deserialize(value).ok())
}

pub(super) fn read_items<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<Item>>, D::Error> {
    Ok(surface_facts::known_items(deserializer)?.map(normalized))
}

/// A layout that was never edited shows the app icon.
pub(super) fn first_items() -> Vec<Item> {
    vec![Item::new(Style::AppIcon)]
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Style {
    AppIcon,
    ToolIcon,
    SingleBar,
    DoubleBar,
    DoublePercent,
    DoubleReset,
    Percent,
    PercentReset,
    Reset,
    Tokens,
    Cost,
    Balance,
    LiveRate,
    DoubleInfo,
    CustomText,
    DoubleCustomText,
    Spacer,
    Dot,
}

impl Style {
    const GROUPS: [(&str, &[(Self, &str)]); 4] = [
        (
            "Icons",
            &[
                (Self::AppIcon, "Token Monitor icon"),
                (Self::ToolIcon, "AI tool icon"),
            ],
        ),
        (
            "Quota",
            &[
                (Self::SingleBar, "Single quota bar"),
                (Self::DoubleBar, "Double quota bar"),
                (Self::DoublePercent, "Double percentage"),
                (Self::DoubleReset, "Double reset time"),
            ],
        ),
        (
            "Text",
            &[
                (Self::Percent, "Percentage"),
                (Self::PercentReset, "Percentage + reset"),
                (Self::Reset, "Reset time"),
                (Self::Tokens, "Tokens"),
                (Self::Cost, "Cost"),
                (Self::LiveRate, "Live token rate"),
                (Self::Balance, "Balance"),
                (Self::DoubleInfo, "Two-line information"),
                (Self::CustomText, "Custom text"),
                (Self::DoubleCustomText, "Double custom text"),
            ],
        ),
        (
            "Spacing",
            &[(Self::Spacer, "Spacer"), (Self::Dot, "Separator dot")],
        ),
    ];

    fn label(self) -> &'static str {
        Self::GROUPS
            .iter()
            .flat_map(|(_, styles)| *styles)
            .find(|(style, _)| *style == self)
            .map_or("", |(_, label)| label)
    }

    fn is_double(self) -> bool {
        matches!(
            self,
            Self::DoubleBar
                | Self::DoublePercent
                | Self::DoubleReset
                | Self::DoubleInfo
                | Self::DoubleCustomText
        )
    }

    fn is_text(self) -> bool {
        !matches!(
            self,
            Self::AppIcon
                | Self::ToolIcon
                | Self::SingleBar
                | Self::DoubleBar
                | Self::Spacer
                | Self::Dot
        )
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Metric {
    PercentReset,
    Reset,
    Tokens,
    Cost,
    Balance,
    LiveRate,
    Text,
    #[default]
    #[serde(other)]
    Percent,
}

impl Metric {
    const ALL: [(Self, &str); 7] = [
        (Self::Percent, "Percentage"),
        (Self::PercentReset, "Percentage + reset"),
        (Self::Reset, "Reset time"),
        (Self::Tokens, "Tokens"),
        (Self::Cost, "Cost"),
        (Self::Balance, "Balance"),
        (Self::LiveRate, "Live token rate"),
    ];

    fn is_limit(self) -> bool {
        matches!(
            self,
            Self::Percent | Self::PercentReset | Self::Reset | Self::Balance
        )
    }
}

/// Which tool an icon without a fixed one shows.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Rule {
    Recent,
    Tokens,
    Cost,
    #[default]
    #[serde(other)]
    LowestLimit,
}

/// Which row names the icon beside bars and two-line text.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum RowIcon {
    Second,
    App,
    None,
    #[default]
    #[serde(other)]
    First,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Typeface {
    Condensed,
    MenuBar,
    Mono,
    #[default]
    #[serde(other)]
    Normal,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Align {
    Left,
    Right,
    #[default]
    #[serde(other)]
    Automatic,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Size {
    Narrow,
    Wide,
    #[default]
    #[serde(other)]
    Regular,
}

/// `Follow` uses the Used or Remaining choice in AI Tool Limits.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Value {
    Remaining,
    Used,
    #[default]
    #[serde(other)]
    Follow,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Row {
    metric: Metric,
    /// `None` follows the provider with the least left.
    provider: Option<Provider>,
    account: AccountChoice,
    window: Choice,
    value: Value,
    period: TokenPeriod,
    /// Only the usage of the tool that was active last.
    recent: bool,
    full_cost: bool,
    decimals: Option<u8>,
    per_minute: bool,
    rate_all_devices: bool,
    text: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Item {
    style: Style,
    #[serde(default)]
    icon: RowIcon,
    #[serde(default)]
    rule: Rule,
    #[serde(default)]
    typeface: Typeface,
    #[serde(default)]
    align: Align,
    #[serde(default)]
    size: Size,
    #[serde(default)]
    rows: [Row; 2],
}

impl Item {
    /// What the editor adds: it shows what is left and counts every device, until changed.
    fn added(style: Style) -> Self {
        let mut item = Self::new(style);
        for row in &mut item.rows {
            row.value = Value::Remaining;
            row.rate_all_devices = true;
        }
        item
    }

    fn new(style: Style) -> Self {
        let mut rows = [Row::default(), Row::default()];
        match style {
            Style::DoubleInfo => rows[1].metric = Metric::Reset,
            Style::CustomText | Style::DoubleCustomText => {
                rows.iter_mut().for_each(|row| row.text = "Text".into());
            }
            _ => rows[1].window = Choice::Secondary,
        }
        let mut item = Self {
            style,
            icon: RowIcon::default(),
            rule: Rule::default(),
            typeface: Typeface::default(),
            align: Align::default(),
            size: Size::default(),
            rows,
        };
        item.normalize();
        item
    }

    /// Every style but two-line information fixes what its rows show.
    fn normalize(&mut self) {
        let metric = match self.style {
            Style::DoubleInfo => None,
            Style::DoubleReset | Style::Reset => Some(Metric::Reset),
            Style::PercentReset => Some(Metric::PercentReset),
            Style::Tokens => Some(Metric::Tokens),
            Style::Cost => Some(Metric::Cost),
            Style::Balance => Some(Metric::Balance),
            Style::LiveRate => Some(Metric::LiveRate),
            Style::CustomText | Style::DoubleCustomText => Some(Metric::Text),
            _ => Some(Metric::Percent),
        };
        for row in &mut self.rows {
            row.metric = metric.unwrap_or(row.metric);
            row.decimals = row.decimals.map(|digits| digits.min(4));
            if row.text.chars().any(char::is_control) || row.text.chars().count() > MAX_TEXT {
                row.text = clean(&row.text);
            }
        }
    }

    /// An icon that shows the tool of some usage, not of a limit.
    fn follows_usage(&self) -> bool {
        self.style == Style::ToolIcon
            && self.rows[0].provider.is_none()
            && self.rule != Rule::LowestLimit
    }

    /// The rows that read something.
    fn shown_rows(&self) -> &[Row] {
        match self.style {
            Style::AppIcon | Style::Spacer | Style::Dot => &[],
            style if style.is_double() => &self.rows,
            _ => &self.rows[..1],
        }
    }

    fn options(&mut self, ui: &mut Ui, quotas: &[Quota]) {
        let style = self.style;
        match style {
            Style::AppIcon => (),
            Style::Spacer | Style::Dot => {
                let sizes = [
                    (Size::Narrow, "Narrow"),
                    (Size::Regular, "Regular"),
                    (Size::Wide, "Wide"),
                ];
                choices(ui, "Spacing", &mut self.size, &sizes);
            }
            _ => {
                let double = style.is_double();
                for (index, row) in self
                    .rows
                    .iter_mut()
                    .take(1 + usize::from(double))
                    .enumerate()
                {
                    if double {
                        let title = if style == Style::DoubleBar {
                            "Bar {number}"
                        } else {
                            "Value {number}"
                        };
                        note(ui, fill(ui, title, &[("number", &(index + 1))]));
                    }
                    let rule = (style == Style::ToolIcon).then_some(&mut self.rule);
                    ui.push_id(index, |ui| row.options(ui, style, rule, quotas));
                }
            }
        }
        if style == Style::SingleBar || (style.is_double() && style != Style::DoubleCustomText) {
            let tool = |number: u8| fill(ui, "Value {number} AI tool", &[("number", &number)]);
            let [first, second] = [tool(1), tool(2)];
            let first = if style.is_double() {
                &first
            } else {
                "AI tool icon"
            };
            let icons = [
                (RowIcon::First, first),
                (RowIcon::Second, &second),
                (RowIcon::App, "Token Monitor"),
                (RowIcon::None, "No icon"),
            ];
            let single =
                |(icon, _): &(RowIcon, &str)| style.is_double() || *icon != RowIcon::Second;
            let icons: Vec<_> = icons.into_iter().filter(single).collect();
            choices(ui, "Icon", &mut self.icon, &icons);
        }
        if style.is_text() {
            if style.is_double() {
                let sides = [
                    (Align::Automatic, "Automatic"),
                    (Align::Left, "Left"),
                    (Align::Right, "Right"),
                ];
                choices(ui, "Alignment", &mut self.align, &sides);
            }
            let faces = [
                (Typeface::Normal, "Standard"),
                (Typeface::Condensed, "Condensed"),
                (Typeface::MenuBar, "Menu bar"),
                (Typeface::Mono, "Compact mono"),
            ];
            choices(ui, "Typeface", &mut self.typeface, &faces);
        }
        self.normalize();
    }
}

pub(super) fn pick<T: Copy + PartialEq>(
    ui: &mut Ui,
    label: &str,
    value: &mut T,
    all: &[(T, &'static str)],
) {
    let name = all.iter().find(|(item, _)| item == value);
    let name = name.map_or(all[0].1, |(_, name)| name);
    if let Some(index) = menu(ui, label, name, all.iter().map(|(_, name)| *name)) {
        *value = all[index].0;
    }
}

impl Row {
    /// `rule` is the one of an icon.
    fn options(&mut self, ui: &mut Ui, style: Style, rule: Option<&mut Rule>, quotas: &[Quota]) {
        if style == Style::DoubleInfo {
            pick(ui, "Format", &mut self.metric, &Metric::ALL);
        }
        match self.metric {
            Metric::Text => {
                let text = rows::text_edit(&mut self.text).char_limit(MAX_TEXT);
                let field = rows::field(ui, "Text", text);
                if !field.has_focus()
                    && let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), field.id)
                {
                    // Another item can use this field next. Undo must not bring this text back.
                    state.clear_undoer();
                    state.store(ui.ctx(), field.id);
                }
            }
            Metric::LiveRate => {
                let units = [(false, "Tokens per second"), (true, "Tokens per minute")];
                choices(ui, "Rate", &mut self.per_minute, &units);
                let devices = [(false, "This device"), (true, "All devices")];
                choices(ui, "Device source", &mut self.rate_all_devices, &devices);
            }
            Metric::Balance => {
                let mut tools = vec![(None, "First available balance")];
                tools.extend(
                    limit_readings::offered(quotas, self.provider)
                        .into_iter()
                        .map(|provider| (Some(provider), provider.label())),
                );
                let before = self.provider;
                pick(ui, "AI tool", &mut self.provider, &tools);
                if self.provider != before {
                    self.account = AccountChoice::default();
                }
                if let Some(provider) = self.provider {
                    self.account.options(ui, provider, quotas);
                }
            }
            Metric::Tokens | Metric::Cost => {
                let tools = [(false, "All AI tools"), (true, "Most recently active tool")];
                choices(ui, "Usage source", &mut self.recent, &tools);
                self.period_options(ui);
                if self.metric == Metric::Cost {
                    let formats = [(false, "Compact"), (true, "Full number")];
                    choices(ui, "Cost format", &mut self.full_cost, &formats);
                    let digits = [
                        (None, "Automatic"),
                        (Some(0), "0"),
                        (Some(1), "1"),
                        (Some(2), "2"),
                        (Some(3), "3"),
                        (Some(4), "4"),
                    ];
                    choices(ui, "Decimal places", &mut self.decimals, &digits);
                }
            }
            Metric::Percent | Metric::PercentReset | Metric::Reset => {
                let any = if rule.is_some() {
                    "Automatic"
                } else {
                    "Lowest remaining"
                };
                let before = self.provider;
                let mut tools = vec![(None, any)];
                tools.extend(
                    limit_readings::offered(quotas, self.provider)
                        .into_iter()
                        .map(|provider| (Some(provider), provider.label())),
                );
                pick(ui, "AI tool", &mut self.provider, &tools);
                if self.provider != before {
                    self.account = AccountChoice::default();
                }
                match (rule, self.provider) {
                    (Some(rule), None) => {
                        let rules = [
                            (Rule::LowestLimit, "Lowest remaining quota"),
                            (Rule::Recent, "Most recently active tool"),
                            (Rule::Tokens, "Highest Tokens"),
                            (Rule::Cost, "Highest cost"),
                        ];
                        pick(ui, "Automatic condition", rule, &rules);
                        match rule {
                            Rule::LowestLimit => (),
                            Rule::Recent => return,
                            Rule::Tokens | Rule::Cost => return self.period_options(ui),
                        }
                    }
                    (None, Some(provider)) => self.account.options(ui, provider, quotas),
                    _ => (),
                }
                if style != Style::ToolIcon || self.provider.is_none() {
                    pick(ui, "Quota window", &mut self.window, &Choice::ALL);
                }
                if style != Style::ToolIcon && self.metric != Metric::Reset {
                    let values = [
                        (Value::Follow, "Follow settings"),
                        (Value::Remaining, "Remaining"),
                        (Value::Used, "Used"),
                    ];
                    choices(ui, "Display", &mut self.value, &values);
                }
            }
        }
    }
}

impl Row {
    fn period_options(&mut self, ui: &mut Ui) {
        let name = |period: TokenPeriod| (period, period_name(period.usage_period()));
        let periods = TokenPeriod::CHOICES.map(name);
        choices(ui, "Period", &mut self.period, &periods);
    }
}

/// Typed text is shown at once and written when the typing pauses.
#[derive(Default)]
pub(super) struct Typing(Option<Instant>);

impl Typing {
    /// Whether this edit came from the keyboard and its save can wait.
    pub(super) fn wait(&mut self, ctx: &egui::Context) -> bool {
        let typing = ctx.text_edit_focused();
        if typing {
            self.0 = Some(Instant::now() + Duration::from_millis(500));
        }
        typing
    }

    /// The pause ends in this time, so a test doesn't have to wait.
    #[cfg(test)]
    pub(super) fn end_in(&mut self, wait: Duration) {
        assert!(self.0.is_some());
        self.0 = Some(Instant::now() + wait);
    }

    /// Whether the text still has to be written. Asks only once.
    pub(super) fn take(&mut self) -> bool {
        self.0.take().is_some()
    }

    /// Whether to write the text now.
    pub(super) fn due(&mut self, ctx: &egui::Context) -> bool {
        let Some(due) = self.0 else { return false };
        let wait = due.saturating_duration_since(Instant::now());
        if wait.is_zero() {
            return self.take();
        }
        ctx.request_repaint_after(wait);
        false
    }
}

fn clean(text: &str) -> String {
    let visible = text.chars().filter(|letter| !letter.is_control());
    visible.take(MAX_TEXT).collect()
}

fn normalized(mut items: Vec<Item>) -> Vec<Item> {
    items.truncate(MAX_ITEMS);
    items.iter_mut().for_each(Item::normalize);
    items
}

/// Returns the edited list. `parts` are what the items draw now.
pub(super) fn editor(
    ui: &mut Ui,
    salt: &str,
    title: &str,
    items: &[Item],
    parts: &[Part],
    quotas: &[Quota],
    look: fn(Palette) -> Look,
) -> Option<Vec<Item>> {
    let mut next = items.to_vec();
    let marks = parts.iter().enumerate().map_while(|(index, part)| {
        let part = std::slice::from_ref(part);
        let (texture, size) = texture(ui, (salt, index), part, 18.0, picture, look)?;
        Some(ordered_rows::Mark::Picture(texture, size))
    });
    let composer = ordered_rows::Composer {
        salt,
        title,
        hint: "Drag to reorder · Click to configure",
        empty: "Add your first item",
        add: "Add display item",
        reset: false,
        down: false,
        limit: MAX_ITEMS,
        marks: marks.collect(),
    };
    ui.add_space(7.0);
    composer.show_with(
        ui,
        &mut next,
        |item| item.style.label(),
        Some(Item::clone),
        |ui, item| item.options(ui, quotas),
        |ui| {
            let hint = "Choose an appearance first. You can set its data after it is added.";
            note(ui, hint);
            let groups = Style::GROUPS.map(|(group, styles)| (group, styles.to_vec()));
            ordered_rows::additions(ui, 2, &groups).map(Item::added)
        },
    );
    (next != items).then_some(next)
}

type Draw = fn(&[Part], i32, Look) -> Option<Picture>;

/// The picture of `parts` at a height in points. It is drawn again when they change.
fn texture(
    ui: &Ui,
    salt: impl egui::AsIdSalt,
    parts: &[Part],
    height: f32,
    draw: Draw,
    look: fn(Palette) -> Look,
) -> Option<(egui::TextureId, egui::Vec2)> {
    type Shown = (Vec<Part>, Look, i32, egui::TextureHandle);
    let look = look(Palette::active(ui.ctx()));
    let scale = ui.ctx().pixels_per_point();
    let height = (height * scale).round() as i32;
    let id = ui.make_persistent_id(salt);
    let shown = ui.data(|data| data.get_temp::<Shown>(id));
    let shown = shown.filter(|(old, old_look, old_height, _)| {
        old == parts && *old_look == look && *old_height == height
    });
    let (_, _, _, texture) = shown.or_else(|| {
        let picture = draw(parts, height, look)?;
        let size = [picture.width as usize, picture.height as usize];
        let image = egui::ColorImage::from_rgba_unmultiplied(size, picture.pixels.as_flattened());
        let texture = ui
            .ctx()
            .load_texture("readout", image, egui::TextureOptions::NEAREST);
        let shown = (parts.to_vec(), look, height, texture);
        ui.data_mut(|data| data.insert_temp(id, shown.clone()));
        Some(shown)
    })?;
    Some((texture.id(), texture.resolution_vec2() / scale))
}

/// The mark of a provider in the settings.
pub(super) fn provider_mark(ui: &Ui, provider: Provider) -> Option<ordered_rows::Mark> {
    let part = [Part::Icon(Mark::Tool(provider))];
    let draw: Draw = |parts, size, look| match parts {
        [Part::Icon(Mark::Tool(provider))] => {
            let mark = marks::Mark::Provider(provider.entry().id);
            Some(draw::logo(mark, size, look.palette).as_ref().clone())
        }
        _ => None,
    };
    let id = ("mark", provider.label());
    let (texture, size) = texture(ui, id, &part, 16.0, draw, Look::on_card)?;
    Some(ordered_rows::Mark::Picture(texture, size))
}

/// Shows what the surface draws.
pub(super) fn preview(
    ui: &mut Ui,
    salt: &str,
    title: &str,
    parts: &[Part],
    draw: Draw,
    look: fn(Palette) -> Look,
) -> bool {
    let mut custom = false;
    ui.horizontal(|ui| {
        ui.label(phrase(ui, title));
        let text = phrase(ui, "Custom…");
        rows::row_end(ui, rows::text_width(ui, text) + 14.0, |ui| {
            custom = ui.button(egui::RichText::new(text).small()).clicked();
        });
    });
    // Without another choice it is the icon of the app.
    let icon = [Part::Icon(Mark::App)];
    let parts = if parts.is_empty() { &icon[..] } else { parts };
    if let Some((texture, size)) = texture(ui, (salt, "preview"), parts, 26.0, draw, look) {
        ordered_rows::strip(ui, |ui| {
            // A picture wider than the strip gets smaller. None gets larger.
            let fits = (ui.available_width() / size.x).min(1.0);
            let image = ui.add(egui::Image::new((texture, size)).fit_to_exact_size(size * fits));
            let share = |text: &Text| text.text.ends_with('%');
            let limits = parts.iter().any(|part| match part {
                Part::Bars { .. } => true,
                Part::Text(text, _) => share(text),
                Part::Stack { rows, .. } => rows.iter().any(share),
                _ => false,
            });
            if limits {
                let used = limit_settings::show_used(ui.ctx());
                image.on_hover_text(phrase(ui, if used { "Used" } else { "Remaining" }));
            }
        });
    }
    custom
}

/// Something to draw. Equal parts draw the same picture.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Part {
    Icon(Mark),
    Bars {
        icon: Option<Mark>,
        rows: Vec<Option<f64>>,
    },
    Text(Text, Typeface),
    Stack {
        icon: Option<Mark>,
        rows: [Text; 2],
        typeface: Typeface,
        right: bool,
    },
    Space(Size),
    Dot(Size),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Mark {
    App,
    Tool(Provider),
    /// A tool whose limits the app doesn't read.
    Usage(Tool),
}

impl Mark {
    fn of(tool: Tool) -> Self {
        Provider::find(tool.id()).map_or(Self::Usage(tool), Self::Tool)
    }
}

/// Text without a reading is drawn faintly.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Text {
    text: String,
    known: bool,
}

impl Text {
    fn known(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            known: true,
        }
    }

    fn missing() -> Self {
        Self {
            text: MISSING.into(),
            known: false,
        }
    }
}

/// `rows` say the same as a preset in words. `next` is when a reading runs out
/// or a countdown changes.
pub(super) struct Resolved {
    pub(super) parts: Vec<Part>,
    pub(super) rows: Vec<String>,
    pub(super) next: Option<Instant>,
}

pub(super) struct Reader<'a> {
    pub(super) facts: &'a Facts<'a>,
    pub(super) currency: currency::Display,
    pub(super) show_used: bool,
    pub(super) now: DateTime<Utc>,
}

impl Reader<'_> {
    /// Only the Settings preview may substitute an example for missing live quota.
    pub(super) fn quota_preview(
        &self,
        drawn: Drawn,
        items: &[Item],
        current: &[Part],
    ) -> Option<Vec<Part>> {
        if drawn == Drawn::LiveRate
            || self.facts.quotas.iter().any(|quota| !quota.stale)
            || (drawn == Drawn::Custom
                && !items.iter().any(|item| {
                    !item.follows_usage()
                        && item.shown_rows().iter().any(|row| row.metric.is_limit())
                }))
        {
            return None;
        }
        let quotas = [
            (Provider::CODEX, [36.0, 58.0]),
            (Provider::CLAUDE, [22.0, 43.0]),
        ]
        .map(|(provider, [session, week])| {
            let soon = self.now + TimeDelta::minutes(90);
            let later = self.now + TimeDelta::days(3);
            let windows = [
                Window::timed(300, session, Some(soon)),
                Window::timed(10080, week, Some(later)),
            ];
            Quota::read(provider, self.now, TimeDelta::minutes(5), windows)
        });
        let facts = Facts {
            quotas: &quotas,
            ..*self.facts
        };
        let example = Reader {
            facts: &facts,
            ..*self
        }
        .resolve(drawn, items, false);
        (example.parts != current).then_some(example.parts)
    }

    /// `wide` leaves room for icons. A square one has the readings only.
    pub(super) fn resolve(&self, drawn: Drawn, items: &[Item], wide: bool) -> Resolved {
        let mut waits = Vec::new();
        let quotas = self.quotas(drawn);
        let parts = match (drawn, &quotas[..]) {
            (Drawn::Custom, _) => items
                .iter()
                .map(|item| self.part(item, &mut waits))
                .collect(),
            (Drawn::LiveRate, _) => self.live_rate(wide),
            (_, []) => Vec::new(),
            (Drawn::Limits, quotas) => self.limits(quotas, wide),
            (_, [quota]) => self.pair(quota, wide),
            (_, quotas) => vec![Part::Bars {
                icon: None,
                rows: quotas
                    .iter()
                    .map(|quota| self.bar(quota.headline(Choice::Primary), Value::Follow))
                    .collect(),
            }],
        };
        let language = self.facts.compact.language;
        let rows = match drawn {
            Drawn::Custom => Vec::new(),
            Drawn::LiveRate => {
                let rate = self.rate(false).text;
                let waiting = language.phrase("Waiting for activity");
                let rate = self.facts.rate.map_or(waiting, |_| &rate);
                vec![format!("{} · {rate}", language.phrase("Live rate"))]
            }
            _ if quotas.is_empty() => vec![language.phrase("No recent limit reading").into()],
            _ => quotas
                .iter()
                .map(|quota| quota.summary(language, self.show_used))
                .collect(),
        };
        let wanted = drawn.wants(items);
        if wanted[0] || wanted[1] {
            let ends = self.facts.quotas.iter().map(|quota| quota.until - self.now);
            waits.extend(ends.filter_map(|wait| wait.to_std().ok()));
        }
        let facts = self.facts;
        let rates = [facts.rate, facts.local_rate, facts.fleet_rate];
        let rates = rates.into_iter().flatten().filter(|_| wanted[2]);
        let next = waits
            .into_iter()
            .min()
            .map(|wait| Instant::now() + wait)
            .into_iter()
            .chain(rates.map(|reading| reading.expires))
            .min();
        Resolved { parts, rows, next }
    }

    /// The tools a preset shows.
    fn quotas(&self, drawn: Drawn) -> Vec<&Quota> {
        let lowest = |choice| self.lowest(None, choice).map(|(quota, _)| quota);
        let quotas = self.facts.quotas.iter();
        match drawn {
            Drawn::Custom | Drawn::LiveRate => Vec::new(),
            Drawn::Limits | Drawn::FirstBars => {
                let mut leading = limit_readings::leading(self.facts.quotas);
                leading.truncate(2);
                leading
            }
            Drawn::SessionBars => lowest(Choice::Session)
                .or_else(|| lowest(Choice::Weekly))
                .into_iter()
                .collect(),
            Drawn::WeeklyBars => lowest(Choice::Weekly).into_iter().collect(),
            Drawn::LowestBars => {
                let left = |quota: &Quota| {
                    [Choice::Primary, Choice::Secondary]
                        .into_iter()
                        .filter_map(|choice| quota.headline(choice)?.left())
                        .min_by(f64::total_cmp)
                };
                quotas
                    .filter_map(|quota| Some((quota, left(quota)?)))
                    .min_by(|a, b| (a.0.stale.cmp(&b.0.stale)).then(a.1.total_cmp(&b.1)))
                    .map(|(quota, _)| quota)
                    .into_iter()
                    .collect()
            }
        }
    }

    fn used(&self, value: Value) -> bool {
        match value {
            Value::Follow => self.show_used,
            Value::Remaining => false,
            Value::Used => true,
        }
    }

    fn bar(&self, window: Option<&Window>, value: Value) -> Option<f64> {
        Some(limit_settings::shown(window?.used?, self.used(value)).0)
    }

    fn pair(&self, quota: &Quota, wide: bool) -> Vec<Part> {
        let bar = |choice| self.bar(quota.headline(choice), Value::Follow);
        vec![Part::Bars {
            icon: wide.then_some(Mark::Tool(quota.provider)),
            rows: vec![bar(Choice::Primary), bar(Choice::Secondary)],
        }]
    }

    fn limits(&self, quotas: &[&Quota], wide: bool) -> Vec<Part> {
        let text = |quota: &Quota, choice| {
            let window = quota.headline(choice);
            window.map_or_else(Text::missing, |window| Text {
                text: window.value(self.facts.compact.language, self.show_used),
                known: !quota.stale,
            })
        };
        let readings: Vec<_> = match quotas {
            [quota] => [Choice::Primary, Choice::Secondary]
                .into_iter()
                .filter(|choice| quota.headline(*choice).is_some())
                .map(|choice| {
                    let mark = (choice == Choice::Primary).then_some(quota.provider);
                    (mark, text(quota, choice))
                })
                .collect(),
            quotas => quotas
                .iter()
                .map(|quota| (Some(quota.provider), text(quota, Choice::Primary)))
                .collect(),
        };
        if !wide && let [(_, first), (_, second)] = &readings[..] {
            return vec![Part::Stack {
                icon: None,
                rows: [first.clone(), second.clone()],
                typeface: Typeface::Normal,
                right: true,
            }];
        }
        let mut parts = Vec::new();
        for (provider, text) in readings {
            if wide {
                if !parts.is_empty() {
                    parts.push(Part::Dot(Size::Regular));
                }
                parts.extend(provider.map(|provider| Part::Icon(Mark::Tool(provider))));
            }
            parts.push(Part::Text(text, Typeface::Normal));
        }
        parts
    }

    fn live_rate(&self, wide: bool) -> Vec<Part> {
        if wide {
            let text = Part::Text(self.rate(false), Typeface::Normal);
            return vec![Part::Icon(Mark::App), text];
        }
        let known = self.facts.rate.is_some();
        let (value, unit) = self.facts.rate_text(false);
        vec![Part::Stack {
            icon: None,
            rows: [value, unit.into()].map(|text| Text { text, known }),
            typeface: Typeface::Normal,
            right: false,
        }]
    }

    fn rate(&self, per_minute: bool) -> Text {
        self.rate_from(self.facts.rate, per_minute)
    }

    fn rate_from(&self, reading: Option<crate::live_rate::Reading>, per_minute: bool) -> Text {
        let (value, unit) = self.facts.format_rate(reading, per_minute);
        Text {
            text: format!("{value} {unit}"),
            known: reading.is_some(),
        }
    }

    fn lowest(&self, provider: Option<Provider>, choice: Choice) -> Option<(&Quota, &Window)> {
        limit_readings::lowest_account(self.facts.quotas, provider, choice)
    }

    /// The tool with the most usage in a period.
    /// The logo beside a usage readout: the tool with the most tokens, or the highest cost.
    pub(super) fn usage_mark(&self, period: super::Period, by_cost: bool) -> Option<Part> {
        let tool = self.busiest(period, by_cost)?;
        Some(Part::Icon(Mark::of(tool)))
    }

    fn busiest(&self, period: super::Period, by_cost: bool) -> Option<Tool> {
        let usage = self.facts.range(period);
        let costs = usage.pricing.filter(|_| by_cost).map(|report| {
            let costs = report.tools.iter().map(|(tool, row)| (*tool, row.cost_usd));
            costs.filter(|(_, cost)| *cost > 0.0)
        });
        let costly = costs.and_then(|costs| costs.max_by(|a, b| a.1.total_cmp(&b.1)));
        costly.map(|(tool, _)| tool).or_else(|| {
            let totals = usage.totals?;
            let used = Tool::ALL
                .into_iter()
                .filter(|tool| totals[tool.index()] > 0);
            used.max_by_key(|tool| totals[tool.index()])
        })
    }

    fn part(&self, item: &Item, waits: &mut Vec<Duration>) -> Part {
        let reading = |row: &Row| {
            let quotas = self.facts.quotas.iter();
            let mut quotas = quotas.filter(|quota| row.account.picks(quota));
            if row.metric == Metric::Balance {
                return quotas.find_map(|quota| {
                    if row.provider.is_some_and(|tool| quota.provider != tool) {
                        return None;
                    }
                    let window = quota.windows.iter().find(|window| {
                        !window.spent && (window.money.is_some() || window.credit_balance.is_some())
                    })?;
                    Some((quota, window))
                });
            }
            let lowest = || limit_readings::lowest_chosen(quotas, row.provider, row.window);
            row.metric.is_limit().then(lowest)?
        };
        let rows = item.shown_rows();
        let icon = || {
            let tool = |row: &Row| match row.metric {
                Metric::Tokens | Metric::Cost if row.recent => {
                    self.facts.recent_tool().map(Mark::of)
                }
                metric if metric.is_limit() => {
                    let read = reading(row).map(|(quota, _)| quota.provider);
                    read.or(row.provider).map(Mark::Tool)
                }
                _ => None,
            };
            match item.icon {
                RowIcon::None => None,
                RowIcon::App => Some(Mark::App),
                RowIcon::First | RowIcon::Second => {
                    let preferred = &rows[usize::from(item.icon == RowIcon::Second) % rows.len()];
                    let tool = tool(preferred).or_else(|| rows.iter().find_map(tool));
                    tool.or(Some(Mark::App))
                }
            }
        };
        let mut text = |row: &Row| self.text(row, reading(row), waits);
        match item.style {
            Style::AppIcon => Part::Icon(Mark::App),
            Style::Spacer => Part::Space(item.size),
            Style::Dot => Part::Dot(item.size),
            Style::ToolIcon => {
                let row = &rows[0];
                let tool = match (row.provider, item.rule) {
                    (Some(provider), _) => Some(Mark::Tool(provider)),
                    (_, Rule::Recent) => self.facts.recent_tool().map(Mark::of),
                    (_, rule @ (Rule::Tokens | Rule::Cost)) => self
                        .busiest(row.period.usage_period(), rule == Rule::Cost)
                        .map(Mark::of),
                    (_, Rule::LowestLimit) => {
                        reading(row).map(|(quota, _)| Mark::Tool(quota.provider))
                    }
                };
                Part::Icon(tool.unwrap_or(Mark::App))
            }
            Style::SingleBar | Style::DoubleBar => Part::Bars {
                icon: icon(),
                rows: rows
                    .iter()
                    .map(|row| {
                        let left = reading(row)?.1.custom_remaining()?;
                        Some(if self.used(row.value) {
                            100.0 - left
                        } else {
                            left
                        })
                    })
                    .collect(),
            },
            style if style.is_double() => Part::Stack {
                icon: if style == Style::DoubleCustomText {
                    None
                } else {
                    icon()
                },
                rows: item.rows.each_ref().map(text),
                typeface: item.typeface,
                right: match item.align {
                    Align::Left => false,
                    Align::Right => true,
                    Align::Automatic => style == Style::DoublePercent,
                },
            },
            _ => Part::Text(text(&rows[0]), item.typeface),
        }
    }

    fn text(
        &self,
        row: &Row,
        reading: Option<(&Quota, &Window)>,
        waits: &mut Vec<Duration>,
    ) -> Text {
        match row.metric {
            Metric::Text if row.text.trim().is_empty() => Text::missing(),
            Metric::Text => Text::known(&*row.text),
            Metric::LiveRate => {
                let reading = self.facts.rate_for(row.rate_all_devices);
                self.rate_from(reading, row.per_minute)
            }
            Metric::Balance => reading.map_or_else(Text::missing, |(quota, window)| {
                let now = Utc::now();
                let Ok(wait) = (quota.until - now).to_std() else {
                    return Text::missing();
                };
                if wait.is_zero() || quota.stale {
                    return Text::missing();
                }
                waits.push(wait);
                Text::known(window.value(self.facts.compact.language, false))
            }),
            Metric::Tokens | Metric::Cost => {
                let usage = self.facts.range(row.period.usage_period());
                let compact = self.facts.compact;
                // `None` counts every tool.
                let only = match (row.recent, self.facts.recent_tool()) {
                    (false, _) => None,
                    (true, None) => return Text::missing(),
                    (true, tool) => tool,
                };
                let text = if row.metric == Metric::Tokens {
                    match only {
                        Some(tool) => usage.totals.map(|totals| totals[tool.index()]),
                        None => usage.tokens(),
                    }
                    .map(|total| compact.tray_count(total))
                } else {
                    let price = usage.pricing.map(|report| match only {
                        Some(tool) => report.tools.get(&tool).map_or((0.0, 0), |row| {
                            (row.cost_usd, u128::from(row.unpriced_tokens))
                        }),
                        None => report.pricing_totals(),
                    });
                    price
                        .filter(|(usd, unpriced)| *unpriced == 0 || *usd > 0.0)
                        .map(|(usd, unpriced)| {
                            let digits = row.decimals;
                            let cost =
                                self.currency
                                    .layout_cost(usd, row.full_cost, digits, compact);
                            // A part without a price makes it a lower bound.
                            if unpriced > 0 {
                                format!("≥{cost}")
                            } else {
                                cost
                            }
                        })
                };
                text.map_or_else(Text::missing, Text::known)
            }
            Metric::Percent | Metric::PercentReset | Metric::Reset => {
                let Some((_, window)) = reading else {
                    return Text::missing();
                };
                let reset = window.reset.filter(|_| row.metric != Metric::Percent);
                let reset = reset.map(|reset| {
                    let (text, wait) = countdown((reset - self.now).to_std().unwrap_or_default());
                    waits.push(wait);
                    text
                });
                let value = window.value(self.facts.compact.language, self.used(row.value));
                match (row.metric, reset) {
                    (Metric::Reset, reset) => reset.map_or_else(Text::missing, Text::known),
                    (_, Some(reset)) => Text::known(format!("{value} · {reset}")),
                    (_, None) => Text::known(value),
                }
            }
        }
    }
}

/// The time to a reset and how long the text stays right.
fn countdown(left: Duration) -> (String, Duration) {
    let seconds = left.as_secs() + u64::from(left.subsec_nanos() > 0);
    let minutes = seconds.div_ceil(60);
    let (hours, rest) = (minutes / 60, minutes % 60);
    let (text, unit) = match hours {
        0 => (format!("{minutes}m"), 1),
        1..24 => (format!("{hours}h {rest:02}m"), 1),
        _ => (format!("{}d {}h", hours / 24, hours % 24), rest + 1),
    };
    // One second past the change, so the next reading is the new text.
    let until = seconds.saturating_sub(minutes.saturating_sub(unit) * 60);
    (text, Duration::from_secs(until + 1))
}

#[cfg(test)]
pub(super) mod tests;
