//! The QR code that pairs a phone with a Hub. It holds the address and the shared secret in the
//! format that the Token Monitor app for Android reads, and it is made on this computer.

use crate::desktop_locale::{fill, phrase};
use crate::desktop_look::icons::{self, Icon, paint};
use crate::desktop_look::rows::{self, note};
use crate::desktop_look::{Look, bold_font, bordered, font};
use eframe::egui::{
    self, Align, Color32, Layout, Rect, RichText, Role, Sense, Shape, Stroke, Ui, WidgetInfo, vec2,
};
use qrcodegen::{QrCode, QrCodeEcc, QrSegment};
use reqwest::Url;
use std::fmt::Write;
use std::net::{IpAddr, Ipv4Addr};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// The quiet edge that scanners need, in squares.
const EDGE: usize = 4;
const LONGEST: usize = 512;
/// How long the code stays on the screen. It holds the secret.
const SHOWN: Duration = Duration::from_secs(120);
/// The squares across a code with two addresses, and how wide one is at least. A phone reads them
/// from the screen.
const ACROSS: f32 = 57.0;
const SQUARE: f32 = 3.0;
pub(super) const LAN: &str = "On your phone, put this address in the first field and turn on “Use Wi-Fi as the main Hub address”.";

/// Names that only mean something inside a network. Android takes none of them for the internet.
const INSIDE: [&str; 14] = [
    "local",
    "localhost",
    "localdomain",
    "internal",
    "lan",
    "home",
    "arpa",
    "intranet",
    "corp",
    "onion",
    "alt",
    "invalid",
    "test",
    "example",
];

/// Whether a phone can reach this address over the internet: HTTPS with a public name.
pub(super) fn is_public(address: &str) -> bool {
    let Ok(url) = Url::parse(address) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_end_matches('.');
    let last = host.rsplit('.').next().unwrap_or_default();
    url.scheme() == "https"
        && url.path() == "/"
        && address.len() <= LONGEST
        && host.contains('.')
        && host.parse::<IpAddr>().is_err()
        && !host.ends_with(".ts.net")
        && !INSIDE.contains(&last)
}

/// The addresses a phone can use. With both, the main one is in Tailscale.
#[derive(Clone, PartialEq)]
pub(super) struct Reach {
    pub(super) main: String,
    pub(super) home: Option<String>,
    /// Android asks before it uses the main address.
    pub(super) lan: bool,
}

impl Reach {
    pub(super) fn new(main: String) -> Self {
        Self {
            main,
            home: None,
            lan: false,
        }
    }
}

