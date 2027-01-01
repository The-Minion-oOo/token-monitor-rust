# First setup

[All features](../README.md#settings) · **Where:** opens on a new installation, or Settings → General → Advanced → Replay setup · **Systems:** Windows, macOS, Linux

## Summary

A short four-step window that shows which AI tools were found and lets you choose where the app appears and how it looks. You can skip it and change everything later in Settings. An update doesn't open it.

## Details

### The steps

| Step | What you see and choose |
| --- | --- |
| 1. Welcome | The tools found so far, and a privacy line |
| 2. Discover your AI tools | Each tool with this month's tokens and limits, and a note about WSL on Windows |
| 3. Choose your desktop presence | Main window, Edge Dock, System Tray |
| 4. Look & preferences | Material, theme, accent color, collection speed, currency, launch at login, update checks |

The language menu sits in the top bar. **Back**, **Continue** and **Skip** move through it. The arrow keys, Enter (continue) and Escape (skip) work when no control has the keyboard.

### Starting values on a new installation

| Setting | Default |
| --- | --- |
| Language | Auto (system) |
| Presence | Main window and System Tray on, Edge Dock off |
| Material | The first one your system offers |
| Appearance | Auto |
| Accent | Monochrome |
| Collection | Live |
| Check GitHub for updates | Off |

Turning off the main window keeps the tray icon on, and the other way round, so the app can always be opened.

### What happens when

Language and look are previewed as you pick them. Everything else is saved only on the last step (**Enter Token Monitor**). If something can't be saved, the window stays open and says so.

**Skip** on a first run keeps the shown language, takes back the look you tried and counts the setup as done. In a replay it takes back language and look and changes nothing.

Until a first setup is over, the main window waits for it, and limit checks and price downloads don't start. Usage from local logs is scanned so the setup can show it.

### Replay

A replay starts from your current settings and only changes what you pick. Colors you set yourself stay.

### When there is no data

While the scan runs you see a spinner and placeholders. With no logs, it says the watcher is ready and that usage appears once you start a session.

### What is saved

`setup.json` records whether it was completed. The choices go into the same files as in Settings. Profiles from before this setup have no such file and never see it on their own.

## How it works

```mermaid
sequenceDiagram
  participant App as TrayApp
  participant Win as Setup window
  participant Set as Settings files
  App->>Win: open_setup with current choices
  App->>Win: publish_setup with tools found
  Win->>App: Event Try
  App->>Win: preview language and look
  Win->>App: Event Finish or Skip
  App->>Set: save the choices and setup.json
```

1. `Setup::open` marks a new profile as due.
2. `TrayApp::open_setup` fills in the starting `Choices` and shows the window.
3. `TrayApp::publish_setup` feeds it a `Discovery` of tools from usage and limit readings.
4. `try_setup` previews, `finish_setup` saves each choice, `skip_setup` takes back what was only tried.

### Code preview

From [`src/windows/setup.rs`](../../src/windows/setup.rs):

```rust
    fn toggled(mut self, surface: Surface) -> Self {
        match surface {
            Surface::Main => {
                self.main = !self.main;
                self.tray |= !self.main;
            }
            Surface::Dock => self.dock = !self.dock,
            Surface::Tray => {
                self.tray = !self.tray;
                self.main |= !self.tray;
            }
        }
        self
    }
```

You can't switch off both the main window and the tray icon.

From [`src/windows/setup.rs`](../../src/windows/setup.rs):

```rust
        // The setup of a new installation is only over once every choice is kept.
        if first && saved {
            saved = self.setup.save(true).is_ok();
            if saved {
                self.start_prices();
            }
        }
```

A first setup counts as finished only when all choices were saved.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/setup.rs`](../../src/windows/setup.rs) | State, choices, finishing and skipping | `Setup` |
| [`src/windows/setup/view.rs`](../../src/windows/setup/view.rs) | The four screens | `View` |
| [`src/windows/setup/scenes.rs`](../../src/windows/setup/scenes.rs) | The small pictures | `fill` |
| [`src/windows/advanced_settings.rs`](../../src/windows/advanced_settings.rs) | The Replay setup button | `version` |

## Limits

- The Floating Bubble isn't offered here.
- Where there are no small windows (Wayland without X11), the Edge Dock card is left out.
- Launch at login is disabled for a copy that can't register itself.

## More

[Language](language.md) · [Appearance](appearance.md) · [Edge Dock](edge-dock.md) · [Tray](tray.md) · [Updates and support](updates-and-support.md)

Older notes and checks: [Desktop parity](../DESKTOP_PARITY.md)
