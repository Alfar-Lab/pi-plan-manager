use crate::cli::Options;
use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, Timelike, Utc};
use serde_json::{Map, Value};
use std::{
    env, fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

const PLAN_DOCS: [&str; 4] = [
    "plan.objective.md",
    "plan.constraint_invariant.md",
    "plan.approach.md",
    "plan.risk.md",
];
const METADATA_FILE: &str = "metadata.json";
const LEGACY_FILE: &str = "plan.md";

pub(crate) fn run(op: &str, options: &Options<'_>) -> Result<String, String> {
    match op {
        "init" | "plan_init" => init(options),
        "migrate" => migrate(options),
        "clean_roots" => clean_roots(options),
        "metadata" => metadata(options),
        "migrate_metadata" => migrate_metadata(options),
        _ => Err(format!("operation not implemented: {op}")),
    }
}

pub(crate) fn registered_projects() -> Result<Vec<(String, PathBuf)>, String> {
    let (_, config_path) = config_paths()?;
    let config = read_config(&config_path)?;
    Ok(config
        .get("projects")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            Some((
                entry.get("name")?.as_str()?.to_owned(),
                PathBuf::from(entry.get("path")?.as_str()?),
            ))
        })
        .collect())
}

pub(crate) fn read_metadata(root: &Path) -> Result<Option<Value>, String> {
    let path = root.join(METADATA_FILE);
    let Some(value) = read_metadata_json(&path)? else {
        return Ok(None);
    };
    crate::validate::validate_metadata(&value)
        .map_err(|error| format!("{error} [{}]", path.display()))?;
    Ok(Some(value))
}

fn read_metadata_json(path: &Path) -> Result<Option<Value>, String> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(crate::io_error(&error, "read", path)),
    };
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|error| format!("metadata.json: invalid JSON [{}]: {error}", path.display()))
}

pub(crate) fn with_updated_metadata(
    root: &Path,
    write_phase: impl FnOnce(DateTime<Utc>) -> Result<(), String>,
) -> Result<(), String> {
    let path = root.join(METADATA_FILE);
    crate::phase::with_file_lock(&path, || {
        let now = Utc::now();
        let Some(mut metadata) = read_metadata_json(&path)? else {
            return write_phase(now);
        };
        let fields = metadata.as_object_mut().ok_or_else(|| {
            format!(
                "metadata.json: root must be a JSON object [{}]",
                path.display()
            )
        })?;
        let stamp = format_metadata_timestamp(now.timestamp_millis())
            .ok_or_else(|| "invalid current timestamp".to_string())?;
        if fields.get("updated-at").and_then(Value::as_str) == Some(stamp.as_str()) {
            return write_phase(now);
        }
        fields.insert("updated-at".into(), Value::String(stamp));
        let staged = crate::stage_write(&path, json_pretty(&metadata)?.as_bytes())?;
        // ponytail: each rename is atomic, not the pair. A journal is only needed for crash recovery across both files.
        write_phase(now)?;
        staged.persist(&path).map_err(|error| {
            format!(
                "phase saved, but {}",
                crate::io_error(&error.error, "write", &path)
            )
        })?;
        Ok(())
    })
}

fn init(options: &Options<'_>) -> Result<String, String> {
    let root = crate::project_root(options.get("project"))?;
    fs::create_dir_all(root.join(".ppm"))
        .map_err(|e| crate::io_error(&e, "mkdir", &root.join(".ppm")))?;
    if options.has("plan") {
        let plan = options.get("plan");
        if !crate::safe_name(plan, b"._-") {
            return Err(format!("invalid plan name: {plan}"));
        }
        let plan_root = root.join(".ppm").join(plan);
        let tasks = plan_root.join("tasks");
        fs::create_dir_all(&tasks).map_err(|e| crate::io_error(&e, "mkdir", &tasks))?;
        seed_metadata(&plan_root, plan)?;
        return register(&root).map(|()| format!("Plan initialized: {plan}\n"));
    }
    register(&root)?;
    Ok(format!("Project initialized: {}\n", root.display()))
}

