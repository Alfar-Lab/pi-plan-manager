use regex::Regex;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::{
    fs::{self, OpenOptions},
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::OnceLock,
    thread,
    time::{Duration, Instant},
};

pub(crate) struct Phase {
    pub title: String,
    pub tasks: Vec<Task>,
    pub legacy_tasks: usize,
}

pub(crate) struct Task {
    pub id: String,
    pub status: String,
    pub agent: Option<String>,
    pub files: Vec<String>,
    pub deps: Vec<usize>,
    pub goal: String,
    pub contract: String,
    pub steps: Vec<String>,
    pub verify: String,
}

fn phase_path(root: &Path, name: &str) -> PathBuf {
    root.join("tasks").join(format!("{name}.json"))
}

pub(crate) fn write(
    root: &Path,
    name: &str,
    phase: &mut Value,
    touched: &HashSet<String>,
) -> Result<(), String> {
    validate_phase(phase, name)?;
    crate::setup::with_updated_metadata(root, |now| {
        let stamp = Value::String(now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
        for task in phase["tasks"]
            .as_array_mut()
            .expect("validated tasks array")
        {
            if touched.contains(task["id"].as_str().expect("validated task id")) {
                task["updated_at"] = stamp.clone();
            }
        }
        phase["updated_at"] = stamp;
        let mut data = serde_json::to_vec_pretty(phase).map_err(|error| error.to_string())?;
        data.push(b'\n');
        crate::atomic_write(&phase_path(root, name), &data)
    })
}

pub(crate) fn with_lock<T>(
    root: &Path,
    name: &str,
    f: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    with_file_lock(&phase_path(root, name), f)
}

pub(crate) fn with_file_lock<T>(
    path: &Path,
    f: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    struct Lock(PathBuf);
    impl Drop for Lock {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    // Keep the existing lockfile protocol interoperable with older ppm processes.
    let lock = path.with_extension("json.lock");
    let started = Instant::now();
    loop {
        match OpenOptions::new().write(true).create_new(true).open(&lock) {
            Ok(_) => break,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                match fs::metadata(&lock).and_then(|meta| meta.modified()) {
                    Ok(modified)
                        if modified
                            .elapsed()
                            .is_ok_and(|age| age > Duration::from_secs(30)) =>
                    {
                        match fs::remove_file(&lock) {
                            Ok(()) => continue,
                            Err(error) if error.kind() == ErrorKind::NotFound => continue,
                            Err(error) => return Err(crate::io_error(&error, "unlink", &lock)),
                        }
                    }
                    Ok(_) => {}
                    Err(error) if error.kind() == ErrorKind::NotFound => continue,
                    Err(error) => return Err(crate::io_error(&error, "stat", &lock)),
                }
                if started.elapsed() > Duration::from_secs(10) {
                    return Err(format!("timed out waiting for lock: {}", lock.display()));
                }
                thread::sleep(Duration::from_millis(35));
            }
            Err(error) => return Err(crate::io_error(&error, "open", &lock)),
        }
    }
    let _lock = Lock(lock);
    f()
}

fn backup_tree(source: &Path, dest: &Path) -> Result<(), String> {
    fs::create_dir(dest).map_err(|error| crate::io_error(&error, "mkdir", dest))?;
    fn copy_contents(source: &Path, dest: &Path) -> std::io::Result<()> {
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            let target = dest.join(entry.file_name());
            let kind = entry.file_type()?;
            if kind.is_dir() {
                fs::create_dir(&target)?;
                copy_contents(&entry.path(), &target)?;
            } else if kind.is_symlink() {
                let link = fs::read_link(entry.path())?;
                // Preserve link target when moving it into the sibling backup directory.
                let link = if link.is_relative() {
                    source.join(link)
                } else {
                    link
                };
                #[cfg(unix)]
                std::os::unix::fs::symlink(link, target)?;
                #[cfg(windows)]
                {
                    use std::os::windows::fs::FileTypeExt;
                    if kind.is_symlink_dir() {
                        std::os::windows::fs::symlink_dir(link, target)?;
                    } else {
                        std::os::windows::fs::symlink_file(link, target)?;
                    }
                }
            } else if kind.is_file() {
                fs::copy(entry.path(), target)?;
            } else {
                return Err(std::io::Error::other(format!(
                    "cannot back up {}",
                    entry.path().display()
                )));
            }
        }
        Ok(())
    }
    if let Err(error) = copy_contents(source, dest) {
        let _ = fs::remove_dir_all(dest);
        return Err(crate::io_error(&error, "copy", source));
    }
    Ok(())
}