/// What the code says, in letters that take one byte each. An Android app that doesn't know
/// `homeUrl` leaves it out and uses `url`.
fn payload(reach: &Reach, secret: &str) -> Option<Zeroizing<String>> {
    if secret.trim().is_empty()
        || secret.chars().count() > LONGEST
        || secret.chars().any(|c| c < ' ' || c == '\u{7f}')
    {
        return None;
    }
    let quoted = |text: &str| Some(Zeroizing::new(serde_json::to_string(text).ok()?));
    let (main, secret) = (quoted(&reach.main)?, quoted(secret)?);
    let home = match &reach.home {
        Some(home) => Some(quoted(home)?),
        None => None,
    };
    let home = home
        .as_ref()
        .map_or(["", ""], |home| [r#","homeUrl":"#, home.as_str()]);
    let mut text = Zeroizing::new(String::with_capacity(4096));
    text.push_str(r#"{"type":"token-monitor-hub","version":1,"url":"#);
    let secret = [r#","secret":"#, secret.as_str(), "}"];
    for part in [main.as_str()].into_iter().chain(home).chain(secret) {
        for letter in part.chars() {
            if letter.is_ascii() {
                text.push(letter);
            } else {
                for unit in letter.encode_utf16(&mut [0; 2]) {
                    write!(text, "\\u{unit:04x}").ok()?;
                }
            }
        }
    }
    Some(text)
}

struct Shown {
    reach: Reach,
    /// `None` when the code would be too large to scan.
    code: Option<QrCode>,
    until: Instant,
}

/// The two ways to pair a phone. It keeps no code once that is hidden.
#[derive(Default)]
pub(super) struct PairPhone {
    manual: bool,
    shown: Option<Shown>,
    /// How tall the fields to type are, for a width, a number of addresses and a language.
    height: Option<((i32, bool, &'static str), f32)>,
    measured: (i32, bool, &'static str),
    swiped: bool,
    /// Shows how to pair although there is a phone, until one joins besides so many.
    another: Option<usize>,
    /// Shows the code without a click, for a picture with generated data.
    benchmark: bool,
}

impl PairPhone {
    pub(super) fn close(&mut self) {
        self.shown = None;
    }

    pub(super) fn benchmark(&mut self, manual: bool) {
        self.turn(manual);
        self.benchmark = true;
    }

    /// Whether the user wants to pair another phone. `joined` counts those that came so far.
    pub(super) fn another(&mut self, joined: usize) -> bool {
        self.another = self.another.filter(|before| *before == joined);
        self.another.is_some()
    }

    pub(super) fn pair_another(&mut self, joined: Option<usize>) {
        self.another = joined;
        self.close();
    }

    pub(super) fn is_manual(&self) -> bool {
        self.manual
    }

    /// Lets the user pick a way. Returns whether to look at the networks again.
    pub(super) fn tabs_ui(&mut self, ui: &mut Ui) -> bool {
        const SIZE: f32 = 11.0;
        let title = rows::heading(ui, phrase(ui, "Pair phone"));
        let names = ["QR code", "Manual entry"].map(|name| phrase(ui, name));
        let widths = names.map(|name| rows::segment_width(ui, SIZE, name));
        let needed = widths[0] + widths[1] + 8.0;
        // In a narrow window the button moves up, so that both names can be read.
        let beside = needed + 34.0 <= ui.available_width();
        let mut again = false;
        if beside {
            ui.label(title);
        } else {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    again = again_ui(ui);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(title).truncate());
                    });
                });
            });
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let button = if beside { 34.0 } else { 0.0 };
            let (_, strip) = ui.allocate_space(vec2(ui.available_width() - button, 31.0));
            rows::segment_strip(ui, strip);
            let inside = egui::UiBuilder::new().max_rect(strip.shrink(3.0));
            let mut tabs = ui.new_child(inside.layout(Layout::left_to_right(Align::Center)));
            tabs.spacing_mut().item_spacing.x = 2.0;
            let spare = (strip.width() - needed) / 2.0;
            for (manual, (name, width)) in [false, true].into_iter().zip(names.iter().zip(widths)) {
                let chosen = self.manual == manual;
                if rows::segment_button(&mut tabs, SIZE, name, chosen, width + spare).clicked() {
                    self.turn(manual);
                }
            }
            if beside {
                again = again_ui(ui);
            }
        });
        ui.add_space(4.0);
        again
    }

    fn turn(&mut self, manual: bool) {
        self.manual = manual;
        self.close();
    }

    /// Changes the way after a swipe over `block` on a touchscreen.
    pub(super) fn swipe(&mut self, ui: &Ui, block: Rect) {
        let moved = ui.input(|input| {
            let pointer = &input.pointer;
            let from = pointer.press_origin().filter(|at| block.contains(*at));
            let touched = input.any_touches();
            from.zip(pointer.interact_pos())
                .filter(|_| touched)
                .map(|(from, to)| to - from)
        });
        let Some(moved) = moved else {
            self.swiped = false;
            return;
        };
        if !self.swiped && moved.x.abs() > 60.0 && moved.x.abs() > 2.0 * moved.y.abs() {
            self.swiped = true;
            self.turn(moved.x < 0.0);
            ui.ctx().request_repaint();
        }
    }

    /// Whether the fields have to be measured for this width first.
    pub(super) fn needs_height(&mut self, ui: &Ui, reach: &Reach) -> bool {
        let width = ui.available_width().round() as i32;
        self.measured = (width, reach.home.is_some(), phrase(ui, "Manual entry"));
        self.height.is_none_or(|(at, _)| at != self.measured)
    }

    pub(super) fn set_height(&mut self, height: f32) {
        self.height = Some((self.measured, height));
    }

    /// How much taller the block is than the fields to type.
    pub(super) fn spare(&self, height: f32) -> f32 {
        self.height
            .map_or(0.0, |(_, fields)| (height - fields).max(0.0))
    }

    /// How tall either way is. The code gets at least the size that it needs.
    pub(super) fn height(&self, ui: &Ui, reach: &Reach) -> f32 {
        let fields = self.height.map_or(0.0, |(_, height)| height);
        let pixels = ui.pixels_per_point();
        let code = ACROSS * (SQUARE * pixels).ceil() / pixels;
        let code = (code + 0.5).min(ui.available_width());
        fields.max(code + below(ui, &words(ui, reach)))
    }

    /// The code, or a button that shows it.
    pub(super) fn code_ui(
        &mut self,
        ui: &mut Ui,
        reach: &Reach,
        height: f32,
        secret: impl FnOnce() -> Option<Zeroizing<String>>,
    ) {
        let now = Instant::now();
        if self.shown.as_ref().is_some_and(|shown| shown.until <= now) {
            self.close();
        }
        let mut until = self.shown.as_ref().map(|shown| shown.until);
        let side = |ui: &Ui, words: &str| (height - below(ui, words)).min(ui.available_width());
        if until.is_none() {
            let hidden = phrase(ui, "Hidden because it contains your secret.");
            if self.benchmark || cover(ui, side(ui, hidden)) {
                until = Some(now + SHOWN);
            }
            if !self.benchmark {
                centered(ui, hidden);
            }
        }
        let Some(until) = until else {
            return;
        };
        // An address can change while the code is on the screen.
        if self
            .shown
            .as_ref()
            .is_none_or(|shown| shown.reach != *reach)
        {
            let text = secret().and_then(|secret| payload(reach, &secret));
            let code = text.and_then(|text| {
                let parts = [QrSegment::make_bytes(text.as_bytes())];
                QrCode::encode_segments(&parts, QrCodeEcc::Medium).ok()
            });
            let new = self.shown.is_none() && !self.benchmark;
            self.shown = Some(Shown {
                reach: reach.clone(),
                code,
                until,
            });
            if new {
                // This frame has the button already.
                ui.ctx().request_repaint();
                return;
            }
        }
        ui.ctx().request_repaint_after(until - now);
        match self.shown.as_ref().and_then(|shown| shown.code.as_ref()) {
            Some(code) => {
                let top = ui.next_widget_position().y;
                let words = words(ui, reach);
                draw(ui, code, side(ui, &words));
                let used = ui.min_rect().bottom() - top + below(ui, &words);
                ui.add_space(((height - used) / 2.0).clamp(0.0, 8.0));
                centered(ui, &words);
            }
            None => note(
                ui,
                "Could not show the QR. Use the address and shared secret to connect.",
            ),
        }
    }
}