fn migrate(options: &Options<'_>) -> Result<String, String> {
    let root = crate::project_root(options.get("project"))?;
    let source = root.join("docs").join("plans");
    let destination = root.join(".ppm");
    let entries = fs::read_dir(&source).map_err(|error| {
        if error.kind() == ErrorKind::NotFound {
            format!("legacy plans directory not found: {}", source.display())
        } else {
            crate::io_error(&error, "scandir", &source)
        }
    })?;
    let mut plans = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| crate::io_error(&error, "scandir", &source))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry
            .file_type()
            .map_err(|error| crate::io_error(&error, "lstat", &entry.path()))?
            .is_dir()
            && crate::safe_name(&name, b"._-")
        {
            plans.push(name);
        }
    }
    plans.sort();
    if plans.is_empty() {
        return Err(format!("no legacy plans found in: {}", source.display()));
    }
    let conflicts: Vec<_> = plans
        .iter()
        .filter(|name| destination.join(name).exists())
        .cloned()
        .collect();
    if !conflicts.is_empty() {
        return Err(format!(
            "migration stopped; destination already exists: {}",
            conflicts.join(", ")
        ));
    }
    let mut output = String::new();
    for name in &plans {
        output.push_str(&format!(
            "{}: docs/plans/{name} -> .ppm/{name}\n",
            if options.has("dry-run") {
                "Would migrate"
            } else {
                "Migrating"
            }
        ));
    }
    if options.has("dry-run") {
        return Ok(output);
    }
    fs::create_dir_all(&destination)
        .map_err(|error| crate::io_error(&error, "mkdir", &destination))?;
    for name in &plans {
        fs::rename(source.join(name), destination.join(name))
            .map_err(|error| crate::io_error(&error, "rename", &source.join(name)))?;
    }
    let dashboard = source.join("task.html");
    if dashboard.exists() {
        fs::remove_file(&dashboard)
            .map_err(|error| crate::io_error(&error, "unlink", &dashboard))?;
    }
    remove_empty_dir(&source)?;
    remove_empty_dir(&root.join("docs"))?;
    register(&root)?;
    output.push_str(&format!("Migration completed: {} plan(s)\n", plans.len()));
    Ok(output)
}

fn clean_roots(options: &Options<'_>) -> Result<String, String> {
    let (_, config_path) = config_paths()?;
    let config = read_config(&config_path)?;
    let projects = config
        .get("projects")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut kept = Vec::new();
    let mut removed = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for entry in projects {
        let Some(raw) = entry.get("path").and_then(Value::as_str) else {
            removed.push(
                entry
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or("<invalid>")
                    .to_owned(),
            );
            continue;
        };
        let Ok(path) = fs::canonicalize(raw) else {
            removed.push(raw.into());
            continue;
        };
        if !path.is_dir() || !path.join(".ppm").is_dir() || !seen.insert(path.clone()) {
            removed.push(raw.into());
            continue;
        }
        kept.push(serde_json::json!({ "name": path.file_name().unwrap_or_default().to_string_lossy(), "path": path }));
    }
    let dry = options.has("dry-run");
    let mut output = String::new();
    for item in &removed {
        output.push_str(&format!(
            "{}: {item}\n",
            if dry { "Would remove" } else { "Removed" }
        ));
    }
    if !dry {
        let mut updated = config;
        updated["projects"] = Value::Array(kept.clone());
        write_config(&config_path, &updated)?;
    }
    output.push_str(&format!(
        "{}: {}; active: {}\n",
        if dry { "Invalid" } else { "Cleaned" },
        removed.len(),
        kept.len()
    ));
    Ok(output)
}

fn metadata(options: &Options<'_>) -> Result<String, String> {
    let root = plan_directory(options)?;
    match read_metadata(&root)? {
        Some(value) => json_pretty(&value),
        None if root.join(LEGACY_FILE).exists() => {
            let project = root
                .parent()
                .and_then(Path::parent)
                .unwrap_or(Path::new(""));
            let quoted = project.display().to_string().replace('\'', "'\\''");
            Err(format!("metadata.json not found for plan {}; legacy plan.md present. Run: ppm migrate_metadata --plan {} --project '{}'", options.get("plan"), options.get("plan"), quoted))
        }
        None => Err(format!(
            "metadata.json not found: {}",
            root.join(METADATA_FILE).display()
        )),
    }
}

