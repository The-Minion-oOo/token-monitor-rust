//! The QR code that pairs a phone with a Hub. It holds the address and the shared secret in the
//! format that the Token Monitor app for Android reads, and it is made on this computer.

use super::popups::menu_frame;
use crate::desktop_locale::phrase;
use crate::desktop_look::rows::note;
use crate::desktop_look::{Look, bold_font, font, scaled};
use eframe::egui::{self, Color32, Rect, RichText, Role, Sense, Shape, Ui, WidgetInfo, vec2};
use qrcodegen::{QrCode, QrCodeEcc, QrSegment};
use reqwest::Url;
use std::fmt::Write;
use std::net::IpAddr;
use zeroize::Zeroizing;

/// The quiet edge that scanners need, in squares.
const EDGE: usize = 4;
const LONGEST: usize = 512;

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

/// What the code says, in letters that take one byte each.
fn payload(address: &str, secret: &str) -> Option<Zeroizing<String>> {
    if secret.trim().is_empty()
        || secret.chars().count() > LONGEST
        || secret.chars().any(|c| c < ' ' || c == '\u{7f}')
    {
        return None;
    }
    let quoted = |text: &str| Some(Zeroizing::new(serde_json::to_string(text).ok()?));
    let (address, secret) = (quoted(address)?, quoted(secret)?);
    let mut text = Zeroizing::new(String::with_capacity(4096));
    text.push_str(r#"{"type":"token-monitor-hub","version":1,"url":"#);
    for part in [address.as_str(), r#","secret":"#, secret.as_str(), "}"] {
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
    address: String,
    /// `None` when the code would be too large to scan.
    code: Option<QrCode>,
    /// Android asks before it uses such an address.
    lan: bool,
}

/// The window with the code. It keeps nothing once it is closed.
#[derive(Default)]
pub(super) struct PairPhone(Option<Shown>);

impl PairPhone {
    pub(super) fn open(&mut self, address: String, secret: &str, lan: bool) {
        let code = payload(&address, secret).and_then(|text| {
            let parts = [QrSegment::make_bytes(text.as_bytes())];
            QrCode::encode_segments(&parts, QrCodeEcc::Medium).ok()
        });
        self.0 = Some(Shown { address, code, lan });
    }

    pub(super) fn close(&mut self) {
        self.0 = None;
    }

    /// Closes it when the Hub isn't at that address any more.
    pub(super) fn keep(&mut self, address: Option<&str>) {
        if self.0.as_ref().map(|shown| shown.address.as_str()) != address {
            self.close();
        }
    }

    pub(super) fn ui(&mut self, ui: &Ui) {
        let Some(shown) = &self.0 else {
            return;
        };
        let look = Look::of(ui);
        let view = ui.ctx().content_rect();
        let title = phrase(ui, "Pair phone");
        let modal = egui::Modal::new(egui::Id::unique("pair-phone"))
            .frame(menu_frame(ui).inner_margin(14))
            .backdrop_color(Color32::from_black_alpha(41))
            .show(ui.ctx(), |inside| {
                inside.set_style(ui.style().clone());
                inside.set_width((view.width() - 60.0).clamp(120.0, 268.0));
                let ui = inside;
                ui.spacing_mut().item_spacing.y = 8.0;
                let heading = RichText::new(title).font(bold_font(ui, 14.0));
                ui.label(heading.color(look.text));
                let address = RichText::new(&shown.address).font(font(ui, 11.0));
                ui.add(egui::Label::new(address.color(look.muted)).truncate());
                if let Some(code) = &shown.code {
                    draw(ui, code);
                    let words = if is_public(&shown.address) {
                        "Scan this QR code with a compatible client. This code works from anywhere. Anyone who photographs it can read your usage until you change the Hub secret. Keep it private and close it after pairing."
                    } else {
                        "Scan this QR code with a compatible client. Keep this code private. It contains your shared secret."
                    };
                    note(ui, words);
                    if shown.lan {
                        note(
                            ui,
                            "In Android, allow a private Wi-Fi address as the main Hub to use this address.",
                        );
                    }
                } else {
                    note(
                        ui,
                        "Could not show the QR. Use the address and shared secret to connect.",
                    );
                }
                let size = vec2(ui.available_width(), scaled(ui, 28.0));
                let close = egui::Button::new(phrase(ui, "Close"));
                ui.add_sized(size, close).clicked()
            });
        if modal.inner || modal.should_close() {
            self.close();
            ui.ctx().request_repaint();
        }
    }
}

/// Black on white in every theme, with squares of whole pixels.
fn draw(ui: &mut Ui, code: &QrCode) {
    let count = code.size() as usize;
    let whole = count + 2 * EDGE;
    let pixels = ui.pixels_per_point();
    let square = (ui.available_width().min(240.0) * pixels / whole as f32).floor();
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

    #[test]
    fn the_code_says_what_the_android_app_reads() {
        let text = payload("http://192.168.1.20:17321", "a \"b\" ü😀").unwrap();
        assert!(text.is_ascii(), "{}", text.as_str());
        let read: serde_json::Value = serde_json::from_str(&text).unwrap();
        let expected = serde_json::json!({"type": "token-monitor-hub", "version": 1,
            "url": "http://192.168.1.20:17321", "secret": "a \"b\" ü😀"});
        assert_eq!(read, expected);
        for refused in ["", "  ", "a\nb", "a\u{7f}", &"x".repeat(513)] {
            assert!(payload("http://192.168.1.20:17321", refused).is_none());
        }
    }

    #[test]
    fn a_code_that_is_too_large_leaves_the_address() {
        let mut pair = PairPhone::default();
        let address = "http://192.168.1.20:17321";
        pair.open(address.into(), "secret", false);
        assert!(pair.0.as_ref().is_some_and(|shown| shown.code.is_some()));
        // Each of these letters takes twelve bytes.
        pair.open(address.into(), &"😀".repeat(200), false);
        assert!(pair.0.as_ref().is_some_and(|shown| shown.code.is_none()));
        pair.keep(Some(address));
        assert!(pair.0.is_some());
        pair.keep(Some("http://192.168.1.21:17321"));
        assert!(pair.0.is_none());
    }

    #[test]
    fn every_square_is_drawn_where_a_scanner_looks_for_it() {
        let text = payload("http://192.168.1.20:17321", "a secret").unwrap();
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
                    draw(ui, &code);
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
