# Main window, shortcut and start at login

[All features](../README.md#around-your-desktop) · **Where:** Settings → Window → Main Window, and Settings → General · **Systems:** Windows, macOS, Linux

## Summary

Choose how the main window sits on your desktop, set a keyboard shortcut to show and hide it, and let the app start when you sign in. The shortcut and start at login are off until you set them.

## Details

### Window modes and the pin

| Mode | What it does |
| --- | --- |
| Normal window | An ordinary window |
| Floating above apps | Stays on top |
| Desktop pinned | Stays behind other apps, can't be dragged or resized |

Change it with **Display mode** here, the pin button in the title bar (each click goes to the next mode) or **Window Presentation** in the [tray](tray.md) menu.

### Settings

| Setting | Choices | Default |
| --- | --- | --- |
| Display mode | Normal window, Floating above apps, Desktop pinned | Normal window |
| Keep above taskbar (Experimental) | On, Off (Windows, for a floating window or the bubble) | Off |
| Shortcut | A key combination | None |
| Hide taskbar icon (under Window → Tray) | On, Off | Off |
| Start at login (under General) | On, Off | Off |

### Global shortcut

Click **Record** and press the keys. Use Ctrl or Alt (Command, Control or Option on a Mac), optionally Shift, and a letter, number, F1 to F24 except F12, Space, Tab or Enter. Esc cancels. Delete, Backspace or **Clear** turns it off.

The shortcut shows the window, and hides it if it's already in front. If another app owns the combination, you're told and your old shortcut stays.

### Size and place

The window opens at the size and place you left it. A new profile starts at 340 by 650. If the old place isn't on any display, it opens somewhere visible. Opening the app a second time shows the copy that is already running for that profile.

### Start at login

| System | How |
| --- | --- |
| Windows | An entry in your account's Run list for this copy of the app |
| macOS | A login item, listed in System Settings |
| Linux | An entry in the desktop's autostart folder |

On Windows, if another copy is registered you can update or remove that entry. If you move the portable folder, turn it on again from the new place. A copy running with its own separate profile can't change it.

### Closing

With a tray icon, closing hides the window. Without one, closing quits. Where nothing could bring a hidden window back, it is minimized instead.

### What is saved

In the app's data folder: `window-mode.json`, `main-window.json`, `shortcuts.json`, `hide-taskbar.json` and `keep-above-taskbar.json`. Start at login is kept by the system itself. Nothing leaves the computer.

## How it works

```mermaid
flowchart LR
  K["Global shortcut"] --> L["Listener"]
  L --> A["Action::Shortcut"]
  A --> V["set_visible"]
  C["Chrome<br/>pin and mode"] --> J["window-mode.json"]
  C --> W["Main window"]
  V --> W
  W --> P["Placement::follow"]
  P --> M["main-window.json"]
```

1. `Chrome::open` reads the window mode and the taskbar choices. `Chrome::set_window_mode` saves and applies a change.
2. `shortcuts::Settings::apply` registers the new combination before it drops the old one.
3. Windows uses `RegisterHotKey`. macOS and X11 use the `global_hotkey` library.
4. `Placement::follow` notes the window's place and saves it once it rests.
5. Start at login is `startup.rs` on Windows, with its own version for macOS and Linux.

### Code preview

From [`src/windows.rs`](../../src/windows.rs):

```rust
                Action::Shortcut => {
                    let was_focused =
                        frame_window(frame).is_some_and(|window| system::is_in_front(ctx, window));
// …
                    self.set_visible(ctx, !was_focused);
                }
```

The shortcut hides the window only when it is the one in front.

From [`src/windows/dashboard_display_mode.rs`](../../src/windows/dashboard_display_mode.rs):

```rust
    pub(super) fn level(self) -> WindowLevel {
        if self == Self::Floating {
            WindowLevel::AlwaysOnTop
        } else {
            WindowLevel::Normal
        }
    }
```

Only the floating mode keeps the window on top.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/chrome.rs`](../../src/windows/chrome.rs) | Title bar, pin, window mode, taskbar | `Chrome` |
| [`src/windows/main_placement.rs`](../../src/windows/main_placement.rs) | Keeps size and place | `Placement` |
| [`src/windows/shortcuts.rs`](../../src/windows/shortcuts.rs) | Records and registers the shortcut | `Chord` |
| [`src/windows/startup.rs`](../../src/windows/startup.rs) | Start at login on Windows | `Settings` |
| [`src/windows/mac/startup.rs`](../../src/windows/mac/startup.rs) | Login item on macOS | `Settings` |
| [`src/windows/unix/startup.rs`](../../src/windows/unix/startup.rs) | Autostart entry on Linux | `Settings` |

## Limits

- Wayland without X11 gives no window place back, no global shortcut and no way to hide the window.
- A program run outside an app bundle on a Mac can't be a login item.
- A full Windows sign-out and sign-in hasn't been tested.

## More

[Tray](tray.md) · [Floating Bubble](floating-bubble.md) · [First setup](first-setup.md)

Test results: [Windows shortcuts](../WINDOWS_SHORTCUTS.md)
