use serde_json::{Map, Value};
use std::{
    collections::HashMap,
    fs,
    io::{self, Read},
    path::Path,
};

const MAX_PROGRESS_CHARS: usize = 400;

const TRANSITIONS: &[(&str, &[&str])] = &[
    ("in_progress", &["todo", "fail"]),
    ("completed", &["in_progress"]),
    ("fail", &["todo", "in_progress"]),
    ("todo", &["in_progress", "completed", "fail"]),
];

pub(crate) fn run(op: &str, options: &crate::cli::Options) -> Result<String, String> {
    let root = crate::plan_root(options)?;
    let phase_name = options.get("phase");
    if !phase_name
        .strip_prefix("phase_")
        .is_some_and(|suffix| crate::safe_name(suffix, b"_-"))
    {
        return Err(format!("invalid phase name: {phase_name}"));
    }
    match op {
        "task_list" => {
            let (phase, _) = crate::phase::read_raw(&root, phase_name)?;
            let tasks = tasks(&phase)?;
            let lines: Vec<_> = tasks
                .iter()
                .map(|task| {
                    let deps = deps(task);
                    format!(
                        "{} [{}] {}{}{}",
                        string(task, "id"),
                        string(task, "status"),
                        string(task, "title"),
                        if deps.is_empty() {
                            String::new()
                        } else {
                            format!(" (after {})", deps.join(", "))
                        },
                        if string(task, "status") == "todo"
                            && task
                                .get("progress")
                                .and_then(Value::as_array)
                                .is_some_and(|p| !p.is_empty())
                        {
                            " +progress"
                        } else {
                            ""
                        }
                    )
                })
                .collect();
            Ok(if lines.is_empty() {
                "No tasks.\n".into()
            } else {
                format!("{}\n", lines.join("\n"))
            })
        }
        "task_ready" => ready(&root, phase_name),
        "task_blocked" => blocked(&root, phase_name),
        "task_get" => get(&root, phase_name, options.get("task-id")),
        "task_upsert" => upsert(&root, phase_name, options),
        "task_remove" => remove(&root, phase_name, options),
        "task_in_progress" => set_status(&root, phase_name, options, "in_progress"),
        "task_completed" => set_status(&root, phase_name, options, "completed"),
        "task_fail" => set_status(&root, phase_name, options, "fail"),
        "task_reset" => set_status(&root, phase_name, options, "todo"),
        "task_write_progress" => progress(&root, phase_name, options),
        _ => Err(format!("unknown task operation: {op}")),
    }
}

fn tasks(phase: &Value) -> Result<&Vec<Value>, String> {
    phase
        .get("tasks")
        .and_then(Value::as_array)
        .ok_or_else(|| "tasks must be an array".into())
}
fn string<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}
fn deps(task: &Value) -> Vec<String> {
    task.get("pre_request")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}
