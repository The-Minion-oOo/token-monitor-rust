//! Line icons, drawn from their SVG paths. Sources and licenses are in
//! `scripts/packaging/licenses/interface-icons.txt`.

use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, Vec2, pos2, vec2};
use std::cell::RefCell;
use std::collections::HashMap;
use std::f32::consts::{PI, TAU};
use std::rc::Rc;

/// An SVG view box (its corner and size), a stroke width and a path.
#[derive(Clone, Copy)]
pub(crate) struct Icon(f32, f32, f32, &'static str);

const fn line(path: &'static str) -> Icon {
    Icon(0.0, 24.0, 2.0, path)
}

const fn view(margin: f32, path: &'static str) -> Icon {
    Icon(-margin, 24.0 + 2.0 * margin, 2.0, path)
}

pub(crate) const GENERAL: Icon =
    line("M10 5H3M12 19H3M14 3v4M16 17v4M21 12h-9M21 19h-5M21 5h-7M8 10v4M8 12H3");
pub(crate) const MAIN: Icon =
    line("M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM3 9h18M9 21V9");
pub(crate) const WINDOW: Icon = Icon(
    1.09,
    21.82,
    2.0,
    "M3 7a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2h-14a2 2 0 0 1-2-2zM6 8h.01M9 8h.01",
);
pub(crate) const APPEARANCE: Icon = view(
    1.21,
    "M13.5 6.5h.01M17.5 10.5h.01M8.5 7.5h.01M6.5 12.5h.01M12 2C6.5 2 2 6.5 2 12c0 5.5 4.5 10 10 10c.926 0 1.648-.746 1.648-1.688 0-.437-.18-.835-.437-1.125-.29-.289-.438-.652-.438-1.125a1.64 1.64 0 0 1 1.668-1.668h1.996c3.051 0 5.555-2.503 5.555-5.554C21.965 6.012 17.461 2 12 2Z",
);
pub(crate) const COLLECTION: Icon = view(
    0.59,
    "M3 5a9 3 0 1 0 18 0a9 3 0 1 0-18 0M3 5V19A9 3 0 0 0 21 19V5M3 12A9 3 0 0 0 21 12",
);
pub(crate) const LIMITS: Icon = Icon(
    -0.5,
    21.0,
    1.4,
    "M6.21 15.99a6.95 6.95 0 1 1 7.58 0M8.6 11.36L13.9 8.9L10.3 12Z",
);
pub(crate) const SUBSCRIPTIONS: Icon = line(
    "M4 5h16a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2zM2 10h20M6 14.5h4",
);
pub(crate) const SYNC: Icon = Icon(
    -0.94,
    25.78,
    2.0,
    "m17 18-1.535 1.605a5 5 0 0 1-8-1.5M17 22v-4h-4M20.996 15.251A4.5 4.5 0 0 0 17.495 8h-1.79a7 7 0 1 0-12.709 5.607M7 10v4h4M7 14l1.535-1.605a5 5 0 0 1 8 1.5",
);
pub(crate) const PLUGINS: Icon = line(
    "M15.39 4.39a1 1 0 0 0 1.68-.474 2.5 2.5 0 1 1 3.014 3.015 1 1 0 0 0-.474 1.68l1.683 1.682a2.414 2.414 0 0 1 0 3.414L19.61 15.39a1 1 0 0 1-1.68-.474 2.5 2.5 0 1 0-3.014 3.015 1 1 0 0 1 .474 1.68l-1.683 1.682a2.414 2.414 0 0 1-3.414 0L8.61 19.61a1 1 0 0 0-1.68.474 2.5 2.5 0 1 1-3.014-3.015 1 1 0 0 0 .474-1.68l-1.683-1.682a2.414 2.414 0 0 1 0-3.414L4.39 8.61a1 1 0 0 1 1.68.474 2.5 2.5 0 1 0 3.014-3.015 1 1 0 0 1-.474-1.68l1.683-1.682a2.414 2.414 0 0 1 3.414 0z",
);
pub(crate) const LEADERBOARD: Icon = view(
    1.0,
    "M9 21V4a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v17M9 10H4a1 1 0 0 0-1 1v10h18v-6a1 1 0 0 0-1-1h-5",
);
pub(crate) const STATUS: Icon = view(
    2.93,
    "M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2",
);
pub(crate) const HOME: Icon = view(
    2.0,
    "M15 21v-8a1 1 0 0 0-1-1h-4a1 1 0 0 0-1 1v8M3 10a2 2 0 0 1 .709-1.528l7-6a2 2 0 0 1 2.582 0l7 6A2 2 0 0 1 21 10v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
);
pub(crate) const TOOLS: Icon = view(
    2.0,
    "M12 8V4H8M6 8h12a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-8a2 2 0 0 1 2-2zM2 14h2M20 14h2M15 13v2M9 13v2",
);
pub(crate) const MODELS: Icon = view(
    1.56,
    "M12 12h.01M20.2 20.2c2.04-2.03.02-7.36-4.5-11.9-4.54-4.52-9.87-6.54-11.9-4.5-2.04 2.03-.02 7.36 4.5 11.9 4.54 4.52 9.87 6.54 11.9 4.5ZM15.7 15.7c4.52-4.54 6.54-9.87 4.5-11.9-2.03-2.04-7.36-.02-11.9 4.5-4.52 4.54-6.54 9.87-4.5 11.9 2.03 2.04 7.36.02 11.9-4.5Z",
);
pub(crate) const PROJECTS: Icon = view(
    2.0,
    "M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z",
);
/// The folder beside the name of a project.
pub(crate) const PROJECT: Icon = Icon(
    2.0,
    20.0,
    2.0,
    "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z",
);
pub(crate) const SESSIONS: Icon = view(
    2.93,
    "M16 10a2 2 0 0 1-2 2H6.828a2 2 0 0 0-1.414.586l-2.202 2.202A.71.71 0 0 1 2 14.286V4a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2zM20 9a2 2 0 0 1 2 2v10.286a.71.71 0 0 1-1.212.502l-2.202-2.202A2 2 0 0 0 17.172 19H10a2 2 0 0 1-2-2v-1",
);
pub(crate) const TRENDS: Icon = view(
    2.24,
    "M12 16v5M16 14.639V21M20 10.656V21M22 3l-8.646 8.646a.5.5 0 0 1-.708 0L9.354 8.354a.5.5 0 0 0-.707 0L2 15M4 18.463V21M8 14.656V21",
);
pub(crate) const OVERVIEW: Icon = line("M3 3v16a2 2 0 0 0 2 2h16M18 17V9M13 17V5M8 17v-3");
pub(crate) const CHEVRON_DOWN: Icon = line("m6 9 6 6 6-6");
pub(crate) const CHEVRON_UP: Icon = line("m6 15 6-6 6 6");
pub(crate) const CIRCLE: Icon = line("M4 12a8 8 0 1 0 16 0a8 8 0 1 0-16 0");
pub(crate) const ARROW_UP: Icon = line("M12 3 4 11h4.5v9h7v-9H20z");
pub(crate) const ARROW_DOWN: Icon = line("M12 21l8-8h-4.5V4h-7v9H4z");
pub(crate) const SEARCH: Icon = line("M3 11a8 8 0 1 0 16 0a8 8 0 1 0-16 0M21 21l-4.3-4.3");
pub(crate) const UNDO: Icon =
    line("M9 14 4 9l5-5M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5a5.5 5.5 0 0 1-5.5 5.5H11");
pub(crate) const REFRESH: Icon = Icon(
    1.0,
    22.14,
    3.4,
    "M18.75 6.02A8.6 8.6 0 1 1 9.46 4.17M9.46 11.08V2.76H1",
);
pub(crate) const RESET: Icon = line("M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8M3 3v5h5");
pub(crate) const SETTINGS: Icon = line(
    "M9.671 4.136a2.34 2.34 0 0 1 4.659 0 2.34 2.34 0 0 0 3.319 1.915 2.34 2.34 0 0 1 2.33 4.033 2.34 2.34 0 0 0 0 3.831 2.34 2.34 0 0 1-2.33 4.033 2.34 2.34 0 0 0-3.319 1.915 2.34 2.34 0 0 1-4.659 0 2.34 2.34 0 0 0-3.32-1.915 2.34 2.34 0 0 1-2.33-4.033 2.34 2.34 0 0 0 0-3.831A2.34 2.34 0 0 1 6.35 6.051a2.34 2.34 0 0 0 3.319-1.915M9 12a3 3 0 1 0 6 0a3 3 0 1 0-6 0",
);
pub(crate) const IMPORT: Icon =
    line("M12 15V3M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4M7 10l5 5 5-5");
pub(crate) const PHONE: Icon =
    line("M7 2h10a2 2 0 0 1 2 2v16a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2zM12 18h.01");
pub(crate) const QR_CODE: Icon = line(
    "M4 3h3a1 1 0 0 1 1 1v3a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1zM17 3h3a1 1 0 0 1 1 1v3a1 1 0 0 1-1 1h-3a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1zM4 16h3a1 1 0 0 1 1 1v3a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1v-3a1 1 0 0 1 1-1zM21 16h-3a2 2 0 0 0-2 2v3M21 21v.01M12 7v3a2 2 0 0 1-2 2H7M3 12h.01M12 3h.01M12 16v.01M16 12h1M21 12v.01M12 21v-1",
);
pub(crate) const COPY: Icon = line(
    "M10 8h10a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H10a2 2 0 0 1-2-2V10a2 2 0 0 1 2-2zM4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2",
);
pub(crate) const PASTE: Icon = line(
    "M11 14h10M16 4h2a2 2 0 0 1 2 2v1.344M17 18l4-4-4-4M8 4H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 1.793-1.113M9 2h6a1 1 0 0 1 1 1v2a1 1 0 0 1-1 1H9a1 1 0 0 1-1-1V3a1 1 0 0 1 1-1z",
);
pub(crate) const EDIT: Icon = line(
    "M13 21h8M15 5l4 4M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z",
);
pub(crate) const CHECK: Icon = Icon(0.0, 24.0, 3.0, "M20 6 9 17l-5-5");
pub(crate) const CLOSE: Icon = line("M18 6 6 18M6 6l12 12");
pub(crate) const REMOVE: Icon = line(
    "M10 11v6M14 11v6M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6M3 6h18M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2",
);
pub(crate) const SHOW: Icon = line(
    "M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0M9 12a3 3 0 1 0 6 0a3 3 0 1 0-6 0",
);
pub(crate) const HIDE: Icon = line(
    "M10.733 5.076a10.744 10.744 0 0 1 11.205 6.575 1 1 0 0 1 0 .696 10.747 10.747 0 0 1-1.444 2.49M14.084 14.158a3 3 0 0 1-4.242-4.242M17.479 17.499a10.75 10.75 0 0 1-15.417-5.151 1 1 0 0 1 0-.696 10.75 10.75 0 0 1 4.446-5.143M2 2l20 20",
);
pub(crate) const PIN: Icon = line(
    "M12 17v5M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V17h14v-1.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V6h1a2 2 0 0 0 0-4H8a2 2 0 0 0 0 4h1z",
);
pub(crate) const MORE: Icon = Icon(2.0, 20.0, 4.4, "M5 12h.01M12 12h.01M19 12h.01");
pub(crate) const EXTERNAL_LINK: Icon =
    line("M15 3h6v6M10 14 21 3M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6");
pub(crate) const ARROW_LEFT: Icon = line("m12 19-7-7 7-7M19 12H5");
pub(crate) const SORT: Icon = line("m21 16-4 4-4-4M17 20V4M3 8l4-4 4 4M7 4v16");
pub(crate) const BOTH_WAYS: Icon = line("M8 3 4 7l4 4M4 7h16M16 21l4-4-4-4M20 17H4");
/// One line with an arrow at both ends.
pub(crate) const SORT_LINE: Icon = line("M12 3v18M8 7l4-4 4 4M8 17l4 4 4-4");
/// The bolt of the live rate, from Basil Icons.
pub(crate) const ZAP: Icon =
    line("M13.32 3V10.75H18A35 35 0 0 1 9.81 21V13.31H5A35 35 0 0 1 13.32 3z");
pub(crate) const SWAP: Icon = line("M3 7h18M17 3l4 4-4 4M21 17H3M7 13l-4 4 4 4");
pub(crate) const CHEVRON_LEFT: Icon = line("m15 6-6 6 6 6");
pub(crate) const CHEVRON_RIGHT: Icon = line("m9 6 6 6-6 6");
/// Drawn for this app, for the bar of the yearly recap.
pub(crate) const PREVIOUS: Icon = Icon(0.0, 16.0, 1.4, "M10 3.5L5.5 8L10 12.5");
pub(crate) const NEXT: Icon = Icon(0.0, 16.0, 1.4, "M6 3.5L10.5 8L6 12.5");
pub(crate) const RECAP_PLAY: Icon = Icon(0.0, 16.0, 1.4, "M5.5 3.8v8.4L12 8z");
pub(crate) const RECAP_PAUSE: Icon = Icon(0.0, 16.0, 1.4, "M6 4v8M10 4v8");
pub(crate) const RECAP_STOP: Icon = Icon(0.0, 16.0, 1.4, "M4.8 4.8h6.4v6.4H4.8z");
pub(crate) const RECAP_COPY: Icon = Icon(
    0.0,
    16.0,
    1.4,
    "M5.5 6.5A1.2 1.2 0 0 1 6.7 5.3h5.6a1.2 1.2 0 0 1 1.2 1.2v5.6a1.2 1.2 0 0 1-1.2 1.2H6.7a1.2 1.2 0 0 1-1.2-1.2zM10.5 5.3V3.9A1.2 1.2 0 0 0 9.3 2.7H3.7A1.2 1.2 0 0 0 2.5 3.9v5.6a1.2 1.2 0 0 0 1.2 1.2h1.8",
);
/// Two lines that cross, for how ranks went.
pub(crate) const RANKS: Icon = Icon(
    0.0,
    16.0,
    1.5,
    "M1.5 11.5C5 11.5 5 4.5 8.5 4.5C12 4.5 11 8 14.5 8M1.5 4.5C5 4.5 5 11.5 8.5 11.5",
);
pub(crate) const TREND_PLAY: Icon =
    line("M5 5a2 2 0 0 1 3.008-1.728l11.997 6.998a2 2 0 0 1 .003 3.458l-12 7A2 2 0 0 1 5 19z");
pub(crate) const TREND_PAUSE: Icon = line(
    "M15 3h3a1 1 0 0 1 1 1v16a1 1 0 0 1-1 1h-3a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1zM6 3h3a1 1 0 0 1 1 1v16a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1z",
);
pub(crate) const EXCHANGE: Icon = line("M8 3 4 7l4 4M4 7h16m-4 14 4-4-4-4m4 4H4");
pub(crate) const REPLAY: Icon = Icon(
    0.0,
    16.0,
    1.4,
    "M12.5 8a4.5 4.5 0 1 1-1.6-3.4M11.2 2.2v2.6H8.6",
);
pub(crate) const SYSTEM_PAUSE: Icon = line(
    "M15 3h3a1 1 0 0 1 1 1v16a1 1 0 0 1-1 1h-3a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1zM6 3h3a1 1 0 0 1 1 1v16a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1z",
);
pub(crate) const SYSTEM_PLAY: Icon =
    line("M5 5a2 2 0 0 1 3.008-1.728l11.997 6.998a2 2 0 0 1 .003 3.458l-12 7A2 2 0 0 1 5 19z");
// The setup's icons.
pub(crate) const ONWARD: Icon = Icon(0.0, 14.0, 1.5, "M3.2 7h7.6M7.6 3.8L10.8 7l-3.2 3.2");
pub(crate) const LOCK: Icon = Icon(
    0.0,
    16.0,
    1.35,
    "M5.3 7.4h5.4a1.8 1.8 0 0 1 1.8 1.8v2.5a1.8 1.8 0 0 1-1.8 1.8H5.3a1.8 1.8 0 0 1-1.8-1.8V9.2a1.8 1.8 0 0 1 1.8-1.8zM5.6 7.4V5.5a2.4 2.4 0 0 1 4.8 0v1.9",
);
pub(crate) const PULSE: Icon = Icon(0.0, 16.0, 1.4, "M2.5 8.5h2.2l1.6-4.2 2.4 7.4 1.6-3.2h3.2");
pub(crate) const COIN: Icon = Icon(
    0.0,
    16.0,
    1.25,
    "M2.4 8a5.6 5.6 0 1 0 11.2 0a5.6 5.6 0 1 0-11.2 0M8 4.4v7.2M9.8 6.2c0-.75-.8-1.25-1.8-1.25c-1 0-1.7.45-1.7 1.15c0 .8.85 1.1 1.75 1.35.9.25 1.8.55 1.8 1.4 0 .75-.8 1.25-1.85 1.25c-1.05 0-1.85-.45-1.85-1.25",
);
pub(crate) const LAYERS: Icon = Icon(
    0.0,
    24.0,
    1.7,
    "m2 6 10-5 10 5-10 5zM2 11.5l10 5 10-5M2 17l10 5 10-5",
);
pub(crate) const COINS: Icon = Icon(
    0.0,
    24.0,
    1.7,
    "M2.5 6a7.5 3.5 0 1 0 15 0a7.5 3.5 0 1 0-15 0M2.5 6v5c0 1.8 3.5 3.5 7.5 3.5M2.5 11v5c0 2 3.5 3.5 7.5 3.5M17.5 6v2M11.5 16a5.5 5.5 0 1 0 11 0a5.5 5.5 0 1 0-11 0",
);
pub(crate) const POWER: Icon = Icon(0.0, 16.0, 1.45, "M8 2.5v5.5M5.2 4.3a5 5 0 1 0 5.6 0");
/// The bell of the Quota alerts plugin.
pub(crate) const BELL: Icon = Icon(
    0.0,
    64.0,
    3.0,
    "M18 43C22 39 22 34 22 29C22 23 26 19 32 19C38 19 42 23 42 29C42 34 42 39 46 43ZM28 48C30.7 51.3 33.3 51.3 36 48M32 16V19",
);
const fn thin(path: &'static str) -> Icon {
    Icon(0.0, 24.0, 1.6, path)
}
pub(crate) const DEVICE: Icon = thin("M5 4h14v12H5zM2 20h20l-3-4H5z");
pub(crate) const DEVICES: Icon = view(
    2.0,
    "M4 3h16a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM8 21h8M12 17v4",
);
pub(crate) const LAPTOP: Icon = line(
    "M18 5a2 2 0 0 1 2 2v8.526a2 2 0 0 0 .212.897l1.068 2.127a1 1 0 0 1-.9 1.45H3.62a1 1 0 0 1-.9-1.45l1.068-2.127A2 2 0 0 0 4 15.526V7a2 2 0 0 1 2-2zM20.054 15.987H3.946",
);
pub(crate) const SERVER: Icon = line(
    "M4 2h16a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2zM4 14h16a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2v-4a2 2 0 0 1 2-2zM6 6h.01M6 18h.01",
);
pub(crate) const CLOUD: Icon = line("M17.5 19H9a7 7 0 1 1 6.71-9h1.79a4.5 4.5 0 1 1 0 9Z");
pub(crate) const MINI: Icon = Icon(
    0.0,
    24.0,
    1.75,
    "M5.5 6h13a2.5 2.5 0 0 1 2.5 2.5v7a2.5 2.5 0 0 1-2.5 2.5h-13a2.5 2.5 0 0 1-2.5-2.5v-7a2.5 2.5 0 0 1 2.5-2.5zM7.5 12h.01",
);
pub(crate) const WORKSTATION: Icon = Icon(
    0.0,
    24.0,
    1.75,
    "M5 5h14a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2zM7 15h.01M11 15h.01M15 15h.01",
);
pub(crate) const LINK: Icon = thin(
    "M10 13a5 5 0 0 0 7 .5l3-3a5 5 0 0 0-7-7l-2 2M14 11a5 5 0 0 0-7-.5l-3 3a5 5 0 0 0 7 7l2-2",
);
pub(crate) const HOST: Icon =
    thin("M4 3h16v7H4zM4 14h16v7H4zM7 6.5h.01M7 17.5h.01M11 6.5h6M11 17.5h6");
pub(crate) const LINKED: Icon = thin("M3 12a9 9 0 1 0 18 0a9 9 0 1 0-18 0M8 12l3 3 5-6");
pub(crate) const UNLINKED: Icon = thin("M3 12a9 9 0 1 0 18 0a9 9 0 1 0-18 0M6 6l12 12");
pub(crate) const WAITING: Icon = thin("M12 3a9 9 0 0 1 9 9");
pub(crate) const CLOCK: Icon = line("M2 12a10 10 0 1 0 20 0a10 10 0 1 0-20 0M12 6v6l4 2");
pub(crate) const MESSAGE: Icon = view(
    2.93,
    "M22 17a2 2 0 0 1-2 2H6.828a2 2 0 0 0-1.414.586l-2.202 2.202A.71.71 0 0 1 2 21.286V5a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2z",
);
/// The bolt in the Dashboard.
pub(crate) const BOLT: Icon = line(
    "M4 14a1 1 0 0 1-.78-1.63l9.9-10.2a.5.5 0 0 1 .86.46l-1.92 6.02A1 1 0 0 0 13 10h7a1 1 0 0 1 .78 1.63l-9.9 10.2a.5.5 0 0 1-.86-.46l1.92-6.02A1 1 0 0 0 11 14z",
);
pub(crate) const INFO: Icon = line("M2 12a10 10 0 1 0 20 0a10 10 0 1 0-20 0M12 16v-4M12 8h.01");
pub(crate) const GLOBE: Icon = line(
    "M2 12a10 10 0 1 0 20 0a10 10 0 1 0-20 0M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20M2 12h20",
);
pub(crate) const BUG: Icon = line(
    "m8 2 1.88 1.88M14.12 3.88 16 2M9 7.13v-1a3.003 3.003 0 1 1 6 0v1M12 20c-3.3 0-6-2.7-6-6v-3a4 4 0 0 1 4-4h4a4 4 0 0 1 4 4v3c0 3.3-2.7 6-6 6M12 20v-9M6.53 9C4.6 8.8 3 7.1 3 5M6 13H2M3 21c0-2.1 1.7-3.9 3.8-4M20.97 5c0 2.1-1.6 3.8-3.5 4M22 13h-4M17.2 17c2.1.1 3.8 1.9 3.8 4",
);
pub(crate) const DIAGNOSTICS: Icon = line(
    "M11 2v2M5 2v2M5 3H4a2 2 0 0 0-2 2v4a6 6 0 0 0 12 0V5a2 2 0 0 0-2-2h-1M8 15a6 6 0 0 0 12 0v-3M18 10a2 2 0 1 0 4 0a2 2 0 1 0-4 0",
);

pub(crate) const ARCHIVE: Icon = line(
    "M3 3h18a1 1 0 0 1 1 1v3a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1zM4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8M10 12h4",
);
pub(crate) const PLUS: Icon = line("M5 12h14M12 5v14");
pub(crate) const SWITCH: Icon = line("M8 3 4 7l4 4M4 7h16m-4 14 4-4-4-4M20 17H4");
pub(crate) const HISTORY: Icon =
    line("M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8M3 3v5h5M12 7v5l4 2");
pub(crate) const PAUSE: Icon = line("M2 12a10 10 0 1 0 20 0a10 10 0 1 0-20 0M10 15V9M14 15V9");
pub(crate) const CALENDAR: Icon = line(
    "M8 2v4M16 2v4M5 4h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2zM3 10h18",
);

type Lines = Rc<[(Vec<Pos2>, bool)]>;
thread_local! {
    static LINES: RefCell<HashMap<&'static str, Lines>> = RefCell::default();
}

/// Paints the icon in the largest square around the center of `rect`.
pub(crate) fn paint(painter: &Painter, icon: Icon, rect: Rect, color: Color32) {
    let Icon(corner, extent, width, path) = icon;
    let scale = rect.width().min(rect.height()) / extent;
    let origin = rect.center() - Vec2::splat(extent * scale / 2.0);
    let stroke = Stroke::new(width * scale, color);
    // Each path is read once for the life of the window's thread.
    let lines = LINES.with_borrow_mut(|known| {
        let entry = known.entry(path);
        entry.or_insert_with(|| lines(path).into()).clone()
    });
    for (points, closed) in lines.iter() {
        let place = |point: Pos2| origin + (point - pos2(corner, corner)) * scale;
        if points.len() == 2 && points[0].distance(points[1]) < 0.1 {
            painter.circle_filled(place(points[0]), stroke.width * 0.55, color);
            continue;
        }
        let points = points.iter().copied().map(place).collect();
        painter.add(if *closed {
            Shape::closed_line(points, stroke)
        } else {
            Shape::line(points, stroke)
        });
    }
}

struct Reader<'a>(&'a str);