/// What a phone can do with the code.
fn words(ui: &Ui, reach: &Reach) -> String {
    let words = if is_public(&reach.main) {
        "This code works from anywhere. Anyone who photographs it can read your usage until you change the Hub secret."
    } else if reach.home.is_some() {
        "One scan for home and away. Keep this code private. It contains your shared secret."
    } else if reach.lan {
        "Works on your home network. Keep this code private. It contains your shared secret."
    } else {
        "Your phone needs Tailscale too. Keep this code private. It contains your shared secret."
    };
    let waiting = phrase(ui, "Waiting for your phone…");
    format!("{waiting}\n{}", phrase(ui, words))
}

fn small(ui: &Ui, words: &str) -> egui::text::LayoutJob {
    let style = egui::TextStyle::Small.resolve(ui.style());
    let mut job = egui::text::LayoutJob::simple(
        words.to_owned(),
        style,
        Look::of(ui).muted,
        ui.available_width(),
    );
    job.halign = Align::Center;
    job
}

/// The room that centered words take, with the space above them.
fn below(ui: &Ui, words: &str) -> f32 {
    let galley = ui.painter().layout_job(small(ui, words));
    galley.size().y + ui.spacing().item_spacing.y
}

fn centered(ui: &mut Ui, words: &str) {
    let job = small(ui, words);
    ui.vertical_centered(|ui| ui.label(job));
}

