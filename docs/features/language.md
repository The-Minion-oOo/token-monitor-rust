# Language

[All features](../README.md#settings) · **Where:** Settings → General → Interface language · **Systems:** Windows, macOS, Linux

## Summary

The app speaks seven languages. A new installation follows your system's language in the setup, and you can change it at any time without a restart.

## Details

| Setting | Choices | Default |
| --- | --- | --- |
| Interface language | Auto (system), English, Traditional Chinese, Simplified Chinese, Korean, Japanese, Português (Brasil), Español | Auto (system) in a first setup |

A profile without a saved language uses English until you choose one.

### What follows the language

The pages, settings, tray menu and tooltip, Edge Dock and Bubble use it. Dates, number formats and some units change with it too. Appearance offers **Compact token units** for languages that have their own.

### Auto (system)

The app takes the first of your preferred system languages that it knows. Chinese picks Traditional for Taiwan, Hong Kong, Macau or a Traditional script, Simplified for a Simplified script or China, Singapore and Malaysia, and Traditional otherwise. If none matches, you get English.

| System | Where the list comes from |
| --- | --- |
| Windows | Your preferred display languages |
| macOS | Your preferred languages |
| Linux | `LANGUAGE`, then `LC_ALL`, `LC_MESSAGES` or `LANG` |

### Week start

While the computer hosts a Hub or is connected to one, This Week starts on Monday so all devices cover the same days. Otherwise the first system language with a known week decides.

### Missing text and errors

A phrase without a translation stays in English. If the saved choice can't be read, the menu is disabled and says so. A failed save keeps the current language.

### What is saved

`desktop-language.json` in the app's data folder. An import from Token Monitor can bring the language over. Nothing is sent anywhere.

## How it works

```mermaid
flowchart LR
  S["desktop-language.json"] --> O["Settings::open"]
  Y["System languages"] --> O
  O --> A["active Language"]
  A --> F["install fonts"]
  A --> T["text and phrase"]
  T --> C["catalog.rs"]
  T --> U["Every window"]
```

1. `Settings::open` reads the choice. For Auto, `Language::from_preferences` picks from `preferred_languages`.
2. `Settings::apply` installs the font that the language needs and repaints every window.
3. `Language::text` reads a named entry and `Language::phrase` looks up an English phrase, both in `catalog.rs`.
4. On macOS a small table of Mac wording wins. On other systems than Windows, the word "Windows" in a phrase is replaced.
5. The Chinese, Japanese and Korean fonts are cut down from Noto Sans CJK by `scripts/subset_desktop_fonts.py`.

### Code preview

From [`src/desktop_locale.rs`](../../src/desktop_locale.rs):

```rust
        let column = self.column();
        let names_windows = cfg!(not(any(windows, test))) && text.contains(WINDOWS);
        if column == 0 && !names_windows {
            return text;
        }
        let found = catalog::PHRASES.binary_search_by_key(&text, |row| row[0]);
        found.map_or(text, |row| match catalog::PHRASES[row][column] {
            text if names_windows => for_this_system(text),
            text => text,
        })
```

English is used as it is, and any phrase missing from the list stays English.

From [`src/desktop_locale.rs`](../../src/desktop_locale.rs):

```rust
    pub(crate) fn choose(&mut self, choice: Language, ctx: &Context) -> bool {
        if self.unavailable {
            return false;
        }
        self.save_error = profile_json::write(&self.path, &Saved { language: choice }).is_err();
        if !self.save_error {
            self.apply(ctx, choice);
        }
        !self.save_error
    }
```

A language only takes effect once it has been saved.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/language.rs`](../../src/language.rs) | The list of languages, preferences and dates | `Language` |
| [`src/language/system.rs`](../../src/language/system.rs) | Asks each system for languages and week start | `preferred_languages` |
| [`src/desktop_locale.rs`](../../src/desktop_locale.rs) | Translation lookup and the setting | `Settings` |
| [`src/desktop_locale/catalog.rs`](../../src/desktop_locale/catalog.rs) | Every translated text | `Text` |
| [`scripts/subset_desktop_fonts.py`](../../scripts/subset_desktop_fonts.py) | Builds the CJK fonts | `font_subset` |

## Limits

- The two Chinese choices, Korean and Japanese are listed by their English names.
- The headless agent has its own setup and doesn't use this setting.
- Discord activity text is in English.

## More

[First setup](first-setup.md) · [Appearance](appearance.md) · [Import](import.md) · [Headless agent](headless-agent.md)

Older notes: [Desktop guide](../DESKTOP_GUIDE.md)