fn migrate_metadata(options: &Options<'_>) -> Result<String, String> {
    let root = plan_directory(options)?;
    let file = root.join(METADATA_FILE);
    if read_metadata(&root)?.is_some() {
        return Ok(format!(
            "Metadata already present and valid: {}. Nothing to migrate.\n",
            file.display()
        ));
    }
    let legacy = root.join(LEGACY_FILE);
    let content = fs::read_to_string(&legacy).map_err(|error| {
        if error.kind() == ErrorKind::NotFound {
            format!("legacy plan.md not found: {}", legacy.display())
        } else {
            crate::io_error(&error, "read", &legacy)
        }
    })?;
    let stat = fs::metadata(&legacy).map_err(|error| crate::io_error(&error, "stat", &legacy))?;
    let value = metadata_from_legacy(&root, &content, &stat, options.get("plan"))?;
    let pretty = json_pretty(&value)?;
    if options.has("dry-run") {
        return Ok(format!("Would write {}:\n{pretty}", file.display()));
    }
    create_metadata(&file, pretty.as_bytes())?;
    Ok(format!(
        "Migrated: {} -> {} (plan.md kept as rollback backup)\n",
        legacy.display(),
        file.display()
    ))
}

fn plan_directory(options: &Options<'_>) -> Result<PathBuf, String> {
    let root = crate::plan_root(options)?;
    if !root.exists() {
        return Err(format!("plan not found: {}", root.display()));
    }
    Ok(root)
}

fn seed_metadata(root: &Path, plan: &str) -> Result<(), String> {
    if root.join(METADATA_FILE).exists() || root.join(LEGACY_FILE).exists() {
        return Ok(());
    }
    let stamp = format_metadata_timestamp(Utc::now().timestamp_millis())
        .ok_or_else(|| "invalid current timestamp".to_string())?;
    let files: Map<String, Value> = PLAN_DOCS
        .into_iter()
        .map(|doc| (doc.to_owned(), Value::String(doc.to_owned())))
        .collect();
    let change_log: Map<String, Value> = [(stamp.clone(), Value::String("created".into()))]
        .into_iter()
        .collect();
    let value = serde_json::json!({"title":plan,"created-at":stamp,"updated-at":stamp,"files":files,"change-log":change_log});
    let pretty = json_pretty(&value)?;
    create_metadata(&root.join(METADATA_FILE), pretty.as_bytes())
}

fn create_metadata(path: &Path, bytes: &[u8]) -> Result<(), String> {
    crate::phase::with_file_lock(path, || create_metadata_locked(path, bytes))
}

fn create_metadata_locked(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut temporary = path.as_os_str().to_os_string();
    temporary.push(format!(".{}.tmp", std::process::id()));
    let temporary = PathBuf::from(temporary);
    let result = (|| {
        use std::io::Write;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        fs::hard_link(&temporary, path)?;
        Ok::<_, std::io::Error>(())
    })();
    let _ = fs::remove_file(&temporary);
    match result {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Err(format!(
            "metadata.json already exists, not overwritten: {}",
            path.display()
        )),
        Err(error) => Err(crate::io_error(&error, "write", path)),
    }
}

fn metadata_from_legacy(
    root: &Path,
    content: &str,
    stat: &fs::Metadata,
    plan: &str,
) -> Result<Value, String> {
    let heading = content.lines().find_map(|line| {
        line.strip_prefix('#')
            .map(str::trim)
            .filter(|_| line.starts_with("# "))
    });
    let updated = header_value(content, "Last updated")
        .map(|raw| {
            legacy_epoch(raw).ok_or_else(|| format!("plan.md: invalid Last updated value: {raw}"))
        })
        .transpose()?
        .unwrap_or_else(|| stat.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH));
    let created = header_value(content, "Created")
        .map(|raw| {
            legacy_epoch(raw).ok_or_else(|| format!("plan.md: invalid Created value: {raw}"))
        })
        .transpose()?
        .unwrap_or_else(|| stat.created().unwrap_or(updated).min(updated));
    let updated_stamp = format_metadata_timestamp(
        updated
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64,
    )
    .ok_or("invalid Last updated value")?;
    let created_stamp = format_metadata_timestamp(
        created
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64,
    )
    .ok_or("invalid Created value")?;
    let mut result = serde_json::json!({"title":heading.unwrap_or(plan),"created-at":created_stamp,"updated-at":updated_stamp});
    if let Some(base) = header_value(content, "Base commit") {
        result["base-commit"] = Value::String(base.to_owned());
    }
    result["files"] = files_from_legacy(root, content)?;
    result["change-log"] = changelog_from_legacy(content)?;
    crate::validate::validate_metadata(&result)?;
    Ok(result)
}

