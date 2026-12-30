use crate::screen_geometry::Rect;
use eframe::egui::Context;
use objc2::rc::Retained;
use objc2::runtime::NSObjectProtocol;
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityButtonRole, NSAccessibilityFrameInView, NSBackingStoreType,
    NSColor, NSEvent, NSFont, NSPanel, NSStatusWindowLevel, NSTextAlignment, NSTextField,
    NSTrackingArea, NSTrackingAreaOptions, NSView, NSWindowCollectionBehavior,
    NSWindowOrderingMode, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use objc2_quartz_core::CACornerMask;
use serde::Serialize;
use std::cell::Cell;

struct Pointer {
    hovering: Cell<bool>,
    clicked: Cell<bool>,
    pressed: Cell<bool>,
    ctx: Context,
}

impl Pointer {
    fn hover(&self, value: bool) {
        self.hovering.set(value);
        self.ctx.request_repaint();
    }

    fn click(&self) {
        self.clicked.set(true);
        self.ctx.request_repaint();
    }
}

define_class!(
    // NSView is subclassed for pointer callbacks on the AppKit thread.
    #[unsafe(super = NSView)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Pointer]
    struct OverlayPointerView;

    unsafe impl NSObjectProtocol for OverlayPointerView {}

    impl OverlayPointerView {
        #[unsafe(method(accessibilityFrame))]
        fn accessibility_frame(&self) -> NSRect {
            NSAccessibilityFrameInView(self, self.bounds())
        }

        #[unsafe(method(accessibilityPerformPress))]
        fn accessibility_press(&self) -> bool {
            let pointer = self.ivars();
            let ready = self.window().is_some_and(|window| window.isVisible());
            if ready {
                pointer.pressed.set(true);
                pointer.ctx.request_repaint();
            }
            ready
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.ivars().hover(true);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.ivars().hover(false);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            self.ivars().click();
        }
    }
);

impl OverlayPointerView {
    fn new(ctx: &Context, mtm: MainThreadMarker, label: &str) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Pointer {
            hovering: Cell::new(false),
            clicked: Cell::new(false),
            pressed: Cell::new(false),
            ctx: ctx.clone(),
        });
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
        // NSView initializes the superclass while the Rust ivars stay attached.
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        view.setAccessibilityElement(true);
        // AppKit provides an immutable, process-wide role string.
        view.setAccessibilityRole(Some(unsafe { NSAccessibilityButtonRole }));
        view.setAccessibilityLabel(Some(&NSString::from_str(label)));
        view.setAccessibilityEnabled(true);
        let options = NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::ActiveAlways
            | NSTrackingAreaOptions::InVisibleRect;
        // The view owns the tracking area and receives the pointer callbacks.
        let tracking = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                frame,
                options,
                Some(&view),
                None,
            )
        };
        view.addTrackingArea(&tracking);
        view
    }
}

pub(super) struct NativePanel {
    pub(super) window: Retained<NSPanel>,
    content: Retained<NSView>,
    pointer: Retained<OverlayPointerView>,
}

#[derive(Serialize)]
pub(super) struct AccessibleControl {
    element: bool,
    enabled: bool,
    role: Option<String>,
    label: Option<String>,
    frame: Rect,
}

pub(super) fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
}

pub(super) fn bounds(native: NSRect) -> Rect {
    Rect {
        x: native.origin.x,
        y: native.origin.y,
        width: native.size.width,
        height: native.size.height,
    }
}

impl NativePanel {
    pub(super) fn new(ctx: &Context, mtm: MainThreadMarker, label: &str) -> Self {
        let first = rect(0.0, 0.0, 1.0, 1.0);
        let window = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            first,
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        window.setFloatingPanel(true);
        window.setBecomesKeyOnlyIfNeeded(true);
        window.setMovable(false);
        window.setHidesOnDeactivate(false);
        window.setOpaque(false);
        window.setBackgroundColor(Some(&NSColor::clearColor()));
        window.setLevel(NSStatusWindowLevel);
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        let content = NSView::initWithFrame(NSView::alloc(mtm), first);
        content.setWantsLayer(true);
        let pointer = OverlayPointerView::new(ctx, mtm, label);
        content.addSubview(&pointer);
        window.setContentView(Some(&content));
        Self {
            window,
            content,
            pointer,
        }
    }

    pub(super) fn label(&self, mtm: MainThreadMarker, size: f64) -> Retained<NSTextField> {
        let label = NSTextField::labelWithString(&NSString::from_str(""), mtm);
        label.setAlignment(NSTextAlignment::Center);
        label.setTextColor(Some(&NSColor::whiteColor()));
        label.setFont(Some(&NSFont::systemFontOfSize(size)));
        self.content.addSubview_positioned_relativeTo(
            &label,
            NSWindowOrderingMode::Below,
            Some(&self.pointer),
        );
        label
    }

    pub(super) fn resize(&self, frame: Rect) {
        self.window
            .setFrame_display(rect(frame.x, frame.y, frame.width, frame.height), true);
        self.pointer
            .setFrame(rect(0.0, 0.0, frame.width, frame.height));
    }

    pub(super) fn show(&self, radius: f64, corners: CACornerMask, shadow: bool) {
        if let Some(layer) = self.content.layer() {
            layer.setBackgroundColor(Some(&NSColor::blackColor().CGColor()));
            layer.setMasksToBounds(true);
            layer.setMaskedCorners(corners);
            layer.setCornerRadius(radius);
        }
        self.window.setHasShadow(shadow);
        if !self.window.isVisible() {
            self.window.orderFrontRegardless();
        }
    }

    pub(super) fn is_hovered(&self) -> bool {
        self.pointer.ivars().hovering.get()
    }

    pub(super) fn take_click(&self) -> bool {
        self.pointer.ivars().clicked.replace(false)
    }

    pub(super) fn take_press(&self) -> bool {
        self.pointer.ivars().pressed.replace(false)
    }

    pub(super) fn test_press(&self) {
        let view: &NSView = &self.pointer;
        view.accessibilityPerformPress();
    }

    pub(super) fn accessible_control(&self) -> Option<AccessibleControl> {
        let view: &NSView = &self.pointer;
        self.window.isVisible().then(|| AccessibleControl {
            element: view.isAccessibilityElement(),
            enabled: view.isAccessibilityEnabled(),
            role: view.accessibilityRole().map(|value| value.to_string()),
            label: view.accessibilityLabel().map(|value| value.to_string()),
            frame: bounds(view.accessibilityFrame()),
        })
    }

    pub(super) fn hover(&self, value: bool) {
        self.pointer.ivars().hover(value);
    }

    pub(super) fn click(&self) {
        self.pointer.ivars().click();
    }

    pub(super) fn hide(&self) -> bool {
        let visible = self.window.isVisible();
        if visible {
            self.window.orderOut(None);
        }
        self.pointer.ivars().hovering.set(false);
        self.pointer.ivars().clicked.set(false);
        self.pointer.ivars().pressed.set(false);
        visible
    }
}

impl Drop for NativePanel {
    fn drop(&mut self) {
        self.hide();
    }
}
