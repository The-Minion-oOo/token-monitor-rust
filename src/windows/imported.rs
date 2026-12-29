//! Settings of Token Monitor's Electron app that this window keeps in files of its own.
//!
//! Values it doesn't know are left out, and so are accounts and anything else that connects.

use super::subscriptions::Document;
use super::{Page, home};
use crate::profile_json;
use serde_json::{Map, Value, json};
use std::io;
use std::path::Path;

#[derive(Default)]
pub(crate) struct Settings {
    home: Option<Value>,
    pub(crate) home_sections: usize,
    views: Option<Value>,
    pub(crate) shown_views: usize,
    subscriptions: Option<Document>,
    pub(crate) currency: Option<&'static str>,
    pub(crate) theme: Option<&'static str>,
}

/// The names in one of the lists, which are saved as text with commas.
fn names<'a>(source: &'a Map<String, Value>, key: &str) -> Option<Vec<&'a str>> {
    let list = source.get(key)?.as_str()?.split(',').map(str::trim);
    Some(list.filter(|name| !name.is_empty()).collect())
}

fn page(name: &str) -> Option<Page> {
    Some(match name {
        "home" => Page::Usage,
        "limits" => Page::Limits,
        "tool" => Page::Tools,
        "model" => Page::Models,
        "project" => Page::Projects,
        "session" => Page::Sessions,
        "device" => Page::Devices,
        "trends" => Page::Trends,
        "subscriptions" => Page::Subscriptions,
        "status" => Page::ProviderStatus,
        _ => return None,
    })
}

impl Settings {
    pub(crate) fn read(source: &Map<String, Value>) -> Self {
        let mut settings = Self::default();
        if let Some((layout, shown)) = home::imported(
            names(source, "homeModuleOrder"),
            names(source, "hiddenHomeModules"),
            source,
        ) {
            settings.home = Some(layout);
            settings.home_sections = shown;
        }
        let order = names(source, "viewDisplayOrder");
        let hidden = names(source, "hiddenViews");
        if order.is_some() || hidden.is_some() {
            let pages = |names: Option<Vec<&str>>| -> Vec<Page> {
                names.into_iter().flatten().filter_map(page).collect()
            };
            let (order, hidden) = (pages(order), pages(hidden));
            let (views, shown) = super::workspace_views::imported(order, hidden);
            settings.views = Some(views);
            settings.shown_views = shown;
        }
        let records = source.get("subscriptions").and_then(Value::as_array);
        settings.subscriptions =
            records
                .filter(|records| !records.is_empty())
                .and_then(|records| {
                    Document::parse(json!({ "version": 1, "subscriptions": records })).ok()
                });
        settings.currency = source
            .get("currency")
            .and_then(Value::as_str)
            .and_then(|code| super::currency::codes().find(|known| *known == code));
        let follows = source.get("macGlassFollowSystem").and_then(Value::as_bool);
        if follows == Some(false) {
            settings.theme = match source.get("themeBase").and_then(Value::as_str) {
                Some("light") => Some("light"),
                Some("dark") => Some("dark"),
                _ => None,
            };
        }
        settings
    }

    pub(crate) fn subscriptions(&self) -> usize {
        let records = self.subscriptions.as_ref();
        records.map_or(0, |document| document.subscriptions.len())
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.home.is_none()
            && self.views.is_none()
            && self.subscriptions.is_none()
            && self.currency.is_none()
            && self.theme.is_none()
    }

    /// Writes everything but the theme, which shares a file with the other display settings.
    pub(crate) fn write(&self, root: &Path) -> io::Result<()> {
        if let Some(home) = &self.home {
            profile_json::write(&root.join("home-layout.json"), home)?;
        }
        if let Some(views) = &self.views {
            profile_json::write(&root.join("workspace-views.json"), views)?;
        }
        if let Some(document) = &self.subscriptions {
            profile_json::write(&root.join("billing.json"), document)?;
        }
        if let Some(currency) = self.currency {
            let file = root.join("display-currency.json");
            profile_json::write(&file, &json!({ "currency": currency }))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::workspace_views;
    use super::*;

    fn read(source: Value) -> Settings {
        Settings::read(source.as_object().unwrap())
    }

    #[test]
    fn the_pages_of_token_monitor_come_over_and_accounts_stay() {
        let root = tempfile::tempdir().unwrap();
        let record = json!({
            "id": "sub_1", "kind": "subscription", "provider": "codex",
            "periods": [{
                "id": "per_1", "planName": "Plus", "amountMinor": 2000, "currency": "USD",
                "interval": "month", "intervalCount": 1, "startDate": "2026-05-04",
                "autoRenew": true
            }]
        });
        let settings = read(json!({
            "homeModuleOrder": "limits,tool,device,model,trends,session,subscriptions",
            "hiddenHomeModules": "device",
            "homeModuleCounts": { "tool": 6, "model": 5, "session": 99, "device": "x" },
            "homeSessionDisplayMode": "detailed",
            "periodMonthMode": "yesterday",
            "viewDisplayOrder": "home,session,plugin:one,limits",
            "hiddenViews": "status,device",
            "subscriptions": [record],
            "currency": "EUR",
            "macGlassFollowSystem": false,
            "themeBase": "dark",
            "limitProviders": "claude",
            "hubUrl": "http://canary.test",
            "secret": "canary"
        }));
        assert_eq!((settings.home_sections, settings.subscriptions()), (7, 1));
        assert_eq!(
            (settings.currency, settings.theme),
            (Some("EUR"), Some("dark"))
        );
        settings.write(root.path()).unwrap();

        let home = home::Settings::open(root.path());
        let shown = [
            "summary",
            "tools",
            "models",
            "activity",
            "trends",
            "sessions",
            "subscriptions",
        ];
        assert_eq!(json!(home.sections().collect::<Vec<_>>()), json!(shown));
        let layout: Value = profile_json::read(&root.path().join("home-layout.json")).unwrap();
        assert_eq!(layout["toolRows"], 6);
        assert_eq!(layout["deviceRows"], 4);
        assert_eq!(layout["middleRange"], "yesterday");
        assert_eq!(layout["detailedSessions"], true);

        let views = workspace_views::Settings::open(root.path(), true);
        let views: Vec<_> = views.offered().collect();
        assert_eq!(views[..3], [Page::Usage, Page::Sessions, Page::Limits]);
        assert!(!views.contains(&Page::ProviderStatus) && !views.contains(&Page::Devices));
        assert_eq!(views.len(), settings.shown_views);
        let saved = profile_json::read(&root.path().join("billing.json")).unwrap();
        assert_eq!(Document::parse(saved).unwrap().subscriptions.len(), 1);
        for file in std::fs::read_dir(root.path()).unwrap() {
            let text = std::fs::read_to_string(file.unwrap().path()).unwrap();
            assert!(!text.contains("canary") && !text.contains("claude"));
        }
    }

    #[test]
    fn values_that_make_no_sense_are_left_out() {
        for source in [
            json!({}),
            json!({ "homeModuleOrder": 4, "hiddenViews": [], "subscriptions": {}, "currency": 1 }),
            json!({ "subscriptions": [{ "id": "one" }], "currency": "XYZ" }),
            json!({ "macGlassFollowSystem": true, "themeBase": "dark" }),
        ] {
            assert!(read(source.clone()).is_empty(), "{source}");
        }
        // Everything hidden would leave Home empty.
        let all = "limits,tool,model,session,device,trends,subscriptions";
        assert!(read(json!({ "hiddenHomeModules": all })).is_empty());
    }
}