fn files_from_legacy(root: &Path, content: &str) -> Result<Value, String> {
    let mut files = Map::new();
    for line in matching_sections(content, "files") {
        let line = line.trim();
        let (key, value) =
            if let Some(rest) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
                if let Some(start) = rest.find("](") {
                    if rest.starts_with('[') {
                        (&rest[1..start], rest[start + 2..].trim_end_matches(')'))
                    } else {
                        continue;
                    }
                } else if let Some((key, value)) = rest.split_once(':') {
                    let key = key.trim().trim_matches('`');
                    let value = value.trim();
                    let quoted = value.starts_with('`') && value.ends_with('`');
                    let value = value.trim_matches('`');
                    if !quoted && (value.contains(char::is_whitespace) || value.contains(':')) {
                        continue;
                    }
                    (key, value)
                } else {
                    continue;
                }
            } else {
                continue;
            };
        if key.is_empty() || value.is_empty() {
            continue;
        }
        if files.get(key).is_some_and(|previous| previous != value) {
            return Err(format!("plan.md Files: duplicate entry \"{key}\""));
        }
        files.insert(key.to_owned(), Value::String(value.to_owned()));
    }
    for doc in PLAN_DOCS {
        if !files.contains_key(doc) && root.join(doc).exists() {
            files.insert(doc.into(), Value::String(doc.into()));
        }
    }
    Ok(Value::Object(files))
}

fn changelog_from_legacy(content: &str) -> Result<Value, String> {
    let mut changes = Map::new();
    let date = regex::Regex::new(r"^\s*[-*]\s+(\d{4}-\d{2}-\d{2}(?:[T ]\d{2}:\d{2}(?::\d{2}(?:\.\d+)?)?(?:Z|[+-]\d{2}:?\d{2})?)?)\s*:\s*(.*)$").unwrap();
    let mut last: Option<String> = None;
    for line in matching_sections(content, "changelog")
        .into_iter()
        .chain(matching_sections(content, "adjustment log"))
    {
        if line.trim().is_empty() {
            continue;
        }
        if let Some(captures) = date.captures(line) {
            let raw = captures.get(1).unwrap().as_str();
            let stamp = format_metadata_timestamp(
                legacy_epoch(raw)
                    .ok_or_else(|| format!("plan.md changelog: invalid date: {raw}"))?
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as i64,
            )
            .ok_or_else(|| format!("plan.md changelog: invalid date: {raw}"))?;
            let desc = captures.get(2).unwrap().as_str().trim();
            if desc.is_empty() {
                return Err(format!("plan.md changelog: empty description for {raw}"));
            }
            let joined = match changes.get(&stamp).and_then(Value::as_str) {
                Some(old) => format!("{old}\n{desc}"),
                None => desc.to_owned(),
            };
            changes.insert(stamp.clone(), Value::String(joined));
            last = Some(stamp);
        } else if let Some(stamp) = &last {
            let old = changes
                .get(stamp)
                .and_then(Value::as_str)
                .unwrap_or_default();
            changes.insert(
                stamp.clone(),
                Value::String(format!("{old}\n{}", line.trim())),
            );
        } else {
            return Err(format!(
                "plan.md changelog: text before first dated entry: {}",
                line.trim()
            ));
        }
    }
    Ok(Value::Object(changes))
}

fn matching_sections<'a>(content: &'a str, wanted: &str) -> Vec<&'a str> {
    let mut matching = false;
    let mut result = Vec::new();
    for line in content.lines() {
        if let Some(title) = line.strip_prefix("## ") {
            matching = title.trim().eq_ignore_ascii_case(wanted);
        } else if line.starts_with('#') {
            matching = false;
        } else if matching {
            result.push(line);
        }
    }
    result
}

fn header_value<'a>(content: &'a str, label: &str) -> Option<&'a str> {
    content
        .lines()
        .find_map(|line| {
            let (key, value) = line.trim().split_once(':')?;
            key.trim()
                .eq_ignore_ascii_case(label)
                .then_some(value.trim())
        })
        .filter(|value| !value.is_empty())
}

