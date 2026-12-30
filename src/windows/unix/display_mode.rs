//! The Dashboard's window on Linux, where winit sets everything that the mode asks for.

use super::super::chrome::edges;
use super::super::native::HWND;
use super::{Caption, Mode, PointerFrame, Presentation};
use eframe::egui::{Context, InputState, PointerButton, Rect, ViewportCommand};

#[derive(Default)]
pub(in crate::windows) struct Native {
    attached: bool,
}

/// Only Windows says when each move of the pointer happened. egui's own times are used here.
#[derive(Clone, Default)]
pub(in crate::windows) struct PointerTiming;

impl PointerTiming {
    pub(in crate::windows) fn take(&self, _input: &InputState) -> PointerFrame {
        PointerFrame::default()
    }
}

/// Moves and resizes the window as Windows does it by its own title bar and edges.
pub(in crate::windows) fn drag(ctx: &Context, mode: Mode, caption: Rect, controls: [Rect; 3]) {
    if mode == Mode::Desktop {
        return;
    }
    edges(ctx);
    let on_caption = |input: &InputState| {
        let at = input.pointer.interact_pos();
        at.is_some_and(|at| {
            caption.contains(at) && !controls.iter().any(|control| control.contains(at))
        })
    };
    let (pressed, double, maximized) = ctx.input(|input| {
        let here = on_caption(input);
        let primary = PointerButton::Primary;
        let double = here && input.pointer.button_double_clicked(primary);
        let maximized = input.viewport().maximized == Some(true);
        (
            here && input.pointer.button_pressed(primary),
            double,
            maximized,
        )
    });
    // An open menu or a sheet above the title bar keeps its clicks.
    let free = ctx
        .input(|input| input.pointer.interact_pos())
        .is_some_and(|at| {
            let layer = ctx.layer_id_at(at);
            layer.is_none_or(|layer| layer.order == eframe::egui::Order::Background)
        });
    if double && free {
        ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    } else if pressed && free {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

impl Native {
    pub(in crate::windows) fn pointer_timing(&self) -> PointerTiming {
        PointerTiming
    }

    pub(in crate::windows) fn attached(&self) -> bool {
        self.attached
    }

    pub(in crate::windows) fn sync(
        &mut self,
        mode: Mode,
        _caption: Option<Caption>,
        _root: HWND,
        observe: bool,
    ) -> Option<Presentation> {
        self.attached = true;
        observe.then(|| Presentation {
            mode,
            topmost: mode == Mode::Floating,
            resizable: mode != Mode::Desktop,
            maximizable: mode.can_maximize(),
            move_locked: mode == Mode::Desktop,
        })
    }

    pub(in crate::windows) fn clear(&mut self) {
        self.attached = false;
    }
}

/// The other windows need no handle on Linux, so the one of the app stands for them.
#[cfg(target_os = "linux")]
mod windows {
    use super::HWND;

    pub(in crate::windows) fn is_dashboard(_window: HWND) -> bool {
        true
    }

    pub(in crate::windows) fn find(root: HWND) -> Option<HWND> {
        Some(root)
    }

    pub(in crate::windows) fn find_titled(root: HWND, _name: &'static str) -> Option<HWND> {
        Some(root)
    }
}

#[cfg(target_os = "macos")]
mod windows {
    use super::HWND;
    use crate::windows::dashboard_display_mode::TITLE;
    use crate::windows::native::{titled, window};

    pub(in crate::windows) fn is_dashboard(own: HWND) -> bool {
        window(own).is_some_and(|window| window.title().to_string() == TITLE)
    }

    pub(in crate::windows) fn find(_root: HWND) -> Option<HWND> {
        titled(TITLE)
    }

    pub(in crate::windows) fn find_titled(_root: HWND, name: &'static str) -> Option<HWND> {
        titled(name)
    }
}

pub(in crate::windows) use windows::*;