pub(crate) fn migrate_plan(project: &Path, plan: &str, dry_run: bool) -> Result<Value, String> {
    if !crate::safe_name(plan, b"._-") {
        return Err(format!("invalid plan name: {plan}"));
    }
    let root = project.join(".ppm").join(plan);
    if !root.is_dir() {
        return Err(format!("plan not found: {}", root.display()));
    }
    let mut pending = Vec::new();
    let mut tasks = 0;
    // Validate all phases before touching disk. Re-read under lock when applying.
    for name in crate::phase_names(&root)? {
        let (_, touched) = read_raw(&root, &name)?;
        if !touched.is_empty() {
            pending.push(name);
            tasks += touched.len();
        }
    }
    let backup = if dry_run || pending.is_empty() {
        None
    } else {
        let dir = root.join("tasks");
        let now = chrono::Utc::now();
        let mut backup = dir.with_extension(format!("bak-{}", now.format("%Y%m%d")));
        if backup.exists() {
            backup = dir.with_extension(format!("bak-{}", now.format("%Y%m%d-%H%M%S")));
        }
        backup_tree(&dir, &backup)?;
        for name in &pending {
            with_lock(&root, name, || {
                let (mut phase, touched) = read_raw(&root, name)?;
                if touched.is_empty() {
                    return Ok(());
                }
                write(&root, name, &mut phase, &touched)
            })?;
        }
        Some(backup)
    };
    Ok(serde_json::json!({"plan": plan, "phases": pending, "tasks": tasks, "backup": backup}))
}

pub(crate) fn migrate_format(options: &crate::cli::Options<'_>) -> Result<String, String> {
    let plan = options.get("plan");
    if !crate::safe_name(plan, b"._-") {
        return Err(format!("invalid plan name: {plan}"));
    }
    let dry = options.has("dry-run");
    let project = crate::project_root(options.get("project"))?;
    let result = migrate_plan(&project, plan, dry)?;
    let phases = result["phases"].as_array().expect("migration phases array");
    let names = phases
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    let names = if names.is_empty() { "(none)" } else { &names };
    let backup = result["backup"]
        .as_str()
        .map(|path| format!(" Backup: {path}"))
        .unwrap_or_default();
    let verb = if dry { "Would migrate" } else { "Migrated" };
    Ok(format!(
        "{verb} {} phase file(s), {} task(s) in plan {plan}.{backup}\n{names}\n",
        phases.len(),
        result["tasks"]
    ))
}

pub(crate) fn read_raw(root: &Path, name: &str) -> Result<(Value, HashSet<String>), String> {
    let path = phase_path(root, name);
    let content = fs::read_to_string(&path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            format!("task file not found: {}", path.display())
        } else {
            crate::io_error(&error, "read", &path)
        }
    })?;
    let mut phase: Value = serde_json::from_str(&content)
        .map_err(|error| format!("invalid JSON in {}: {error}", path.display()))?;
    let before = phase
        .get("tasks")
        .and_then(Value::as_array)
        .map(|tasks| {
            tasks
                .iter()
                .map(serde_json::to_string)
                .collect::<Result<Vec<_>, _>>()
        })
        .transpose()
        .map_err(|error| error.to_string())?
        .unwrap_or_default();

    if let Some(tasks) = phase.get_mut("tasks").and_then(Value::as_array_mut) {
        for task in tasks {
            let Some(task) = task.as_object_mut() else {
                continue;
            };
            normalize_task(task);
        }
    }

    validate_phase(&phase, name)?;
    let task_values = phase
        .get("tasks")
        .and_then(Value::as_array)
        .expect("validated tasks array");
    let legacy_tasks = task_values
        .iter()
        .enumerate()
        .filter(|(index, task)| {
            serde_json::to_string(task).ok().as_deref() != before.get(*index).map(String::as_str)
        })
        .map(|(_, task)| task["id"].as_str().expect("validated task id").to_owned())
        .collect();
    Ok((phase, legacy_tasks))
}

pub(crate) fn read(root: &Path, name: &str) -> Result<Phase, String> {
    let (phase, legacy_tasks) = read_raw(root, name)?;
    Ok(analyze(&phase, name, legacy_tasks.len()))
}

