use super::{
    section_open, tool_mark,
    usage_lines::{Line, empty, heading, percent},
};
use crate::desktop_locale::{Text, phrase, text};
use crate::desktop_look::icons;
use crate::scanner_report::ByTool;
use crate::usage::Tool;
use eframe::egui::Ui;
use std::cmp::Reverse;

/// The tools with the most tokens, whatever the Tools view hides or puts first, as in Javis.
/// `None` has what the total counts beyond the tools.
fn ranked(totals: ByTool<u128>, total: u128, limit: usize) -> Vec<(Option<Tool>, u128)> {
    let rest = total.saturating_sub(totals.iter().sum());
    let tools = Tool::ALL.into_iter().map(Some).zip(totals);
    let mut rows: Vec<_> = tools.chain([(None, rest)]).collect();
    rows.retain(|(_, tokens)| *tokens > 0);
    rows.sort_by_key(|(tool, tokens)| (Reverse(*tokens), tool.map(Tool::name)));
    rows.truncate(limit);
    rows
}

/// Returns true to open the Tools view.
pub(in crate::windows) fn show(
    ui: &mut Ui,
    totals: Option<ByTool<u128>>,
    total: Option<u128>,
    unavailable: &str,
    limit: usize,
) -> bool {
    let panel = ui.vertical(|ui| {
        let known = totals.zip(total);
        let rows = known.map(|(totals, total)| (ranked(totals, total, limit), total));
        let none = rows.as_ref().is_some_and(|(rows, _)| rows.is_empty());
        let none = none.then(|| phrase(ui, "No tool usage in this period"));
        heading(ui, text(ui, Text::Tools), none, icons::TOOLS);
        let Some((rows, total)) = rows else {
            return empty(ui, unavailable);
        };
        if none.is_some() {
            crate::windows::ghosts::home_usage(ui);
        }
        for (tool, tokens) in rows {
            let line = Line {
                name: tool.map_or_else(|| text(ui, Text::RibbonUnclassified), Tool::name),
                badge: None,
                tokens: Some(tokens),
                share: Some(Some(percent(tokens, total))),
                quiet: false,
            };
            line.show(ui, |ui, center, color| {
                if let Some(tool) = tool {
                    tool_mark(ui, center, tool, color);
                }
            });
        }
    });
    let label = phrase(ui, "Open tool usage");
    section_open(ui, panel.response.rect, "home-tool-rows", label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_rank_by_tokens_and_share_the_whole_total() {
        let mut totals = [0; Tool::ALL.len()];
        for (tool, tokens) in [
            (Tool::Codex, 600),
            (Tool::Claude, 250),
            (Tool::Gemini, 100),
            (Tool::Cursor, 50),
        ] {
            totals[tool.index()] = tokens;
        }
        let rows = ranked(totals, 1000, 2);
        let first = [(Some(Tool::Codex), 600), (Some(Tool::Claude), 250)];
        assert_eq!(rows, first);
        // The rows that are left out still count in the shares.
        assert_eq!(percent(rows[0].1, 1000), 60);
        // What no tool has gets its own row.
        assert_eq!(ranked(totals, 1300, 2), [first[0], (None, 300)]);
        // Equal tools follow their names.
        totals[Tool::Cursor.index()] = 100;
        let names: Vec<_> = ranked(totals, 0, 50)
            .iter()
            .filter_map(|row| Some(row.0?.name()))
            .collect();
        assert_eq!(names[2..], [Tool::Cursor.name(), Tool::Gemini.name()]);
        assert!(ranked([0; Tool::ALL.len()], 0, 5).is_empty());
    }
}
