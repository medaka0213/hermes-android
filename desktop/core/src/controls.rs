//! The model, the reasoning effort and the working directory of a conversation, as
//! `model.options`, `config.set`, `projects.list` and `session.cwd.set` speak of them.

use serde_json::Value;

/// One model the Gateway offers for this conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub value: String,
    /// What the list shows, with a mark when it is the one in use.
    pub label: String,
}

/// A directory a project offers as the working directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub path: String,
    pub name: String,
}

/// What `config.set` answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub confirm_required: bool,
    pub confirm_message: String,
    pub value: String,
}

/// The efforts the Java client offers, in its order.
pub const EFFORTS: [&str; 6] = ["default", "off", "low", "medium", "high", "xhigh"];

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// The name on the model chip: the part after the last `/`, cut at 24 characters.
pub fn short_model(model: &str) -> String {
    let name = model.rsplit('/').next().unwrap_or(model);
    let count = name.chars().count();
    if count <= 24 {
        return name.to_string();
    }
    let cut: String = name.chars().take(23).collect();
    format!("{cut}…")
}

pub fn model_label(model: &str) -> String {
    if model.is_empty() {
        "モデル".into()
    } else {
        short_model(model)
    }
}

/// `標準` for the unset effort, otherwise the level as the Gateway names it.
pub fn effort_name(level: &str) -> &str {
    if level.is_empty() || level == "default" {
        "標準"
    } else {
        level
    }
}

pub fn effort_label(level: &str) -> String {
    format!("労力:{}", effort_name(level))
}

/// The last segment of a path, with either separator.
pub fn short_path(path: &str) -> String {
    let mut clean = path.trim();
    if clean.len() > 1 && (clean.ends_with('/') || clean.ends_with('\\')) {
        clean = &clean[..clean.len() - 1];
    }
    clean
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(clean)
        .to_string()
}

/// The working-directory chip: the project name, else the folder, with the branch.
pub fn cwd_label(project: &str, cwd: &str, branch: &str) -> String {
    let dir = if !project.is_empty() {
        project.to_string()
    } else {
        short_path(cwd)
    };
    if dir.is_empty() {
        return "作業フォルダー".into();
    }
    if branch.is_empty() {
        dir
    } else {
        format!("{dir}@{branch}")
    }
}

/// Models from a `model.options` result, and the model it says is in use.
/// `None` when the result is not one.
pub fn model_choices(result: &Value) -> Option<(String, Vec<Choice>)> {
    if !result.is_object() {
        return None;
    }
    let active = text(result, "model").to_string();
    let mut choices = Vec::new();
    let mut seen = Vec::new();
    for provider in result
        .get("providers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let listed = provider.get("authenticated");
        let authed = listed.and_then(Value::as_bool).unwrap_or(true);
        let current = provider
            .get("is_current")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if listed.is_some() && !authed && !current {
            continue;
        }
        let mut provider_name = text(provider, "name").to_string();
        if provider_name.is_empty() {
            provider_name = text(provider, "slug").to_string();
        }
        let Some(models) = provider.get("models").and_then(Value::as_array) else {
            continue;
        };
        for model in models {
            let Some(model) = model.as_str().filter(|m| !m.is_empty()) else {
                continue;
            };
            if seen.iter().any(|kept: &String| kept == model) {
                continue;
            }
            seen.push(model.to_string());
            let mark = if model == active { "● " } else { "   " };
            let suffix = if provider_name.is_empty() {
                String::new()
            } else {
                format!(" [{provider_name}]")
            };
            choices.push(Choice {
                value: model.to_string(),
                label: format!("{mark}{model}{suffix}"),
            });
        }
    }
    Some((active, choices))
}

/// A `config.set` result. `None` when it is not an object.
pub fn config_applied(result: &Value) -> Option<Applied> {
    if !result.is_object() {
        return None;
    }
    Some(Applied {
        confirm_required: result
            .get("confirm_required")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        confirm_message: text(result, "confirm_message").to_string(),
        value: text(result, "value").to_string(),
    })
}

/// Directories from a `projects.list` result, archived projects left out.
/// `None` when it is not a list.
pub fn project_folders(result: &Value) -> Option<Vec<Folder>> {
    let projects = result.get("projects")?.as_array()?;
    let mut out = Vec::new();
    let mut seen = Vec::new();
    for project in projects {
        if project.get("archived").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let name = text(project, "name").to_string();
        for path in folders_of(project) {
            if seen.iter().any(|kept: &String| kept == &path) {
                continue;
            }
            seen.push(path.clone());
            out.push(Folder {
                path,
                name: name.clone(),
            });
        }
    }
    Some(out)
}