pub(crate) fn analyze(phase: &Value, name: &str, legacy_tasks: usize) -> Phase {
    let task_values = phase["tasks"].as_array().expect("validated tasks array");
    let title = phase
        .get("title")
        .filter(|value| crate::js_truthy(value))
        .map_or_else(|| name.to_owned(), crate::js_string);
    let mut ids = HashMap::new();
    for (index, task) in task_values.iter().enumerate() {
        ids.insert(task["id"].as_str().expect("validated task id"), index);
    }
    let tasks = task_values
        .iter()
        .map(|task| {
            let details = &task["details"];
            let deps = task
                .get("pre_request")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|dep| ids[dep.as_str().expect("validated dependency")])
                .collect();
            Task {
                id: task["id"].as_str().unwrap().to_owned(),
                status: task["status"].as_str().unwrap().to_owned(),
                agent: task.get("agent").and_then(Value::as_str).map(str::to_owned),
                files: task
                    .get("files")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect(),
                deps,
                goal: details
                    .get("goal")
                    .and_then(Value::as_str)
                    .unwrap()
                    .to_owned(),
                contract: details
                    .get("contract")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                steps: details
                    .get("steps")
                    .and_then(Value::as_array)
                    .unwrap()
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect(),
                verify: details
                    .get("verify")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            }
        })
        .collect();
    Phase {
        title,
        tasks,
        legacy_tasks,
    }
}

pub(crate) fn normalize_task(task: &mut Map<String, Value>) {
    if task.get("status").and_then(Value::as_str) == Some("start") {
        task.insert("status".into(), Value::String("todo".into()));
    }
    if let Some(fail_desc) = task.shift_remove("fail_desc") {
        let legacy = crate::js_trim(fail_desc.as_str().unwrap_or_default());
        if !legacy.is_empty() {
            if !task.get("progress").is_some_and(Value::is_array) {
                normalize_progress(task);
            }
            task.get_mut("progress")
                .and_then(Value::as_array_mut)
                .expect("progress normalized to array")
                .push(
                    serde_json::json!({"time":"", "detail":format!("[legacy fail_desc] {legacy}")}),
                );
        }
    }
    normalize_details(task);
    normalize_progress(task);
}

pub(crate) fn validate_phase(phase: &Value, expected: &str) -> Result<(), String> {
    if !phase.is_object() {
        return Err("phase file root must be an object".into());
    }
    if phase.get("phase") != Some(&Value::String(expected.into())) {
        return Err(format!("phase field must equal {expected}"));
    }
    let tasks = phase
        .get("tasks")
        .and_then(Value::as_array)
        .ok_or_else(|| "tasks must be an array".to_owned())?;
    let mut ids = HashSet::new();
    for (index, task) in tasks.iter().enumerate() {
        let label = format!("tasks[{index}]");
        let obj = task
            .as_object()
            .ok_or_else(|| format!("{label} must be an object"))?;
        for field in ["id", "title", "status"] {
            if !obj
                .get(field)
                .and_then(Value::as_str)
                .is_some_and(|value| !crate::js_trim(value).is_empty())
            {
                return Err(format!("{label}.{field} must be a non-empty string"));
            }
        }
        let id = task["id"].as_str().unwrap();
        if !ids.insert(id.to_owned()) {
            return Err(format!("duplicate task id: {id}"));
        }
        let status = task["status"].as_str().unwrap();
        if !["todo", "in_progress", "completed", "fail"].contains(&status) {
            return Err(format!("{label}.status is invalid: {status}"));
        }
        let details = obj
            .get("details")
            .and_then(Value::as_object)
            .ok_or_else(|| format!("{label}.details must be an object"))?;
        if !details.get("goal").is_some_and(Value::is_string) {
            return Err(format!("{label}.details.goal must be a string"));
        }
        if !details.get("steps").is_some_and(Value::is_array) {
            return Err(format!("{label}.details.steps must be an array of strings"));
        }
        if !obj.get("progress").is_some_and(Value::is_array) {
            return Err(format!("{label}.progress must be an array"));
        }
        for progress in obj["progress"].as_array().unwrap() {
            if !progress.is_object() || !progress.get("detail").is_some_and(Value::is_string) {
                return Err(format!(
                    "{label}.progress entries must be objects with detail string"
                ));
            }
        }
        validate_files(task, index)?;
        validate_agent(task, index)?;
    }
    for (index, task) in tasks.iter().enumerate() {
        validate_pre_request(task, index, &ids)?;
    }
    detect_cycles(tasks)
}