impl Reader<'_> {
    fn number(&mut self) -> f32 {
        self.0 = self.0.trim_start_matches([' ', ',']);
        let mut dot = false;
        let end = self.0.char_indices().find(|&(index, value)| match value {
            '.' => std::mem::replace(&mut dot, true),
            '-' => index != 0,
            _ => !value.is_ascii_digit(),
        });
        self.take(end.map_or(self.0.len(), |(index, _)| index))
    }

    fn flag(&mut self) -> bool {
        self.0 = self.0.trim_start_matches([' ', ',']);
        self.take(1) != 0.0
    }

    fn take(&mut self, length: usize) -> f32 {
        let (value, rest) = self.0.split_at(length);
        self.0 = rest;
        value.parse().expect("Icon path")
    }

    fn point(&mut self, from: Vec2) -> Pos2 {
        pos2(self.number(), self.number()) + from
    }
}

/// Reads the path commands these icons use and cuts curves into short segments. Each line
/// comes with whether it is closed.
fn lines(path: &str) -> Vec<(Vec<Pos2>, bool)> {
    let mut path = Reader(path);
    let mut lines: Vec<(Vec<Pos2>, bool)> = Vec::new();
    let mut at = Pos2::ZERO;
    let mut command = 'M';
    while !path.0.trim_start().is_empty() {
        path.0 = path.0.trim_start();
        if path.0.starts_with(|next: char| next.is_ascii_alphabetic()) {
            command = path.0.as_bytes()[0].into();
            path.0 = &path.0[1..];
        }
        let relative = command.is_ascii_lowercase();
        let from = if relative { at.to_vec2() } else { Vec2::ZERO };
        if command.eq_ignore_ascii_case(&'m') {
            at = path.point(from);
            lines.push((vec![at], false));
            command = if relative { 'l' } else { 'L' };
            continue;
        }
        let (points, closed) = lines.last_mut().expect("Icon path");
        match command.to_ascii_lowercase() {
            'l' => points.push(path.point(from)),
            'h' => points.push(pos2(path.number() + from.x, at.y)),
            'v' => points.push(pos2(at.x, path.number() + from.y)),
            'c' => {
                let [b, c, d] = std::array::from_fn(|_| path.point(from).to_vec2());
                points.extend((1..=8).map(|step| {
                    let t = step as f32 / 8.0;
                    let u = 1.0 - t;
                    let start = at.to_vec2() * u * u * u;
                    (start + b * 3.0 * u * u * t + c * 3.0 * u * t * t + d * t * t * t).to_pos2()
                }));
            }
            'a' => {
                let radius = vec2(path.number(), path.number());
                path.number();
                let (large, sweep) = (path.flag(), path.flag());
                arc(points, at, path.point(from), radius, large, sweep);
            }
            _ => {
                *closed = true;
                if points[0].distance(at) < 0.01 {
                    points.pop();
                }
                at = points[0];
                command = 'M';
                continue;
            }
        }
        at = *points.last().expect("Icon path");
    }
    lines
}

