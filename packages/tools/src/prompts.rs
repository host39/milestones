use serde_json::{Value, json};

const MAX_ARGUMENT: usize = 200;

/// The entries that MCP clients receive from `prompts/list`.
pub fn prompts() -> Value {
    json!([
        {
            "name": "weekly_status_report",
            "title": "Weekly status report",
            "description": "Summarize what finished, what is late and what comes next.",
            "arguments": [{"name": "project", "description": "Limit the report to this project.", "required": false}],
        },
        {
            "name": "plan_goal",
            "title": "Plan a goal",
            "description": "Break a goal into projects and tasks, then create them after you agree.",
            "arguments": [{"name": "goal", "description": "What you want to reach.", "required": true}],
        },
    ])
}

/// The result of `prompts/get`, or None for an unknown prompt or unusable arguments.
pub fn prompt(name: &str, arguments: &Value) -> Option<Value> {
    let argument = |key: &str| match &arguments[key] {
        Value::Null => Some(None),
        Value::String(text) if text.chars().count() <= MAX_ARGUMENT => Some(Some(text.trim())),
        _ => None,
    };
    let text = match name {
        "weekly_status_report" => {
            let scope = match argument("project")? {
                Some(project) if !project.is_empty() => format!("the project \"{project}\""),
                _ => "every project you can read".to_owned(),
            };
            format!(
                "Write a short weekly status report for {scope} in Milestones. Start with \
                 milestones://this-week, milestones://overdue and milestones://blocked when \
                 available, and use only records in the requested scope. Use the tools to read projects, \
                 tasks and schedule warnings. Report \
                 what is done, what is in progress, what is overdue or blocked, and what is due \
                 in the next seven days. Do not change anything."
            )
        }
        "plan_goal" => {
            let goal = argument("goal")?.filter(|goal| !goal.is_empty())?;
            format!(
                "Help me plan this goal in Milestones: \"{goal}\". First check for existing goals and \
                 projects that already cover it. Then propose projects and tasks with dates, \
                 priorities and dependencies. Wait for my approval before you create anything."
            )
        }
        _ => return None,
    };
    Some(json!({"messages": [{"role": "user", "content": {"type": "text", "text": text}}]}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts_need_known_names_and_usable_arguments() {
        for (name, arguments) in [
            ("weekly_status_report", json!({})),
            ("weekly_status_report", json!({"project": "Launch"})),
            ("plan_goal", json!({"goal": "Ship"})),
        ] {
            assert!(prompt(name, &arguments).is_some());
        }
        for (name, arguments) in [
            ("unknown", json!({})),
            ("plan_goal", json!({})),
            ("plan_goal", json!({"goal": " "})),
            ("plan_goal", json!({"goal": "x".repeat(201)})),
            ("weekly_status_report", json!({"project": 1})),
        ] {
            assert!(prompt(name, &arguments).is_none());
        }
    }
}