fn validate_pre_request(task: &Value, index: usize, ids: &HashSet<String>) -> Result<(), String> {
    let Some(deps) = task.get("pre_request") else {
        return Ok(());
    };
    let label = format!("tasks[{index}].pre_request");
    let deps = deps
        .as_array()
        .ok_or_else(|| format!("{label} must be an array of task ids"))?;
    let id = task["id"].as_str().unwrap();
    let mut seen = HashSet::new();
    for dep in deps {
        let Some(dep) = dep
            .as_str()
            .filter(|value| !crate::js_trim(value).is_empty())
        else {
            return Err(format!("{label} entries must be non-empty strings"));
        };
        if dep == id {
            return Err(format!("{label} cannot reference the task itself: {dep}"));
        }
        if !ids.contains(dep) {
            return Err(format!(
                "{label} references unknown task id in same phase: {dep}"
            ));
        }
        if !seen.insert(dep) {
            return Err(format!("{label} contains duplicate entry: {dep}"));
        }
    }
    Ok(())
}

fn detect_cycles(tasks: &[Value]) -> Result<(), String> {
    let mut colors = vec![0u8; tasks.len()];
    let indices: HashMap<&str, usize> = tasks
        .iter()
        .enumerate()
        .map(|(index, task)| (task["id"].as_str().unwrap(), index))
        .collect();
    let mut stack = Vec::new();
    for start in 0..tasks.len() {
        if colors[start] == 0 {
            visit(start, tasks, &indices, &mut colors, &mut stack)?;
        }
    }
    Ok(())
}

fn visit(
    index: usize,
    tasks: &[Value],
    ids: &HashMap<&str, usize>,
    colors: &mut [u8],
    stack: &mut Vec<usize>,
) -> Result<(), String> {
    if colors[index] == 1 {
        let start = stack.iter().position(|value| *value == index).unwrap();
        let mut cycle: Vec<&str> = stack[start..]
            .iter()
            .map(|i| tasks[*i]["id"].as_str().unwrap())
            .collect();
        cycle.push(tasks[index]["id"].as_str().unwrap());
        return Err(format!(
            "pre_request cycle detected: {}",
            cycle.join(" -> ")
        ));
    }
    if colors[index] == 2 {
        return Ok(());
    }
    colors[index] = 1;
    stack.push(index);
    if let Some(deps) = tasks[index].get("pre_request").and_then(Value::as_array) {
        for dep in deps {
            visit(ids[dep.as_str().unwrap()], tasks, ids, colors, stack)?;
        }
    }
    stack.pop();
    colors[index] = 2;
    Ok(())
}

