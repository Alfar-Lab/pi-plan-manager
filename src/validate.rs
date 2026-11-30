use crate::graph::Schedule;
use crate::phase::{self, Phase, Task};
use regex::Regex;
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::Path;

const PLAN_DOCS: [&str; 4] = [
    "plan.objective.md",
    "plan.constraint_invariant.md",
    "plan.approach.md",
    "plan.risk.md",
];

pub(crate) fn run(root: &Path, names: &[String], plan: &str, strict: bool) -> (String, u8) {
    let plan_root = root;
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let read_doc = |file: &str| fs::read_to_string(plan_root.join(file)).ok();
    let approach = read_doc("plan.approach.md");
    let metadata_path = plan_root.join("metadata.json");
    let metadata = match fs::read_to_string(&metadata_path) {
        Ok(raw) => match serde_json::from_str::<Value>(&raw) {
            Ok(value) => match validate_metadata(&value) {
                Ok(()) => Some(value),
                Err(message) => {
                    errors.push(format!("{} [{}]", message, metadata_path.display()));
                    Some(value)
                }
            },
            Err(error) => {
                errors.push(format!(
                    "metadata.json: invalid JSON [{}]: {}",
                    metadata_path.display(),
                    error
                ));
                Some(Value::Null)
            }
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            errors.push(format!("metadata.json: {}", error));
            Some(Value::Null)
        }
    };
    let legacy = metadata.is_none();
    let missing_docs: Vec<&str> = PLAN_DOCS
        .iter()
        .copied()
        .filter(|file| read_doc(file).is_none())
        .collect();
    let plan_md = if legacy || !missing_docs.is_empty() {
        read_doc("plan.md")
    } else {
        None
    };
    if legacy && plan_md.is_none() {
        errors.push("metadata.json: missing (no legacy plan.md either)".to_string());
    }
    let monolith = !missing_docs.is_empty()
        && plan_md.as_deref().is_some_and(|text| {
            Regex::new(r"(?m)^##\s*1\.\s*Objective")
                .unwrap()
                .is_match(text)
        });
    if monolith {
        warnings.push(
            "plan.md: legacy single-file format; split it into plan.*.md via the adjustment flow"
                .to_string(),
        );
    }
    if !legacy || !monolith {
        errors.extend(missing_docs.iter().map(|file| format!("{}: missing", file)));
    }
    if names.is_empty() {
        errors.push("tasks/: no phase_*.json files".to_string());
    }
    if let Some(approach) = approach {
        for name in names {
            if !approach.contains(name) {
                warnings.push(format!("{}: not described in plan.approach.md", name));
            }
        }
    }

    let mut task_count = 0;
    for name in names {
        let phase = match phase::read(root, name) {
            Ok(phase) => phase,
            Err(error) => {
                errors.push(format!("{}: {}", name, error));
                continue;
            }
        };
        task_count += phase.tasks.len();
        if phase.legacy_tasks > 0 {
            warnings.push(format!(
                "{}: {} task(s) not in current details format (e.g. a \"Files:\" section in goal or several actions in one step); run ppm migrate_format --plan {}",
                name, phase.legacy_tasks, plan
            ));
        }
        let (phase_errors, phase_warnings) = lint_phase(&phase);
        errors.extend(
            phase_errors
                .into_iter()
                .map(|message| format!("{}: {}", name, message)),
        );
        warnings.extend(
            phase_warnings
                .into_iter()
                .map(|message| format!("{}: {}", name, message)),
        );
    }

    let mut output = String::new();
    let warning_block = if warnings.is_empty() {
        String::new()
    } else {
        format!(
            "Warnings ({}):\n{}\n",
            warnings.len(),
            bullet_list(&warnings)
        )
    };
    let failed = !errors.is_empty() || (strict && !warnings.is_empty());
    if failed {
        output.push_str(&format!("Plan invalid: {}\n", plan));
        if !errors.is_empty() {
            output.push_str(&format!(
                "Errors ({}):\n{}\n",
                errors.len(),
                bullet_list(&errors)
            ));
        }
        output.push_str(&warning_block);
        (output, 1)
    } else {
        output.push_str(&format!(
            "Plan valid: {}; phases: {}; tasks: {}; warnings: {}\n{}",
            plan,
            names.len(),
            task_count,
            warnings.len(),
            warning_block
        ));
        (output, 0)
    }
}