fn statuses(phase: &Value) -> Result<HashMap<String, String>, String> {
    Ok(tasks(phase)?
        .iter()
        .map(|t| (string(t, "id").into(), string(t, "status").into()))
        .collect())
}
fn waiting(task: &Value, status: &HashMap<String, String>) -> Vec<String> {
    deps(task)
        .into_iter()
        .filter(|id| status.get(id).map(String::as_str) != Some("completed"))
        .collect()
}
fn ready_tasks(phase: &Value) -> Result<Vec<&Value>, String> {
    let status = statuses(phase)?;
    Ok(tasks(phase)?
        .iter()
        .filter(|t| string(t, "status") == "todo" && waiting(t, &status).is_empty())
        .collect())
}
fn blocked_tasks(phase: &Value) -> Result<Vec<(&Value, Vec<String>)>, String> {
    let status = statuses(phase)?;
    Ok(tasks(phase)?
        .iter()
        .filter_map(|t| {
            let unmet = waiting(t, &status);
            (string(t, "status") == "todo" && !unmet.is_empty()).then_some((t, unmet))
        })
        .collect())
}
fn phase_done_note(root: &Path, name: &str) -> Result<String, String> {
    let names = crate::phase_names(root)?;
    let next = names
        .iter()
        .position(|n| n == name)
        .and_then(|i| names.get(i + 1));
    Ok(format!(
        "Phase {name} complete. {}",
        next.map_or("Plan complete.".to_owned(), |n| format!("Next: {n}"))
    ))
}
fn ready(root: &Path, name: &str) -> Result<String, String> {
    let (phase, _) = crate::phase::read_raw(root, name)?;
    let ready = ready_tasks(&phase)?;
    if !ready.is_empty() {
        let lines: Vec<_> = ready
            .iter()
            .map(|t| {
                let files = t
                    .get("files")
                    .and_then(Value::as_array)
                    .filter(|a| !a.is_empty())
                    .map(|a| {
                        format!(
                            " | files: {}",
                            a.iter()
                                .map(crate::js_string)
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    })
                    .unwrap_or_default();
                format!(
                    "{}{} {}{}",
                    string(t, "id"),
                    if string(t, "agent").is_empty() {
                        String::new()
                    } else {
                        format!(" [{}]", string(t, "agent"))
                    },
                    string(t, "title"),
                    files
                )
            })
            .collect();
        return Ok(format!("Ready {}:\n{}\n", lines.len(), lines.join("\n")));
    }
    let task_list = tasks(&phase)?;
    if task_list.iter().all(|t| string(t, "status") == "completed") {
        return Ok(format!(
            "No ready tasks. {}\n",
            phase_done_note(root, name)?
        ));
    }
    let running: Vec<_> = task_list
        .iter()
        .filter(|t| string(t, "status") == "in_progress")
        .map(|t| string(t, "id"))
        .collect();
    let failed: Vec<_> = task_list
        .iter()
        .filter(|t| string(t, "status") == "fail")
        .map(|t| string(t, "id"))
        .collect();
    let blocked = blocked_tasks(&phase)?;
    let mut parts = vec!["No ready tasks.".to_owned()];
    if !running.is_empty() {
        parts.push(format!("In progress: {}.", running.join(", ")));
    }
    if !failed.is_empty() {
        parts.push(format!("Failed: {}.", failed.join(", ")));
    }
    if !blocked.is_empty() {
        parts.push(format!(
            "Blocked: {}.",
            blocked
                .iter()
                .map(|(t, w)| format!("{} (waiting {})", string(t, "id"), w.join(", ")))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    Ok(format!("{}\n", parts.join(" ")))
}
fn blocked(root: &Path, name: &str) -> Result<String, String> {
    let (phase, _) = crate::phase::read_raw(root, name)?;
    let rows = blocked_tasks(&phase)?;
    Ok(if rows.is_empty() {
        "No blocked tasks.\n".into()
    } else {
        format!(
            "{}\n",
            rows.iter()
                .map(|(t, w)| format!(
                    "{} {} | waiting: {}",
                    string(t, "id"),
                    string(t, "title"),
                    w.join(", ")
                ))
                .collect::<Vec<_>>()
                .join("\n")
        )
    })
}
fn get(root: &Path, name: &str, id: &str) -> Result<String, String> {
    let (phase, _) = crate::phase::read_raw(root, name)?;
    let task = tasks(&phase)?
        .iter()
        .find(|t| string(t, "id") == id)
        .ok_or_else(|| format!("task not found: {id}"))?;
    let d = task.get("details").and_then(Value::as_object);
    let dep = deps(task);
    let mut meta = vec![format!("Phase: {name}")];
    if !dep.is_empty() {
        meta.push(format!("After: {}", dep.join(", ")));
    }
    if !string(task, "agent").is_empty() {
        meta.push(format!("Agent: {}", string(task, "agent")));
    }
    if let Some(files) = task
        .get("files")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
    {
        meta.push(format!(
            "Files: {}",
            files
                .iter()
                .map(crate::js_string)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let status = if string(task, "status") != "todo" {
        string(task, "status").to_owned()
    } else {
        let map = statuses(&phase)?;
        let unmet = waiting(task, &map);
        if unmet.is_empty() {
            "todo, ready".into()
        } else {
            format!("todo, blocked: waiting {}", unmet.join(", "))
        }
    };
    let mut details = Vec::new();
    if let Some(v) = d
        .and_then(|d| d.get("goal"))
        .filter(|v| crate::js_truthy(v))
    {
        details.push(format!("Goal: {}", crate::js_string(v)));
    }
    if let Some(v) = d
        .and_then(|d| d.get("contract"))
        .filter(|v| crate::js_truthy(v))
    {
        details.push(format!("Contract: {}", crate::js_string(v)));
    }
    if let Some(steps) = d
        .and_then(|d| d.get("steps"))
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
    {
        details.push(format!(
            "Steps:\n{}",
            steps
                .iter()
                .enumerate()
                .map(|(i, s)| format!("{}. {}", i + 1, crate::js_string(s)))
                .collect::<Vec<_>>()
                .join("\n")
        ));
    }
    if let Some(v) = d
        .and_then(|d| d.get("verify"))
        .filter(|v| crate::js_truthy(v))
    {
        details.push(format!("Verify: {}", crate::js_string(v)));
    }
    let mut blocks = vec![
        format!(
            "{} [{}] {}",
            string(task, "id"),
            status,
            string(task, "title")
        ),
        meta.join(" | "),
        format!("## Detail\n{}", details.join("\n\n")),
    ];
    if let Some(progress) = task
        .get("progress")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
    {
        blocks.push(format!(
            "## Progress\n{}",
            progress
                .iter()
                .map(|p| format!("[{}] {}", string(p, "time"), string(p, "detail")))
                .collect::<Vec<_>>()
                .join("\n")
        ));
    }
    Ok(format!("{}\n", blocks.join("\n")))
}

fn mutate<T>(
    root: &Path,
    name: &str,
    id: &str,
    f: impl FnOnce(&mut Value) -> Result<T, String>,
) -> Result<T, String> {
    let file = root.join("tasks").join(format!("{name}.json"));
    if !file.exists() {
        return Err(format!("task file not found: {}", file.display()));
    }
    crate::phase::with_lock(root, name, || {
        let (mut phase, mut touched) = crate::phase::read_raw(root, name)?;
        let result = f(&mut phase)?;
        touched.insert(id.to_owned());
        crate::phase::write(root, name, &mut phase, &touched)?;
        Ok(result)
    })
}
fn task_mut<'a>(phase: &'a mut Value, id: &str) -> Result<&'a mut Map<String, Value>, String> {
    let tasks = phase
        .get_mut("tasks")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| "tasks must be an array".to_owned())?;
    let task = tasks
        .iter_mut()
        .find(|t| string(t, "id") == id)
        .ok_or_else(|| format!("task not found: {id}"))?;
    task.as_object_mut()
        .ok_or_else(|| format!("task {id} must be an object"))
}
fn editable(task: &Map<String, Value>, id: &str, force: bool) -> Result<(), String> {
    let status = task.get("status").and_then(Value::as_str).unwrap_or("");
    if !["todo", "fail"].contains(&status) && !force {
        Err(format!(
            "task {id} is {status}; only todo/fail tasks can be changed (use --force to override)"
        ))
    } else {
        Ok(())
    }
}
fn remove(root: &Path, name: &str, o: &crate::cli::Options) -> Result<String, String> {
    let id = o.get("task-id");
    let left = mutate(root, name, id, |phase| {
        let current = phase
            .get("tasks")
            .and_then(Value::as_array)
            .ok_or_else(|| "tasks must be an array".to_owned())?;
        let task = current
            .iter()
            .find(|t| string(t, "id") == id)
            .ok_or_else(|| format!("task not found: {id}"))?;
        editable(
            task.as_object()
                .ok_or_else(|| "task must be an object".to_owned())?,
            id,
            o.has("force"),
        )?;
        let dependent: Vec<_> = current
            .iter()
            .filter(|t| deps(t).iter().any(|d| d == id))
            .map(|t| string(t, "id"))
            .collect();
        if !dependent.is_empty() {
            return Err(format!(
                "task {id} is in pre_request of: {} (upsert those first)",
                dependent.join(", ")
            ));
        }
        let arr = phase["tasks"].as_array_mut().unwrap();
        arr.retain(|t| string(t, "id") != id);
        Ok(arr.len())
    })?;
    Ok(format!("{id}: removed\n{name}: {left} task(s)\n"))
}
fn earlier_unfinished(root: &Path, name: &str) -> Result<Vec<String>, String> {
    let names = crate::phase_names(root)?;
    let index = names.iter().position(|n| n == name).unwrap_or(0);
    let mut out = Vec::new();
    for n in names.iter().take(index) {
        let (p, _) = crate::phase::read_raw(root, n)?;
        if tasks(&p)?
            .iter()
            .any(|t| string(t, "status") != "completed")
        {
            out.push(n.clone());
        }
    }
    Ok(out)
}
fn set_status(
    root: &Path,
    name: &str,
    o: &crate::cli::Options,
    next: &str,
) -> Result<String, String> {
    let id = o.get("task-id");
    let (old, phase) = mutate(root, name, id, |phase| {
        let old = {
            let task = phase
                .get("tasks")
                .and_then(Value::as_array)
                .and_then(|a| a.iter().find(|t| string(t, "id") == id))
                .ok_or_else(|| format!("task not found: {id}"))?;
            let status = string(task, "status").to_owned();
            if !o.has("force") {
                if status == next {
                    return Err(format!("task {id} is already {next}"));
                }
                let allowed = TRANSITIONS
                    .iter()
                    .find(|(to, _)| *to == next)
                    .map(|(_, from)| *from)
                    .unwrap_or(&[]);
                if !allowed.contains(&status.as_str()) {
                    return Err(format!("invalid transition for {id}: {status} -> {next} (allowed from: {}; use --force to override)",allowed.join(", ")));
                }
                if next == "in_progress" {
                    let map = statuses(phase)?;
                    let task = phase["tasks"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|t| string(t, "id") == id)
                        .unwrap();
                    let unmet = waiting(task, &map);
                    if !unmet.is_empty() {
                        return Err(format!("task {id} is blocked by unmet pre_request: {} (use --force to override)",unmet.join(", ")));
                    }
                    let unfinished = earlier_unfinished(root, name)?;
                    if !unfinished.is_empty() {
                        return Err(format!(
                            "earlier phase not completed: {} (use --force to override)",
                            unfinished.join(", ")
                        ));
                    }
                }
            }
            status
        };
        phase["tasks"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|t| string(t, "id") == id)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert("status".into(), Value::String(next.into()));
        Ok((old, phase.clone()))
    })?;
    let mut parts = vec![format!("{id}: {old} -> {next}.")];
    if next == "completed" {
        let unblocked: Vec<_> = ready_tasks(&phase)?
            .into_iter()
            .filter(|t| deps(t).iter().any(|d| d == id))
            .map(|t| string(t, "id"))
            .collect();
        if !unblocked.is_empty() {
            parts.push(format!("Unblocked: {}.", unblocked.join(", ")));
        }
        if tasks(&phase)?
            .iter()
            .all(|t| string(t, "status") == "completed")
        {
            parts.push(phase_done_note(root, name)?);
        }
    }
    Ok(format!("{}\n", parts.join(" ")))
}
fn progress(root: &Path, name: &str, o: &crate::cli::Options) -> Result<String, String> {
    let text = crate::js_trim(o.get("progress-text"));
    if text.is_empty() {
        return Err("task_write_progress requires a non-empty --progress-text".into());
    }
    let len = text.chars().count();
    if len > MAX_PROGRESS_CHARS {
        return Err(format!(
            "--progress-text: got {len} characters; maximum is {MAX_PROGRESS_CHARS}. Shorten the summary and reference a log if needed."
        ));
    }
    let id = o.get("task-id");
    let entry = serde_json::json!({"time":crate::timestamp(),"detail":text});
    mutate(root, name, id, |phase| {
        let task = task_mut(phase, id)?;
        if o.has("replace") {
            task.insert("progress".into(), Value::Array(vec![entry]));
        } else {
            task.get_mut("progress")
                .and_then(Value::as_array_mut)
                .ok_or_else(|| format!("task {id}.progress must be an array"))?
                .push(entry);
        }
        Ok(())
    })?;
    Ok(format!(
        "{id}: progress {}\n",
        if o.has("replace") {
            "replaced"
        } else {
            "appended"
        }
    ))
}
fn parse_patches(raw: &str) -> Result<Vec<Map<String, Value>>, String> {
    let input = if raw == "-" {
        let mut s = String::new();
        io::stdin()
            .read_to_string(&mut s)
            .map_err(|e| crate::io_error(&e, "read", Path::new("<stdin>")))?;
        s
    } else {
        raw.to_owned()
    };
    let value: Value =
        serde_json::from_str(&input).map_err(|e| format!("--task is not valid JSON: {e}"))?;
    let patches = match value {
        Value::Array(a) => a,
        other => vec![other],
    };
    if patches.is_empty() {
        return Err("--task is an empty array".into());
    }
    patches
        .into_iter()
        .enumerate()
        .map(|(i, v)| {
            let obj = v.as_object().ok_or_else(|| {
                format!("--task[{i}] must be an object with a non-empty string id")
            })?;
            if !obj
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| !crate::js_trim(id).is_empty())
            {
                return Err(format!(
                    "--task[{i}] must be an object with a non-empty string id"
                ));
            }
            Ok(obj.clone())
        })
        .collect()
}
// Iterative RFC 7396 merge patch avoids recursion for deeply nested task details.
fn merge_patch(target: &mut Value, patch: Map<String, Value>) {
    let mut pending = vec![(Vec::<String>::new(), patch)];
    while let Some((path, obj)) = pending.pop() {
        let mut at = &mut *target;
        for key in &path {
            if !at.is_object() {
                *at = Value::Object(Map::new());
            }
            at = at
                .as_object_mut()
                .unwrap()
                .entry(key.clone())
                .or_insert(Value::Object(Map::new()));
        }
        if !at.is_object() {
            *at = Value::Object(Map::new());
        }
        for (key, value) in obj {
            let mut child = path.clone();
            child.push(key.clone());
            if value.is_null() {
                let mut parent = &mut *target;
                for p in &child[..child.len() - 1] {
                    parent = parent.get_mut(p).unwrap();
                }
                parent.as_object_mut().unwrap().remove(&key);
            } else if let Value::Object(nested) = value {
                pending.push((child, nested));
            } else {
                let mut parent = &mut *target;
                for p in &child[..child.len() - 1] {
                    parent = parent.get_mut(p).unwrap();
                }
                parent.as_object_mut().unwrap().insert(key, value);
            }
        }
    }
}
fn upsert(root: &Path, name: &str, o: &crate::cli::Options) -> Result<String, String> {
    let patches = parse_patches(o.get("task"))?;
    if !root.exists() {
        return Err(format!(
            "plan not found: {} (run ppm init --plan {} first)",
            root.display(),
            o.get("plan")
        ));
    }
    let dir = root.join("tasks");
    fs::create_dir_all(&dir).map_err(|e| crate::io_error(&e, "mkdir", &dir))?;
    let file = dir.join(format!("{name}.json"));
    let (phase, results) = crate::phase::with_lock(root, name, || {
        let (mut phase, mut touched) = if file.exists() {
            crate::phase::read_raw(root, name)?
        } else {
            (
                serde_json::json!({"phase":name,"title":name,"tasks":[]}),
                Default::default(),
            )
        };
        if !o.get("title").is_empty() {
            phase["title"] = Value::String(o.get("title").into());
        }
        let arr = phase
            .get_mut("tasks")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| "tasks must be an array".to_owned())?;
        let mut output = Vec::new();
        for mut patch in patches.clone() {
            let id = patch
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let status = patch.remove("status");
            let progress = patch.remove("progress");
            let index = arr.iter().position(|t| string(t, "id") == id);
            let existing = index.and_then(|i| arr.get(i));
            if let Some(task) = existing {
                editable(
                    task.as_object()
                        .ok_or_else(|| format!("task {id} must be an object"))?,
                    &id,
                    o.has("force"),
                )?;
            }
            if status.as_ref().is_some_and(|s| {
                s != &Value::String(existing.map_or("todo", |t| string(t, "status")).into())
            }) {
                return Err(format!("{id}: status is set only by task_in_progress/task_completed/task_fail/task_reset; omit it"));
            }
            if progress.as_ref().is_some_and(|p| {
                !p.is_null()
                    && p != &Value::String(String::new())
                    && !(p.as_array().is_some_and(Vec::is_empty))
            }) {
                return Err(format!(
                    "{id}: progress is written only by task_write_progress; omit it"
                ));
            }
            let fresh = existing.is_none();
            let mut task = existing
                .cloned()
                .unwrap_or_else(|| Value::Object(Map::new()));
            merge_patch(&mut task, patch);
            if fresh {
                task["status"] = Value::String("todo".into());
                task["progress"] = Value::Array(vec![]);
            }
            let object = task
                .as_object_mut()
                .ok_or_else(|| format!("task {id} must be an object"))?;
            crate::phase::normalize_task(object);
            if let Some(i) = index {
                arr[i] = task;
            } else {
                arr.push(task);
            }
            output.push(format!("{id}: {}", if fresh { "added" } else { "updated" }));
            touched.insert(id);
        }
        crate::phase::validate_phase(&phase, name).map_err(|mut output| {
            for (i, t) in phase["tasks"].as_array().unwrap().iter().enumerate() {
                output =
                    output.replace(&format!("tasks[{i}]"), &format!("task {}", string(t, "id")));
            }
            output
        })?;
        crate::phase::write(root, name, &mut phase, &touched)?;
        Ok((phase, output))
    })?;
    let final_phase = phase;
    let mut lines = results;
    for patch in &patches {
        let id = patch.get("id").and_then(Value::as_str).unwrap_or_default();
        if let Some(task) = tasks(&final_phase)?.iter().find(|t| string(t, "id") == id) {
            lines.extend(
                task_warnings(task)
                    .into_iter()
                    .map(|w| format!("warning: {w}")),
            );
        }
    }
    Ok(format!(
        "{}\n{name}: {} task(s)\n",
        lines.join("\n"),
        tasks(&final_phase)?.len()
    ))
}
fn task_warnings(task: &Value) -> Vec<String> {
    let id = string(task, "id");
    let details = task.get("details").and_then(Value::as_object);
    let mut missing = Vec::new();
    if details
        .and_then(|d| d.get("goal"))
        .and_then(Value::as_str)
        .is_none_or(|v| crate::js_trim(v).is_empty())
    {
        missing.push("goal");
    }
    if details
        .and_then(|d| d.get("verify"))
        .and_then(Value::as_str)
        .is_none_or(|v| crate::js_trim(v).is_empty())
    {
        missing.push("verify");
    }
    let mut warnings = Vec::new();
    if !missing.is_empty() {
        warnings.push(format!(
            "{id}: details missing context-packet fields: {}",
            missing.join(", ")
        ));
    }
    let detail_text = details
        .map(|d| {
            d.values()
                .map(crate::js_string)
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    if detail_text.lines().any(|line| {
        line.trim_start_matches([' ', '\t'])
            .to_ascii_lowercase()
            .starts_with("files:")
    }) {
        warnings.push(format!(
            "{id}: details contains a \"Files:\" section; list owned paths only in the files array"
        ));
    }
    if string(task, "agent").is_empty() {
        warnings.push(format!(
            "{id}: no agent role hint (explore|implement|review|verify)"
        ));
    }
    warnings
}