fn validate_files(task: &Value, index: usize) -> Result<(), String> {
    let Some(files) = task.get("files") else {
        return Ok(());
    };
    let label = format!("tasks[{index}].files");
    let files = files
        .as_array()
        .ok_or_else(|| format!("{label} must be an array of repo-relative paths or globs"))?;
    let mut seen = HashSet::new();
    for file in files {
        let Some(file) = file
            .as_str()
            .filter(|value| !crate::js_trim(value).is_empty())
        else {
            return Err(format!("{label} entries must be non-empty strings"));
        };
        let drive = matches!(file.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
        if Path::new(file).is_absolute() || drive {
            return Err(format!("{label} must be repo-relative: {file}"));
        }
        if file.split(['/', '\\']).any(|part| part == "..") {
            return Err(format!("{label} must not contain \"..\": {file}"));
        }
        if !seen.insert(file) {
            return Err(format!("{label} contains duplicate entry: {file}"));
        }
    }
    Ok(())
}

fn validate_agent(task: &Value, index: usize) -> Result<(), String> {
    let Some(agent) = task.get("agent") else {
        return Ok(());
    };
    let valid = ["explore", "implement", "review", "verify"];
    if !agent.as_str().is_some_and(|value| valid.contains(&value)) {
        return Err(format!(
            "tasks[{index}].agent must be one of explore|implement|review|verify: {}",
            crate::js_string(agent)
        ));
    }
    Ok(())
}

fn normalize_details(task: &mut Map<String, Value>) {
    let details_is_object = task.get("details").is_some_and(Value::is_object);
    if details_is_object {
        let details = task.get_mut("details").unwrap().as_object_mut().unwrap();
        for field in ["goal", "contract"] {
            if !details.get(field).is_some_and(Value::is_string) {
                let value = details.get(field).cloned().unwrap_or(Value::Null);
                details.insert(
                    field.into(),
                    Value::String(if crate::js_truthy(&value) {
                        crate::js_string(&value)
                    } else {
                        String::new()
                    }),
                );
            }
        }
        if !details.get("steps").is_some_and(Value::is_array) {
            let steps = match details.get("steps") {
                Some(Value::String(value)) => vec![Value::String(value.clone())],
                _ => Vec::new(),
            };
            details.insert("steps".into(), Value::Array(steps));
        } else {
            let steps = details["steps"]
                .as_array()
                .unwrap()
                .iter()
                .map(|step| {
                    if crate::js_truthy(step) {
                        Value::String(crate::js_string(step))
                    } else {
                        Value::String(String::new())
                    }
                })
                .collect();
            details.insert("steps".into(), Value::Array(steps));
        }
        if files_label().is_match(details["goal"].as_str().unwrap()) {
            let moved = parse_legacy_detail(details["goal"].as_str().unwrap());
            details.insert("goal".into(), Value::String(moved.0));
            details.insert(
                "contract".into(),
                Value::String(join(&moved.1, details["contract"].as_str().unwrap())),
            );
            let mut steps = moved.2;
            steps.extend(
                details["steps"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned),
            );
            details.insert(
                "steps".into(),
                Value::Array(steps.into_iter().map(Value::String).collect()),
            );
            let verify = details
                .get("verify")
                .filter(|value| crate::js_truthy(value))
                .map(crate::js_string)
                .unwrap_or_default();
            details.insert("verify".into(), Value::String(join(&moved.3, &verify)));
        }
        let steps = details["steps"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect::<Vec<_>>();
        details.insert(
            "steps".into(),
            Value::Array(split_steps(steps).into_iter().map(Value::String).collect()),
        );
        if !details.get("verify").is_some_and(Value::is_string) {
            let value = details.get("verify").cloned().unwrap_or(Value::Null);
            details.insert(
                "verify".into(),
                Value::String(if crate::js_truthy(&value) {
                    crate::js_string(&value)
                } else {
                    String::new()
                }),
            );
        }
        return;
    }
    let legacy = task
        .get("detail")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let (goal, contract, steps, verify) = parse_legacy_detail(legacy);
    task.insert(
        "details".into(),
        serde_json::json!({"goal":goal,"contract":contract,"steps":steps,"verify":verify}),
    );
    task.remove("detail");
}

fn normalize_progress(task: &mut Map<String, Value>) {
    if let Some(progress) = task.get("progress").and_then(Value::as_array) {
        let entries = progress.iter().map(|item| {
            if item.is_object() {
                serde_json::json!({"time": js_string_default(item.get("time")), "detail": js_string_default(item.get("detail"))})
            } else {
                serde_json::json!({"time":"", "detail":js_string_default(Some(item))})
            }
        }).collect();
        task.insert("progress".into(), Value::Array(entries));
        return;
    }
    let mut entries: Vec<Value> = Vec::new();
    if let Some(progress) = task
        .get("progress")
        .and_then(Value::as_str)
        .filter(|value| !crate::js_trim(value).is_empty())
    {
        for line in progress.split('\n') {
            if let Some(captures) = timestamp_regex().captures(line) {
                entries.push(serde_json::json!({"time":captures.get(1).unwrap().as_str(),"detail":line[captures.get(0).unwrap().end()..].to_owned()}));
            } else if let Some(last) = entries.last_mut() {
                let detail = last["detail"].as_str().unwrap_or_default().to_owned();
                last["detail"] = Value::String(format!("{detail}\n{line}"));
            } else {
                entries.push(serde_json::json!({"time":"", "detail":line}));
            }
        }
    }
    task.insert("progress".into(), Value::Array(entries));
}

fn js_string_default(value: Option<&Value>) -> String {
    value
        .filter(|value| crate::js_truthy(value))
        .map(crate::js_string)
        .unwrap_or_default()
}

fn parse_legacy_detail(input: &str) -> (String, String, Vec<String>, String) {
    let marks = detail_label_regex()
        .captures_iter(input)
        .map(|captures| {
            let whole = captures.get(0).unwrap();
            (
                whole.start(),
                whole.end(),
                captures.get(1).unwrap().as_str(),
                captures.get(2).map(|value| value.as_str().to_owned()),
            )
        })
        .collect::<Vec<_>>();
    let mut sections: HashMap<&str, Vec<String>> =
        ["goal", "files", "contract", "steps", "verify", "done when"]
            .into_iter()
            .map(|key| (key, Vec::new()))
            .collect();
    let first = marks.first().map(|mark| mark.0).unwrap_or(input.len());
    sections
        .get_mut("goal")
        .unwrap()
        .push(input[..first].to_owned());
    for (i, (_, end, label_text, qualifier)) in marks.iter().enumerate() {
        let body_end = marks.get(i + 1).map(|mark| mark.0).unwrap_or(input.len());
        let body = crate::js_trim(&input[*end..body_end]);
        let key = label_text.to_ascii_lowercase();
        let label = if key == "files" {
            "Scope"
        } else if qualifier.is_some() {
            label_text
        } else {
            ""
        };
        let qualifier = qualifier.as_deref().map(crate::js_trim).unwrap_or_default();
        if !body.is_empty() {
            let value = if !label.is_empty() {
                format!(
                    "{label}{}: {body}",
                    if qualifier.is_empty() {
                        String::new()
                    } else {
                        format!(" {qualifier}")
                    }
                )
            } else {
                body.to_owned()
            };
            sections.get_mut(key.as_str()).unwrap().push(value);
        }
    }
    let text = |key: &str| {
        sections[key]
            .iter()
            .map(|part| crate::js_trim(part))
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let goal = text("goal");
    let contract = [text("files"), text("contract")]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    let raw_steps = text("steps")
        .split('\n')
        .map(|line| {
            let line = step_prefix_regex().replace(line, "");
            crate::js_trim(&line).to_owned()
        })
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>();
    let steps = split_steps(raw_steps);
    let done_when = text("done when");
    let verify = [
        text("verify"),
        if done_when.is_empty() {
            String::new()
        } else {
            format!("Done when: {done_when}")
        },
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join("\n");
    (goal, contract, steps, verify)
}

fn split_steps(steps: Vec<String>) -> Vec<String> {
    if steps.len() != 1 {
        return steps;
    }
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut tick = false;
    let mut depth = 0usize;
    for ch in steps[0].chars() {
        if ch == '`' {
            tick = !tick;
        } else if !tick && "([{".contains(ch) {
            depth += 1;
        } else if !tick && ")]}".contains(ch) && depth > 0 {
            depth -= 1;
        }
        if ch == ';' && !tick && depth == 0 {
            parts.push(std::mem::take(&mut current));
            continue;
        }
        current.push(ch);
    }
    parts.push(current);
    let out = parts
        .into_iter()
        .map(|part| crate::js_trim(&part).to_owned())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    if out.len() > 1 {
        out
    } else {
        steps
    }
}

fn join(a: &str, b: &str) -> String {
    [a, b]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn detail_label_regex() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?m)^[ \t]*(?i-u:(Goal|Files|Contract|Steps|Verify|Done when))([ \t]*\([^)\n]*\))?[ \t]*:[ \t]*").unwrap())
}
fn files_label() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?m)^[ \t]*(?i-u:Files)([ \t]*\([^)\n]*\))?[ \t]*:").unwrap())
}
fn step_prefix_regex() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^\s*(?:[-*]|\d+[.)])\s+").unwrap())
}
fn timestamp_regex() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^\[(\d{4}-\d{2}-\d{2}T[\d:.]+Z)\]\s?").unwrap())
}