/// Stands where the code will be. Returns whether the user wants to see it.
fn cover(ui: &mut Ui, side: f32) -> bool {
    let look = Look::of(ui);
    ui.vertical_centered(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
        let line = Stroke::new(1.0, look.line(0.12));
        bordered(ui.painter(), rect, 9, look.overlay(0.045), line);
        let picture = Rect::from_center_size(rect.center(), rect.size() * 0.72);
        paint(ui.painter(), icons::QR_CODE, picture, look.overlay(0.09));
        let button = Rect::from_center_size(rect.center(), vec2((side - 24.0).min(130.0), 32.0));
        ui.put(button, strong_button(ui, "Show code").truncate())
            .clicked()
    })
    .inner
}

/// The one button that matters here, in the color of the text.
fn strong_button(ui: &Ui, label: &str) -> egui::Button<'static> {
    let look = Look::of(ui);
    let text = RichText::new(phrase(ui, label)).font(bold_font(ui, 12.0));
    egui::Button::new(text.color(look.panel))
        .fill(look.text)
        .corner_radius(8)
}

/// For a Hub that no phone can reach. `open` tells that it is open on networks, but there is none
/// now. Returns whether to open it.
pub(super) fn closed_ui(ui: &mut Ui, open: bool) -> bool {
    if open {
        note(
            ui,
            "This computer is not in your home network or Tailscale now. The Hub opens there when it is.",
        );
        return false;
    }
    note(ui, "Your phone can’t reach this Hub yet.");
    let size = vec2(ui.available_width(), 32.0);
    let button = strong_button(ui, "Allow my phone to connect").wrap();
    let button = |ui: &mut Ui| ui.add(button.min_size(size));
    let allow = ui.vertical_centered_justified(button).inner.clicked();
    note(
        ui,
        "Opens the Hub on your home network and Tailscale. Devices there still need the secret.",
    );
    allow
}

/// The phone that has this Hub, instead of a way to pair it. Returns whether to pair another one.
pub(super) fn phone_ui(
    ui: &mut Ui,
    count: usize,
    network: Option<&str>,
    last: Option<&str>,
) -> bool {
    let look = Look::of(ui);
    let color = if last.is_some() {
        look.muted
    } else {
        look.success
    };
    let mut another = false;
    rows::node(ui, icons::PHONE, Some(color), |ui| {
        let words = match last {
            Some(age) => fill(ui, "Phone last seen {age}", &[("age", &age)]),
            None if count > 1 => fill(ui, "{count} phones connected", &[("count", &count)]),
            None => phrase(ui, "Phone connected").to_owned(),
        };
        ui.label(rows::heading(ui, words));
        if let Some(network) = network {
            note(ui, network);
        }
        another = ui
            .add(rows::link(icons::QR_CODE, "Pair another phone"))
            .clicked();
    });
    another
}

/// How the Hub is open on a network.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum State {
    Ready,
    Off,
    /// This computer isn't in it.
    Missing,
}

/// One line about a network. In a narrow window its state goes below its name.
pub(super) fn network_ui(
    ui: &mut Ui,
    icon: Icon,
    name: &str,
    address: Option<Ipv4Addr>,
    state: State,
) {
    let look = Look::of(ui);
    let (word, color) = match state {
        State::Ready => ("Ready", look.success),
        State::Off => ("Off", look.muted),
        State::Missing => ("Not connected", look.muted),
    };
    let text = |text: &str, font, color| {
        let width = ui.available_width();
        ui.painter().layout(text.to_owned(), font, color, width)
    };
    let name = text(phrase(ui, name), bold_font(ui, 12.0), look.text);
    let state = text(phrase(ui, word), font(ui, 11.0), color);
    let address = address.map(|address| text(&address.to_string(), font(ui, 10.0), look.muted));
    const ICON: f32 = 20.0;
    const GAP: f32 = 7.0;
    let room = ui.available_width() - ICON - name.size().x - GAP - state.size().x;
    let height = if room < 0.0 { 34.0 } else { 20.0 };
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let shown = address
        .as_ref()
        .filter(|address| address.size().x + GAP <= room);
    let mut words = format!("{} {}", name.text(), state.text());
    if let Some(address) = &address {
        let _ = write!(words, " {}", address.text());
    }
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &words));
    let painter = ui.painter();
    let line = Rect::from_min_size(rect.min, vec2(rect.width(), 20.0));
    let mark = Rect::from_center_size(line.left_center() + vec2(7.0, 0.0), vec2(14.0, 14.0));
    paint(painter, icon, mark, look.text);
    let put = |x: f32, middle: f32, galley: std::sync::Arc<egui::Galley>| {
        let at = egui::pos2(x, middle - galley.size().y / 2.0);
        painter.galley(at, galley, look.text);
    };
    let left = line.left() + ICON;
    if let Some(address) = shown {
        put(
            left + name.size().x + GAP,
            line.center().y + 1.0,
            address.clone(),
        );
    }
    put(left, line.center().y, name);
    if room < 0.0 {
        put(left, rect.bottom() - 8.0, state);
    } else {
        put(line.right() - state.size().x, line.center().y, state);
    }
}