fn arc(points: &mut Vec<Pos2>, from: Pos2, to: Pos2, radius: Vec2, large: bool, sweep: bool) {
    // Work on a unit circle around the middle of the chord.
    let half = (from - to) / 2.0 / radius;
    let length = half.length().max(f32::EPSILON);
    let radius = radius * length.max(1.0);
    let half = half / length.max(1.0);
    let side = (1.0 / half.length_sq() - 1.0).max(0.0).sqrt();
    let side = if large == sweep { -side } else { side };
    let center = vec2(half.y, -half.x) * side;
    let start = (half - center).angle();
    let mut turn = (-half - center).angle() - start;
    if sweep && turn < 0.0 {
        turn += TAU;
    } else if !sweep && turn > 0.0 {
        turn -= TAU;
    }
    let steps = (turn.abs() / (PI / 12.0)).ceil().max(1.0);
    let middle = from + (to - from) / 2.0;
    points.extend((1..steps as usize).map(|step| {
        let angle = start + turn * step as f32 / steps;
        middle + (center + Vec2::angled(angle)) * radius
    }));
    points.push(to);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notice_credits_the_bolt_of_the_live_rate() {
        let notice = include_str!("../../scripts/packaging/licenses/interface-icons.txt");
        for part in [
            "Basil Icons by Craftwork: https://www.figma.com/community/file/931906394678748246",
            "https://creativecommons.org/licenses/by/4.0/",
        ] {
            assert!(notice.contains(part), "{part}");
        }
    }

    #[test]
    fn icon_paths_stay_inside_their_view() {
        for icon in [
            GENERAL,
            MAIN,
            WINDOW,
            APPEARANCE,
            COLLECTION,
            LIMITS,
            SUBSCRIPTIONS,
            SYNC,
            PLUGINS,
            ARCHIVE,
            STATUS,
            HOME,
            TOOLS,
            MODELS,
            PROJECTS,
            PROJECT,
            SESSIONS,
            TRENDS,
            OVERVIEW,
            CHEVRON_DOWN,
            CHEVRON_UP,
            UNDO,
            REFRESH,
            RESET,
            SETTINGS,
            IMPORT,
            COPY,
            QR_CODE,
            PASTE,
            EDIT,
            REMOVE,
            SHOW,
            HIDE,
            PIN,
            MORE,
            BELL,
            ZAP,
            SWAP,
            EXTERNAL_LINK,
            ARROW_LEFT,
            SORT,
            BOTH_WAYS,
            SEARCH,
            CHEVRON_LEFT,
            CHEVRON_RIGHT,
            PREVIOUS,
            NEXT,
            RECAP_PLAY,
            ONWARD,
            LOCK,
            PULSE,
            COIN,
            POWER,
            RECAP_PAUSE,
            RECAP_STOP,
            SYSTEM_PAUSE,
            SYSTEM_PLAY,
            RECAP_COPY,
            REPLAY,
            CIRCLE,
            ARROW_UP,
            ARROW_DOWN,
            DEVICE,
            DEVICES,
            LAPTOP,
            SERVER,
            CLOUD,
            MINI,
            WORKSTATION,
            LINK,
            HOST,
            LINKED,
            UNLINKED,
            WAITING,
            INFO,
            CLOCK,
            MESSAGE,
            BOLT,
            GLOBE,
            BUG,
            DIAGNOSTICS,
        ] {
            let Icon(corner, extent, _, path) = icon;
            let view = Rect::from_min_size(pos2(corner, corner), Vec2::splat(extent));
            for (points, _) in lines(path) {
                assert!(points.iter().all(|point| view.contains(*point)), "{path}");
            }
        }
        let (points, closed) = &lines("M2 12a10 10 0 1 0 20 0a10 10 0 1 0-20 0")[0];
        assert!(!closed && points.contains(&pos2(22.0, 12.0)));
        let far = |point: &Pos2| (point.distance(pos2(12.0, 12.0)) - 10.0).abs() > 0.01;
        assert!(!points.iter().any(far));
    }
}