fn bullet_list(items: &[String]) -> String {
    items
        .iter()
        .map(|item| format!("- {}", item))
        .collect::<Vec<_>>()
        .join("\n")
}

fn filled(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|text| !crate::js_trim(text).is_empty())
}

pub(crate) fn validate_metadata(value: &Value) -> Result<(), String> {
    let Some(metadata) = value.as_object() else {
        return Err("metadata.json: root must be a JSON object".to_string());
    };
    let mut problems = Vec::new();
    if !filled(metadata.get("title")) {
        problems.push("title must be a non-empty string".to_string());
    }
    for key in ["created-at", "updated-at"] {
        if !metadata
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(is_canonical_timestamp)
        {
            problems.push(format!("{} must be a DD-MM-YYYY HH:MM timestamp", key));
        }
    }
    if metadata.contains_key("base-commit") && !filled(metadata.get("base-commit")) {
        problems.push("base-commit must be a non-empty string when present".to_string());
    }
    match metadata.get("files").and_then(Value::as_object) {
        Some(files) => {
            for (key, path) in files {
                if crate::js_trim(key).is_empty() || !filled(Some(path)) {
                    problems.push(format!(
                        "files.{} must map a non-empty key to a non-empty string path",
                        key
                    ));
                }
            }
        }
        None => problems.push("files must be an object".to_string()),
    }
    match metadata.get("change-log").and_then(Value::as_object) {
        Some(changes) => {
            for (key, message) in changes {
                if !is_canonical_timestamp(key) {
                    problems.push(format!("change-log key must be DD-MM-YYYY HH:MM: {}", key));
                }
                if !filled(Some(message)) {
                    problems.push(format!("change-log.{} must be a non-empty string", key));
                }
            }
        }
        None => problems.push("change-log must be an object".to_string()),
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(format!("metadata.json: {}", problems.join("; ")))
    }
}