/// Looks at the networks again.
fn again_ui(ui: &mut Ui) -> bool {
    const AGAIN: &str = "Look for networks again";
    let button = rows::field_button(ui, icons::REFRESH, AGAIN);
    button.on_hover_text(phrase(ui, AGAIN)).clicked()
}

pub(super) fn use_link(ui: &mut Ui, words: &str) -> bool {
    ui.add(rows::link(icons::LINK, words)).clicked()
}

/// Black on white in every theme, with squares of whole pixels.
fn draw(ui: &mut Ui, code: &QrCode, side: f32) {
    let count = code.size() as usize;
    let whole = count + 2 * EDGE;
    let pixels = ui.pixels_per_point();
    let square = side * pixels / whole as f32;
    // Whole pixels are sharper, but not if the code gets much smaller.
    let sharp = square.floor();
    let square = if sharp > 0.9 * square { sharp } else { square };
    let square = square.max(1.0) / pixels;
    let side = square * whole as f32;
    ui.vertical_centered(|ui| {
        let (rect, picture) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
        let name = phrase(ui, "Hub pairing QR");
        picture.widget_info(|| WidgetInfo::labeled(Role::Image, true, name));
        let start = (rect.min * pixels).round() / pixels;
        let place = |x: usize, y: usize, wide: usize| {
            let corner = start + vec2(x as f32, y as f32) * square;
            Rect::from_min_size(corner, vec2(wide as f32, 1.0) * square)
        };
        let painter = ui.painter();
        painter.rect_filled(
            Rect::from_min_size(start, vec2(side, side)),
            0,
            Color32::WHITE,
        );
        let mut dark = egui::Mesh::default();
        for y in 0..count {
            // Squares beside each other become one, so no seam shows between them.
            let mut from = None;
            for x in 0..=count {
                let on = x < count && code.get_module(x as i32, y as i32);
                match (on, from) {
                    (true, None) => from = Some(x),
                    (false, Some(first)) => {
                        let bar = place(first + EDGE, y + EDGE, x - first);
                        dark.add_colored_rect(bar, Color32::BLACK);
                        from = None;
                    }
                    _ => {}
                }
            }
        }
        painter.add(Shape::mesh(dark));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> Reach {
        Reach {
            lan: true,
            ..Reach::new("http://192.168.1.20:17321".into())
        }
    }

    #[test]
    fn the_code_says_what_the_android_app_reads() {
        let text = payload(&home(), "a \"b\" ü😀").unwrap();
        assert!(text.is_ascii(), "{}", text.as_str());
        let read: serde_json::Value = serde_json::from_str(&text).unwrap();
        let expected = serde_json::json!({"type": "token-monitor-hub", "version": 1,
            "url": "http://192.168.1.20:17321", "secret": "a \"b\" ü😀"});
        assert_eq!(read, expected);
        let both = Reach {
            main: "http://100.101.102.103:17324".into(),
            home: Some(home().main),
            lan: false,
        };
        let text = payload(&both, "secret").unwrap();
        let read: serde_json::Value = serde_json::from_str(&text).unwrap();
        let expected = serde_json::json!({"type": "token-monitor-hub", "version": 1,
            "url": "http://100.101.102.103:17324", "homeUrl": "http://192.168.1.20:17321",
            "secret": "secret"});
        assert_eq!(read, expected);
        for refused in ["", "  ", "a\nb", "a\u{7f}", &"x".repeat(513)] {
            assert!(payload(&home(), refused).is_none());
        }
    }

    #[test]
    fn the_code_shows_after_a_click_and_hides_again() {
        let mut pair = PairPhone::default();
        let show = |pair: &mut PairPhone, click: Option<&str>, reach: &Reach, secret: &str| {
            rows::clicked(click, |ui| {
                ui.set_width(300.0);
                let secret = || Some(Zeroizing::new(secret.to_owned()));
                pair.code_ui(ui, reach, 260.0, secret);
            });
        };
        show(&mut pair, None, &home(), "secret");
        assert!(pair.shown.is_none());
        show(&mut pair, Some("Show code"), &home(), "secret");
        let code = |pair: &PairPhone| pair.shown.as_ref().map(|shown| shown.code.is_some());
        assert_eq!(code(&pair), Some(true));
        // Another address changes the code and not how long it stays.
        let until = pair.shown.as_ref().unwrap().until;
        let other = Reach::new("http://100.101.102.103:17324".into());
        show(&mut pair, None, &other, "secret");
        let shown = pair.shown.as_mut().unwrap();
        assert!(shown.reach == other && shown.until == until);
        shown.until = Instant::now();
        show(&mut pair, None, &other, "secret");
        assert!(pair.shown.is_none());
        // Each of these letters takes twelve bytes, which is too much for a code.
        show(&mut pair, Some("Show code"), &home(), &"😀".repeat(200));
        assert_eq!(code(&pair), Some(false));
        pair.turn(true);
        assert!(pair.shown.is_none() && pair.is_manual());
    }

    #[test]
    fn every_square_is_drawn_where_a_scanner_looks_for_it() {
        let text = payload(&home(), "a secret").unwrap();
        let code =
            QrCode::encode_segments(&[QrSegment::make_bytes(text.as_bytes())], QrCodeEcc::Medium);
        let code = code.unwrap();
        for pixels in [1.0, 1.25, 1.5] {
            let ctx = egui::Context::default();
            ctx.set_pixels_per_point(pixels);
            let mut drawn = Vec::new();
            for _ in 0..2 {
                let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    ui.set_width(200.0);
                    draw(ui, &code, 200.0);
                });
                output.textures_delta.clear();
                drawn = output.shapes;
            }
            let (mut paper, mut bars) = (Rect::NOTHING, Vec::new());
            for shape in drawn {
                match shape.shape {
                    Shape::Rect(sheet) if sheet.fill == Color32::WHITE => paper = sheet.rect,
                    Shape::Mesh(mesh) => {
                        let corners = mesh.vertices.as_chunks::<4>().0.iter();
                        bars.extend(corners.map(|four| {
                            Rect::from_points(&[four[0].pos, four[1].pos, four[2].pos, four[3].pos])
                        }));
                    }
                    _ => {}
                }
            }
            let whole = code.size() as usize + 2 * EDGE;
            let square = paper.width() / whole as f32;
            assert!((square * pixels).fract() < 0.01, "{square} at {pixels}");
            for y in 0..whole {
                for x in 0..whole {
                    let at = paper.min + vec2(x as f32 + 0.5, y as f32 + 0.5) * square;
                    let dark = bars.iter().any(|bar| bar.contains(at));
                    let [x, y] = [x, y].map(|place| place as i32 - EDGE as i32);
                    assert_eq!(dark, code.get_module(x, y), "{x}, {y} at {pixels}");
                }
            }
        }
    }

    #[test]
    fn only_public_names_over_https_count_as_the_internet() {
        for public in ["https://hub.example.com", "https://hub.example.com:8443/"] {
            assert!(is_public(public), "{public}");
        }
        for other in [
            "http://hub.example.com",
            "https://192.168.1.2",
            "https://hub",
            "https://hub.local",
            "https://pc.tail1234.ts.net",
            "https://hub.example.com/path",
            "nonsense",
        ] {
            assert!(!is_public(other), "{other}");
        }
    }
}