#[cfg(test)]
mod tests {
    use super::{normalize_progress, normalize_task, parse_legacy_detail};
    use serde_json::{json, Value};

    #[test]
    fn legacy_progress_order_is_observable() {
        let mut task: Value =
            serde_json::from_str(r#"{"progress":[{"detail":"done","time":""}]}"#).unwrap();
        let before = task.to_string();
        normalize_progress(task.as_object_mut().unwrap());
        assert_ne!(task.to_string(), before);
        assert_eq!(
            task.to_string(),
            json!({"progress": [{"time": "", "detail": "done"}]}).to_string()
        );
    }

    #[test]
    fn extracting_files_preserves_existing_verification() {
        let mut task =
            json!({"details": {"goal": "build\nFiles: app.rs\nVerify: run tests", "verify": 42}});
        normalize_task(task.as_object_mut().unwrap());
        assert_eq!(task["details"]["verify"], "run tests\n42");
    }

    #[test]
    fn legacy_detail_accepts_qualified_ascii_labels_only() {
        let (goal, _, steps, verify) =
            parse_legacy_detail("ſteps: literal goal\nSteps (foo(bar): build\nVerify: test");
        assert_eq!(goal, "ſteps: literal goal");
        assert_eq!(steps, ["Steps (foo(bar): build"]);
        assert_eq!(verify, "test");
    }
}
