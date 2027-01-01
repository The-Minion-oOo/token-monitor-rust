# Appearance

[All features](../README.md#settings) · **Where:** Settings → Appearance · **Systems:** Windows, macOS, Linux

## Summary

Pick the theme, colors, glass effect, fonts and size of the app, and decide what moves. Changes apply and save right away, and a new profile follows the light or dark setting of your system.

## Details

### Theme and colors

**Interface Theme** offers Follow system, Light, Dark and Classic. **Custom colors and theme code** changes background, text, muted text, accent and chart colors, each with a HEX picker. A changed color has an undo arrow. You can copy a theme code to share the five colors, or paste one to apply it. Follow system keeps separate edits for Light and Dark.

**Vendor Colors** changes the color of each tool, model vendor and quota provider.

### Glass and background

| Setting | Choices | Default |
| --- | --- | --- |
| Glass Backdrop (not on Linux) | System, Transparent | System |
| Windows Glass Style (Windows) | Acrylic, Accent Blur, Mica, Mica Alt | Acrylic |
| Glass | 0 to 100% | 35% (68% on Linux) |
| Depth | 0 to 100% | 0 |
| Background image | PNG or JPEG, or none | None |
| Image opacity | 0 to 100%, shown with an image | 28% |

The [Edge Dock](edge-dock.md) follows the glass unless you change its own style. When Windows turns transparency effects off, surfaces are plain.

### Text, fonts and zoom

| Setting | Choices | Default |
| --- | --- | --- |
| Text size | Standard, Larger (110%), Largest (120%) | Standard |
| Zoom | 70 to 160% | 100% |
| Interface font | App default, System UI, Monospace, Custom… | App default |
| Display font (large totals) | Follow interface, App default, System UI, Monospace, Custom… | App default |

Ctrl with plus, minus or 0 changes the zoom (also Command on a Mac). A custom font is a list of installed names. If none is installed, the default is shown and you're told.

### Numbers and motion

| Setting | Choices | Default |
| --- | --- | --- |
| Show compact token total | On, Off | Off |
| Compact detail tokens | On, Off | Off |
| Show live token rate | On, Off | Off |
| Reduce Motion | System, On, Off | System |
| Token number animation | Digit roll, Count up | Digit roll (Count up for older profiles) |

Under **Advanced**: Swap Settings and Refresh buttons (off), Live Indicator, Tool Icons and Use Title Icon (all on).

With **Compact detail tokens**, click a number to see the exact count for a moment.

### When something goes wrong

An unreadable settings file is left alone. The next change keeps a copy of a damaged one beside the new file. A failed save says so and restores the old look.

### What is saved

`appearance.json`, `fonts.json`, `display.json` and `background-image.png` in the app's data folder. The image is a resized copy of yours. Nothing is sent anywhere.

## How it works

```mermaid
flowchart LR
  U["Settings controls"] --> D["draft Profile"]
  D --> P["preview: palette, text size, glass"]
  P --> W["All app windows"]
  D -->|"control released"| S["appearance.json"]
  T["System theme"] --> P
  F["fonts.json"] --> P
```

1. `Settings::open` loads the `Profile` and applies it.
2. Controls edit a draft, and `Profile::preview` shows it at once.
3. `Settings::settle` saves when you let go of the pointer or arrow key. Zoom is applied then.
4. `theme::Settings` builds the five colors, and `Palette::new` derives every other shade.
5. Fonts, motion options and the background image have their own files and modules.

### Code preview

From [`src/windows/appearance.rs`](../../src/windows/appearance.rs):

```rust
    fn settle(&mut self, ctx: &Context) {
        use egui::Key::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp};

        let held = [ArrowLeft, ArrowRight, ArrowUp, ArrowDown];
        if self.draft == self.saved
            || self.tried == Some(self.draft)
            || ctx.egui_is_using_pointer()
            || ctx.input(|input| held.into_iter().any(|key| input.key_down(key)))
        {
            return;
        }
        self.tried = None;
        self.save_draft(ctx);
    }
```

A value you're still dragging is only shown, not saved.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/appearance.rs`](../../src/windows/appearance.rs) | The page, saved look and palette | `Palette` |
| [`src/windows/theme.rs`](../../src/windows/theme.rs) | Themes, colors and theme codes | `Choice` |
| [`src/windows/font_settings.rs`](../../src/windows/font_settings.rs) | Interface and display fonts | `Preset` |
| [`src/windows/background_image.rs`](../../src/windows/background_image.rs) | Imports and paints the image | `BackgroundImage` |
| [`src/windows/display_options.rs`](../../src/windows/display_options.rs) | Motion and advanced switches | `Options` |
| [`src/windows/color_picker.rs`](../../src/windows/color_picker.rs) | The color picker | `Editor` |
| [`src/desktop_look.rs`](../../src/desktop_look.rs) | Colors shared by the controls | `Look` |

## Limits

- Linux has no glass materials to choose.
- Tool row order and visibility are under Settings → Collection, not here.

## More

[Edge Dock](edge-dock.md) · [Floating Bubble](floating-bubble.md) · [Language](language.md) · [Home](home.md)

Test results: [Windows appearance](../WINDOWS_APPEARANCE.md)
