//! Lets screen readers open and close what a control unfolds.

use eframe::egui::accesskit::Action;
use eframe::egui::{Context, Event, Plugin, RawInput};

/// egui only answers a press. Windows offers "expand" and "collapse" in its place for a
/// control that says whether it is open, and only the one that changes it, so both are a press.
struct Presses;

impl Plugin for Presses {
    fn debug_name(&self) -> &'static str {
        "expand-requests"
    }

    fn input_hook(&mut self, _ctx: &Context, input: &mut RawInput) {
        for event in &mut input.events {
            if let Event::AccessKitActionRequest(request) = event
                && matches!(request.action, Action::Expand | Action::Collapse)
            {
                request.action = Action::Click;
            }
        }
    }
}

pub(crate) fn follow_expand_requests(ctx: &Context) {
    ctx.add_plugin(Presses);
}