fn legacy_epoch(text: &str) -> Option<std::time::SystemTime> {
    let s = text.trim();
    let (base, zone) = if let Some(s) = s.strip_suffix('Z') {
        (s, Some("Z"))
    } else if let Some(index) = s
        .char_indices()
        .skip(10)
        .find_map(|(index, ch)| (ch == '+' || ch == '-').then_some(index))
    {
        (&s[..index], Some(&s[index..]))
    } else {
        (s, None)
    };
    let (date, time) = base.split_once(['T', ' ']).unwrap_or((base, "00:00"));
    let date = NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    let time = NaiveDateTime::parse_from_str(&format!("{date} {time}"), "%Y-%m-%d %H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(&format!("{date} {time}"), "%Y-%m-%d %H:%M"))
        .ok()?;
    let seconds = match zone {
        None | Some("Z") => 0,
        Some(offset) => {
            let (sign, value) = offset.split_at(1);
            let value = value.replace(':', "");
            let hours: i64 = value.get(..2)?.parse().ok()?;
            let minutes: i64 = value.get(2..4)?.parse().ok()?;
            if hours > 23 || minutes > 59 {
                return None;
            }
            (if sign == "+" { 1 } else { -1 }) * (hours * 3600 + minutes * 60)
        }
    };
    let utc = time.and_utc().timestamp().checked_sub(seconds)?;
    Some(
        std::time::UNIX_EPOCH
            + std::time::Duration::from_secs(utc as u64)
            + std::time::Duration::from_nanos(time.nanosecond() as u64),
    )
}

fn format_metadata_timestamp(milliseconds: i64) -> Option<String> {
    let seconds = milliseconds.div_euclid(1000);
    let date = DateTime::<Utc>::from_timestamp(seconds, 0)?;
    Some(format!(
        "{:02}-{:02}-{:04} {:02}:{:02}",
        date.day(),
        date.month(),
        date.year(),
        date.hour(),
        date.minute()
    ))
}

fn json_pretty(value: &Value) -> Result<String, String> {
    serde_json::to_string_pretty(value)
        .map(|text| format!("{text}\n"))
        .map_err(|error| error.to_string())
}

fn config_paths() -> Result<(PathBuf, PathBuf), String> {
    let home = env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .ok_or("cannot determine home directory")?;
    let dir = PathBuf::from(home)
        .join(".config")
        .join("project-plan-manager");
    Ok((dir.clone(), dir.join("config.json")))
}

fn read_config(path: &Path) -> Result<Value, String> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Ok(serde_json::json!({"projects":[]}))
        }
        Err(error) => return Err(crate::io_error(&error, "read", path)),
    };
    let config: Value = serde_json::from_str(&text)
        .map_err(|error| format!("invalid config {}: {error}", path.display()))?;
    if !config.get("projects").is_some_and(Value::is_array) {
        return Err(format!(
            "config projects must be an array: {}",
            path.display()
        ));
    }
    Ok(config)
}

fn write_config(path: &Path, config: &Value) -> Result<(), String> {
    fs::create_dir_all(path.parent().unwrap())
        .map_err(|error| crate::io_error(&error, "mkdir", path.parent().unwrap()))?;
    let text = json_pretty(config)?;
    crate::atomic_write(path, text.as_bytes())
}

fn register(root: &Path) -> Result<(), String> {
    let (_, path) = config_paths()?;
    let mut config = read_config(&path)?;
    let mut projects = config["projects"].as_array().cloned().unwrap_or_default();
    projects.retain(|entry| {
        entry
            .get("path")
            .and_then(Value::as_str)
            .is_some_and(|existing| Path::new(existing) != root)
    });
    projects.push(serde_json::json!({"name":root.file_name().unwrap_or_default().to_string_lossy(),"path":root}));
    projects.sort_by(|a, b| {
        a["name"]
            .as_str()
            .unwrap_or_default()
            .cmp(b["name"].as_str().unwrap_or_default())
            .then_with(|| {
                a["path"]
                    .as_str()
                    .unwrap_or_default()
                    .cmp(b["path"].as_str().unwrap_or_default())
            })
    });
    config["projects"] = Value::Array(projects);
    write_config(&path, &config)
}

fn remove_empty_dir(path: &Path) -> Result<(), String> {
    match fs::read_dir(path) {
        Ok(entries) => {
            if entries.count() == 0 {
                fs::remove_dir(path).map_err(|error| crate::io_error(&error, "rmdir", path))
            } else {
                Ok(())
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(crate::io_error(&error, "scandir", path)),
    }
}
