//! The frosted material of macOS behind a window.

use super::surface::image;
use objc2::rc::Retained;
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSImage, NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState,
    NSVisualEffectView,
};
use objc2_foundation::{NSEdgeInsets, NSPoint, NSRect, NSSize};

/// How round the corners of every window are, in points.
pub(super) fn corner() -> i32 {
    // macOS 26 made its own windows rounder. Its kernel is version 25.
    let kernel = super::system::version().map_or(0, |[major, ..]| major);
    if kernel >= 25 { 14 } else { 10 }
}

/// Always in its active look, like the window of a heads-up display.
pub(super) fn view(mtm: MainThreadMarker) -> Retained<NSVisualEffectView> {
    let first = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
    let view = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), first);
    view.setMaterial(NSVisualEffectMaterial::HUDWindow);
    view.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
    view.setState(NSVisualEffectState::Active);
    view
}

pub(super) fn set_dark(view: &NSVisualEffectView, dark: bool) {
    let name = unsafe {
        if dark {
            NSAppearanceNameDarkAqua
        } else {
            NSAppearanceNameAqua
        }
    };
    view.setAppearance(NSAppearance::appearanceNamed(name).as_deref());
}

/// Shows the material only where these pixels aren't transparent.
pub(super) fn mask(
    view: &NSVisualEffectView,
    mut pixels: Vec<[u8; 4]>,
    [width, height]: [i32; 2],
    size: NSSize,
) -> bool {
    let picture = image(&mut pixels, width, height);
    let picture =
        picture.map(|picture| NSImage::initWithCGImage_size(NSImage::alloc(), &picture, size));
    view.setMaskImage(picture.as_deref());
    picture.is_some()
}

/// Rounds the corners off, whatever size the window gets.
pub(super) fn round(view: &NSVisualEffectView, radius: i32) {
    // Four pixels to the point are sharp on every display.
    const SHARP: i32 = 4;
    let side = 2 * radius + 1;
    let pixels = side * SHARP;
    let middle = f64::from(radius * SHARP);
    let part = |at: i32| {
        let at = f64::from(at) + 0.5;
        (middle - at)
            .max(at - (f64::from(pixels) - middle))
            .max(0.0)
    };
    let mut drawn = Vec::with_capacity((pixels * pixels) as usize);
    for y in 0..pixels {
        for x in 0..pixels {
            let cover = (middle - part(x).hypot(part(y)) + 0.5).clamp(0.0, 1.0);
            drawn.push([(cover * 255.0).round() as u8; 4]);
        }
    }
    let size = NSSize::new(f64::from(side), f64::from(side));
    if mask(view, drawn, [pixels; 2], size)
        && let Some(picture) = view.maskImage()
    {
        let radius = f64::from(radius);
        picture.setCapInsets(NSEdgeInsets {
            top: radius,
            left: radius,
            bottom: radius,
            right: radius,
        });
    }
}