fn folders_of(project: &Value) -> Vec<String> {
    let mut dirs = Vec::new();
    let primary = text(project, "primary_path");
    if !primary.is_empty() {
        dirs.push(primary.to_string());
    }
    for folder in project
        .get("folders")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let path = text(folder, "path");
        if !path.is_empty() && !dirs.iter().any(|kept| kept == path) {
            dirs.push(path.to_string());
        }
    }
    dirs
}

/// The label of a folder in the list, marked when it is the directory in use.
pub fn folder_label(folder: &Folder, current: &str) -> String {
    let mark = if folder.path == current {
        "● "
    } else {
        "   "
    };
    format!("{mark}{} ({})", folder.name, folder.path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn model_options_skip_a_signed_out_provider_and_mark_the_current_one() {
        let result = json!({
            "model": "anthropic/claude-sonnet-4-6",
            "providers": [
                {"slug": "anthropic", "name": "Anthropic", "authenticated": true,
                 "models": ["claude-opus-4-6", "anthropic/claude-sonnet-4-6", "claude-opus-4-6"]},
                {"slug": "off", "name": "Off", "authenticated": false, "models": ["hidden"]},
                {"slug": "keep", "name": "Keep", "authenticated": false, "is_current": true, "models": ["still"]}
            ]
        });
        let (active, choices) = model_choices(&result).unwrap();
        assert_eq!(active, "anthropic/claude-sonnet-4-6");
        let values: Vec<_> = choices.iter().map(|c| c.value.as_str()).collect();
        assert_eq!(
            values,
            vec!["claude-opus-4-6", "anthropic/claude-sonnet-4-6", "still"]
        );
        assert!(choices[1].label.starts_with("● "));
        assert!(choices[0].label.contains("[Anthropic]"));
        assert!(choices[0].label.starts_with("   "));
        assert!(model_choices(&json!({"ok": false})).unwrap().1.is_empty());
        assert!(model_choices(&Value::Null).is_none());
    }

    #[test]
    fn config_set_reports_a_confirmation_and_the_value_applied() {
        let ask =
            config_applied(&json!({"confirm_required": true, "confirm_message": "高いモデルです"}))
                .unwrap();
        assert!(ask.confirm_required);
        assert_eq!(ask.confirm_message, "高いモデルです");
        let done = config_applied(&json!({"key": "model", "value": "claude-opus-4-6"})).unwrap();
        assert!(!done.confirm_required);
        assert_eq!(done.value, "claude-opus-4-6");
        assert!(config_applied(&Value::Null).is_none());
    }

    #[test]
    fn folders_come_from_the_project_and_skip_archived_ones() {
        let result = json!({"projects": [
            {"name": "alpha", "archived": true, "primary_path": "/old"},
            {"name": "beta", "primary_path": "/work/beta", "folders": [{"path": "/work/beta"}, {"path": "/work/other"}]},
            {"name": "gamma", "primary_path": "/work/other"}
        ]});
        let folders = project_folders(&result).unwrap();
        assert_eq!(folders.len(), 2);
        assert_eq!(
            folders[0],
            Folder {
                path: "/work/beta".into(),
                name: "beta".into()
            }
        );
        assert_eq!(folders[1].path, "/work/other");
        assert_eq!(folders[1].name, "beta");
        assert!(folder_label(&folders[0], "/work/beta").starts_with("● "));
        assert!(project_folders(&json!({})).is_none());
    }

    #[test]
    fn chips_shorten_the_model_and_the_directory() {
        assert_eq!(
            model_label("anthropic/claude-sonnet-4-6"),
            "claude-sonnet-4-6"
        );
        assert_eq!(
            short_model(&format!("org/{}", "m".repeat(30))),
            format!("{}…", "m".repeat(23))
        );
        assert_eq!(model_label(""), "モデル");
        assert_eq!(effort_label(""), "労力:標準");
        assert_eq!(effort_label("high"), "労力:high");
        assert_eq!(cwd_label("", "/work/alpha", "main"), "alpha@main");
        assert_eq!(cwd_label("Beta", "/work/alpha", "main"), "Beta@main");
        assert_eq!(cwd_label("", "", ""), "作業フォルダー");
        assert_eq!(short_path("C:\\work\\alpha\\"), "alpha");
        assert_eq!(EFFORTS[4], "high");
    }
}