fn is_canonical_timestamp(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 16
        || bytes[2] != b'-'
        || bytes[5] != b'-'
        || bytes[10] != b' '
        || bytes[13] != b':'
    {
        return false;
    }
    let number = |range: std::ops::Range<usize>| -> Option<u32> {
        let part = &bytes[range];
        if part.iter().all(u8::is_ascii_digit) {
            std::str::from_utf8(part).ok()?.parse().ok()
        } else {
            None
        }
    };
    let (Some(day), Some(month), Some(year), Some(hour), Some(minute)) = (
        number(0..2),
        number(3..5),
        number(6..10),
        number(11..13),
        number(14..16),
    ) else {
        return false;
    };
    if year < 1 || !(1..=12).contains(&month) || hour > 23 || minute > 59 || day < 1 {
        return false;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    day <= days
}

pub(crate) fn lint_phase(phase: &Phase) -> (Vec<String>, Vec<String>) {
    let schedule = Schedule::new(&phase.tasks);
    let ancestors = ancestors(&phase.tasks, &schedule.waves);
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let mut racing = vec![false; phase.tasks.len()];
    for (i, a) in phase.tasks.iter().enumerate() {
        for (j, b) in phase.tasks.iter().enumerate().skip(i + 1) {
            if ancestors[i].contains(&j) || ancestors[j].contains(&i) {
                continue;
            }
            racing[i] = true;
            racing[j] = true;
            let shared: Vec<String> = a
                .files
                .iter()
                .flat_map(|fa| {
                    b.files.iter().filter_map(move |fb| {
                        if patterns_overlap(fa, fb) {
                            Some(if fa == fb {
                                fa.clone()
                            } else {
                                format!("{} ~ {}", fa, fb)
                            })
                        } else {
                            None
                        }
                    })
                })
                .collect();
            if !shared.is_empty() {
                errors.push(format!("{} and {} can run concurrently but share files: {} (add pre_request or move shared files to one task)", a.id, b.id, shared.join(", ")));
            }
        }
    }
    if phase.tasks.is_empty() {
        return (
            vec!["phase has no tasks (add tasks or delete the phase file)".to_string()],
            warnings,
        );
    }
    let width = schedule.waves.iter().map(Vec::len).max().unwrap_or(0);
    if phase.tasks.len() >= 2 && width == 1 {
        warnings.push(format!("fully serial ({} tasks, width 1): drop unneeded pre_request, merge tasks, or split independent work", phase.tasks.len()));
    }
    if racing.contains(&true) {
        let unowned: Vec<&str> = phase
            .tasks
            .iter()
            .enumerate()
            .filter(|(i, task)| racing[*i] && task.files.is_empty())
            .map(|(_, task)| task.id.as_str())
            .collect();
        if !unowned.is_empty() {
            warnings.push(format!(
                "parallel tasks without files ownership (conflicts cannot be checked): {}",
                unowned.join(", ")
            ));
        }
        let sink = ancestors
            .iter()
            .any(|set| set.len() == phase.tasks.len() - 1);
        if !sink {
            warnings.push("parallel work has no closing integration/verify task (one task whose pre_request covers all others)".to_string());
        }
    }
    let files_heading = Regex::new(r"(?im)^[ \t]*Files[ \t]*:").unwrap();
    for task in &phase.tasks {
        let mut missing = Vec::new();
        if crate::js_trim(&task.goal).is_empty() {
            missing.push("goal");
        }
        if task.steps.is_empty() {
            missing.push("steps");
        }
        if crate::js_trim(&task.verify).is_empty() {
            missing.push("verify");
        }
        if !missing.is_empty() {
            warnings.push(format!(
                "{}: details missing context-packet fields: {}",
                task.id,
                missing.join(", ")
            ));
        }
        let details = [
            task.goal.as_str(),
            task.contract.as_str(),
            task.verify.as_str(),
        ]
        .into_iter()
        .chain(task.steps.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join("\n");
        if files_heading.is_match(&details) {
            warnings.push(format!("{}: details contains a \"Files:\" section; list owned paths only in the files array", task.id));
        }
        if task.agent.is_none() {
            warnings.push(format!(
                "{}: no agent role hint (explore|implement|review|verify)",
                task.id
            ));
        }
    }
    (errors, warnings)
}

fn ancestors(tasks: &[Task], waves: &[Vec<usize>]) -> Vec<HashSet<usize>> {
    let mut result = vec![HashSet::new(); tasks.len()];
    for &index in waves.iter().flatten() {
        for &dependency in &tasks[index].deps {
            result[index].insert(dependency);
            let inherited: Vec<usize> = result[dependency].iter().copied().collect();
            result[index].extend(inherited);
        }
    }
    result
}

fn normalize(pattern: &str) -> String {
    let clean = crate::js_trim(pattern).replace('\\', "/");
    let clean = clean.strip_prefix("./").unwrap_or(&clean);
    if clean.ends_with('/') {
        format!("{}**", clean)
    } else {
        clean.to_owned()
    }
}

fn within(path: &str, root: &str) -> bool {
    path == root || path.starts_with(&format!("{}/", root.strip_suffix("/**").unwrap_or(root)))
}

fn static_prefix(pattern: &str) -> &str {
    let end = pattern.find(['*', '?']).unwrap_or(pattern.len());
    &pattern[..end]
}

fn glob_regex(pattern: &str) -> Regex {
    let mut source = String::from("^");
    let chars: Vec<char> = pattern.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        match chars[index] {
            '*' if chars.get(index + 1) == Some(&'*') => {
                source.push_str(".*");
                index += 1;
                if chars.get(index + 1) == Some(&'/') {
                    index += 1;
                }
            }
            '*' => source.push_str("[^/]*"),
            '?' => source.push_str("[^/]"),
            ch => source.push_str(&regex::escape(&ch.to_string())),
        }
        index += 1;
    }
    source.push('$');
    Regex::new(&source).unwrap()
}

fn patterns_overlap(a: &str, b: &str) -> bool {
    let x = normalize(a);
    let y = normalize(b);
    if x == y {
        return true;
    }
    let x_glob = x.contains('*') || x.contains('?');
    let y_glob = y.contains('*') || y.contains('?');
    if !x_glob && !y_glob {
        return within(&x, &y) || within(&y, &x);
    }
    if !x_glob {
        return glob_regex(&y).is_match(&x) || static_prefix(&y).starts_with(&format!("{}/", x));
    }
    if !y_glob {
        return glob_regex(&x).is_match(&y) || static_prefix(&x).starts_with(&format!("{}/", y));
    }
    let px = static_prefix(&x);
    let py = static_prefix(&y);
    px.starts_with(py) || py.starts_with(px)
}
