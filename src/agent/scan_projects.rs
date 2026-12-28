use crate::hub::projects::{Project, ProjectReport};
use crate::hub::shared_settings::has_address;
use crate::scanner_report::{ModelReport, Rows, ScannerClient, ScannerRow, empty_tool_counts};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Workspace {
    workspace_key: String,
    path: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Report {
    group_by: String,
    entries: Rows<ScannerRow>,
    #[serde(default)]
    workspaces: Vec<Workspace>,
}

fn label(path: &str) -> Option<&str> {
    let name = path
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()?;
    (!name.starts_with('.') && !name.contains([':', '@']) && !has_address(name)).then_some(name)
}

impl Report {
    pub(super) fn projects(
        self,
        allows: impl Fn(ScannerClient) -> bool,
        total: &ModelReport,
    ) -> Option<ProjectReport> {
        if self.group_by != "client,workspace,session,model" || !self.entries.left_out().is_empty()
        {
            return None;
        }
        let labels: BTreeMap<_, _> = self
            .workspaces
            .iter()
            .filter_map(|workspace| {
                Some((
                    workspace.workspace_key.as_str(),
                    label(workspace.path.as_deref()?)?,
                ))
            })
            .collect();
        let mut amounts = empty_tool_counts::<u128>();
        let mut projects = ProjectReport::default();
        for entry in self.entries {
            if !allows(entry.client) {
                return None;
            }
            let tokens = entry.tokens().ok()?.total();
            let tool = entry.client.tool;
            amounts[tool.index()] += u128::from(tokens);
            let name = entry
                .workspace_key
                .as_deref()
                .and_then(|key| labels.get(key));
            let Some(mut project) = name.and_then(|name| Project::of(name)) else {
                continue;
            };
            project.tokens = tokens;
            project.unpriced_tokens = tokens;
            project.clients.insert(tool.id().into(), tokens);
            projects.add(project);
        }
        (amounts == total.tool_totals()).then_some(projects)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_labels_are_folder_names_without_mail_addresses_or_path_prefixes() {
        assert_eq!(
            label(r"C:\Users\Private Folder\Fixture App"),
            Some("Fixture App")
        );
        assert_eq!(label("/home/fixture/Work/Example/"), Some("Example"));
        assert_eq!(label(r"C:\"), None);
        assert_eq!(label("/home/fixture/private@example.test"), None);
        assert_eq!(label("/home/fixture/.ssh"), None);
    }
}
