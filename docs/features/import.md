# Import from Token Monitor

[All features](../README.md#settings) · **Where:** Settings → Import · **Systems:** Windows, macOS, Linux

## Summary

This copies display settings and archived daily token totals from the Token Monitor desktop app into a new, separate profile. Your current profile and the Token Monitor files are not changed. Accounts and keys are not copied.

## Details

### Steps

1. Check the **Token Monitor settings folder** and **daily archive folder**. They are filled in with the usual location.
2. Choose a **New Rust profile folder**. It must not exist yet.
3. Select **Preview import** and read what will come over.
4. Select **Create imported profile**, then **Open imported profile**.

| System | Usual Token Monitor folder |
| --- | --- |
| Windows | `%APPDATA%\Token Monitor` |
| macOS | `~/Library/Application Support/Token Monitor` |
| Linux | `$XDG_CONFIG_HOME/Token Monitor` or `~/.config/Token Monitor` |

### What comes over

| Copied | Not copied |
| --- | --- |
| Language, text size and zoom | Accounts, keys and cookies |
| Number units and interface theme | Hub address and secret |
| Home sections and page order | Logs and sessions |
| Subscriptions and currency | Settings the app does not know |
| Archived daily token totals | Costs of archived days |

Values the app does not understand are left out. The new profile shows the totals under **Imported daily usage**. Live usage is still read from the tools' own logs.

### Safety checks

Folders must be on this computer, and the new one must be outside the source folders. If the source files change between preview and import, you are asked to preview again. The profile is built in a temporary folder and moved into place only when complete.

### From a terminal

`--preview-import <settings folder> <archive folder>` prints a summary. `--import-profile` takes a third argument, the new folder.

## How it works

```mermaid
flowchart LR
  A["settings.json"] --> C["Preview"]
  B["Daily history archive"] --> C
  C --> D["Check source unchanged"]
  D --> E["Write to temporary folder"]
  E --> F["Move to new profile"]
  F --> G["Open it"]
```

1. `Wizard` in `wizard.rs` draws the form and reads files off the window thread.
2. `Preview::read` opens `settings.json` and the calendar archive, or the older archive.
3. `Preview::import` reads them again and compares their hashes.
4. `publish` in `files.rs` stages the files and renames the folder without replacing anything.
5. `imported.rs` maps the Token Monitor settings to the app's own files.

### Code preview

From [`src/desktop_import.rs`](../../src/desktop_import.rs):

```rust
fn import(&self, destination: &Path) -> io::Result<PathBuf> {
    let verified = Self::read(self.sources.clone(), Local::now().date_naive())?;
    if (self.settings_hash, self.history_hash)
        != (verified.settings_hash, verified.history_hash)
    {
        return Err(io::Error::other(
            "The source changed. Preview the import again.",
        ));
    }
    files::publish(
        destination,
        [&self.sources.settings, &self.sources.archive],
        |profile| {
            let root = profile.join("usage");
            std::fs::create_dir_all(&root)?;
            self.settings.write(&root)?;
            if let Some(history) = &self.history {
                profile_json::write(&root.join(PROFILE_HISTORY), history)?;
            }
            Ok(())
        },
    )
}
```

The import stops if the source is not the one that was previewed.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/desktop_import.rs`](../../src/desktop_import.rs) | Reads the source and writes the profile | `Preview` |
| [`src/desktop_import/wizard.rs`](../../src/desktop_import/wizard.rs) | The Settings form | `Wizard` |
| [`src/desktop_import/files.rs`](../../src/desktop_import/files.rs) | Safe reading and publishing | `publish` |
| [`src/windows/imported.rs`](../../src/windows/imported.rs) | Maps page, home and currency settings | `Settings` |

## Limits

- Only the daily archive in version 1 format is accepted.
- Days later than today are ignored.
- It does not merge into an existing profile.
- The imported daily usage is separate from live and Hub totals.

## More

- [First setup](first-setup.md)
- [History](history.md)
- [Desktop guide](../DESKTOP_GUIDE.md)
- [Feature comparison](../DESKTOP_PARITY.md)
