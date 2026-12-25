use crate::desktop_locale::Language;

const GROUPS: usize = 4;
const ITEMS: usize = 40;
const TITLE_CHARS: usize = 80;
const ITEM_CHARS: usize = 600;

#[derive(Debug, Eq, PartialEq)]
pub(super) struct Group {
    pub title: String,
    pub items: Vec<String>,
}

/// The notes that a release has in the language of the app, or in English. A release can hold
/// them between `<!-- app-update-notes:en:start -->` and `<!-- app-update-notes:en:end -->`.
pub(super) fn read(body: &str, language: Language) -> Vec<Group> {
    let locales: &[&str] = match language {
        Language::TraditionalChinese => &["zh-TW", "zh", "en"],
        Language::SimplifiedChinese => &["zh", "en"],
        Language::Korean => &["ko", "en", "zh"],
        Language::Japanese => &["ja", "en", "zh"],
        Language::Portuguese => &["pt-BR", "en", "zh"],
        Language::Spanish => &["es", "en", "zh"],
        _ => &["en", "zh"],
    };
    let mut found = locales.iter().map(|locale| groups(section(body, locale)));
    found.find(|groups| !groups.is_empty()).unwrap_or_default()
}

fn section<'a>(body: &'a str, locale: &str) -> &'a str {
    let mark = |end| format!("<!-- app-update-notes:{locale}:{end} -->");
    let rest = body.split_once(&mark("start")).map(|(_, rest)| rest);
    rest.and_then(|rest| rest.split_once(&mark("end")))
        .map_or("", |(section, _)| section)
}

fn groups(section: &str) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    let mut count = 0;
    for line in section.lines().map(str::trim) {
        if let Some(title) = line.strip_prefix("### ") {
            if groups.last().is_some_and(|group| group.items.is_empty()) {
                groups.pop();
            }
            if groups.len() == GROUPS {
                break;
            }
            groups.push(Group {
                title: plain(title.trim_end_matches('#'), TITLE_CHARS),
                items: Vec::new(),
            });
        } else if let Some(text) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* "))
            && let Some(group) = groups.last_mut()
            && count < ITEMS
        {
            let text = plain(text, ITEM_CHARS);
            if !text.is_empty() {
                group.items.push(text);
                count += 1;
            }
        }
    }
    groups.retain(|group| !group.title.is_empty() && !group.items.is_empty());
    groups
}

/// The text without its Markdown, and without the pull requests named at its end.
fn plain(text: &str, limit: usize) -> String {
    let mut shown = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('[') {
        let (before, link) = rest.split_at(at);
        let target = link.split_once("](").and_then(|(label, target)| {
            let (_, after) = target.split_once(')')?;
            (!label[1..].contains('[')).then_some((&label[1..], after))
        });
        if let Some((label, after)) = target {
            shown.push_str(before.strip_suffix('!').unwrap_or(before));
            shown.push_str(label);
            rest = after;
        } else {
            shown.push_str(before);
            shown.push('[');
            rest = &link[1..];
        }
    }
    shown.push_str(rest);
    let shown = shown.replace("**", "").replace("__", "").replace('`', "");
    let mut words = shown.split_whitespace().collect::<Vec<_>>().join(" ");
    let named = words
        .rfind(['(', '（'])
        .filter(|&at| is_pull_requests(&words[at..]));
    if let Some(at) = named {
        words.truncate(at);
    }
    let words = words.trim_end();
    if words.chars().count() <= limit {
        return words.to_owned();
    }
    let short: String = words.chars().take(limit - 1).collect();
    format!("{}…", short.trim_end())
}

/// Whether this is only a list such as "(#12, #14)".
fn is_pull_requests(text: &str) -> bool {
    let inner = text.trim_start_matches(['(', '（']);
    let Some(inner) = inner.strip_suffix([')', '）']) else {
        return false;
    };
    inner.split([',', '，', '、']).all(|part| {
        let number = part.trim().strip_prefix('#');
        number.is_some_and(|number| {
            !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marked(locale: &str, text: &str) -> String {
        format!(
            "<!-- app-update-notes:{locale}:start -->\r\n{text}\r\n<!-- app-update-notes:{locale}:end -->\r\n"
        )
    }

    #[test]
    fn a_release_shows_its_notes_in_the_language_of_the_app() {
        let english = "### New\n- **Goose usage:** Supports [Goose](https://example.com) (#12, #14)\n* Reads `goose.db`\n### Empty\n### Fixed\n- One [note] (soon)";
        let body = [
            "# Downloads\n".to_owned(),
            marked("en", english),
            marked("ja", "### 新機能\n- 日本語の説明（#12、#14）"),
            marked("zh-TW", "No heading\n- Nothing"),
            marked("zh", "### 新增\n- 说明"),
            "### Other\n- Not part of the notes".into(),
        ]
        .concat();
        let shown = |language| {
            let groups = read(&body, language);
            let titles: Vec<_> = groups.iter().map(|group| group.title.clone()).collect();
            (titles.join(" "), groups[0].items.clone())
        };
        let (titles, items) = shown(Language::English);
        assert_eq!(titles, "New Fixed");
        assert_eq!(items, ["Goose usage: Supports Goose", "Reads goose.db"]);
        assert_eq!(
            read(&body, Language::English)[1].items,
            ["One [note] (soon)"]
        );
        assert_eq!(shown(Language::Japanese).1, ["日本語の説明"]);
        // A section without groups counts as missing.
        assert_eq!(shown(Language::TraditionalChinese).1, ["说明"]);
        for language in [Language::Korean, Language::Spanish, Language::Portuguese] {
            assert_eq!(shown(language).0, "New Fixed");
        }
        assert!(read("### New\n- Without marks", Language::English).is_empty());
    }

    #[test]
    fn notes_stay_within_their_limits() {
        let item = format!("- {}\n", "é".repeat(700));
        let group = format!("### Title\n{}", item.repeat(15));
        let groups = read(&marked("en", &group.repeat(6)), Language::English);
        let counts: Vec<_> = groups.iter().map(|group| group.items.len()).collect();
        assert_eq!(counts, [15, 15, 10]);
        assert_eq!(groups[0].items[0].chars().count(), ITEM_CHARS);
    }
}
