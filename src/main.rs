mod cli;
mod dashboard;
mod graph;
mod phase;
mod setup;
mod task;
mod validate;

use serde_json::Value;
use std::{
    cmp::Ordering,
    env, fs,
    io::{self, ErrorKind, Write},
    path::{Component, Path, PathBuf},
    process::ExitCode,
};

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    match run(&args) {
        Ok((output, code)) => {
            print!("{output}");
            ExitCode::from(code)
        }
        Err(error) => {
            eprintln!("Error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[String]) -> Result<(String, u8), String> {
    if matches!(args, [arg] if arg == "--help" || arg == "-h") {
        return Ok((format!("{}\n", cli::usage()), 0));
    }
    let (op, options) = cli::parse(args)?;
    match op {
        "plan_status" | "plan_validate" | "plan_waves" => return plan_command(op, &options),
        "migrate_format" => phase::migrate_format(&options),
        "init" | "plan_init" | "migrate" | "clean_roots" | "metadata" | "migrate_metadata" => {
            setup::run(op, &options)
        }
        "dashboard_serve" | "check_dashboard" => return dashboard::run(op, &options),
        _ if op.starts_with("task_") => task::run(op, &options),
        _ => Err(format!("operation not implemented: {op}")),
    }
    .map(|output| (output, 0))
}

fn plan_root(options: &cli::Options<'_>) -> Result<PathBuf, String> {
    let plan = options.get("plan");
    if !safe_name(plan, b"._-") {
        return Err(format!("invalid plan name: {plan}"));
    }
    Ok(project_root(options.get("project"))?
        .join(".ppm")
        .join(plan))
}

fn plan_command(op: &str, options: &cli::Options<'_>) -> Result<(String, u8), String> {
    let root = plan_root(options)?;
    if !root.exists() {
        return Err(format!("plan not found: {}", root.display()));
    }
    let names = phase_names(&root)?;
    if op == "plan_validate" {
        return Ok(validate::run(
            &root,
            &names,
            options.get("plan"),
            options.has("strict"),
        ));
    }
    if names.is_empty() {
        return Ok(("No phases.\n".into(), 0));
    }
    let phases = names
        .iter()
        .map(|name| phase::read(&root, name))
        .collect::<Result<Vec<_>, _>>()?;
    let output = if op == "plan_status" {
        graph::status(&names, &phases)
    } else {
        graph::waves(&names, &phases)
    };
    Ok((output, 0))
}

fn safe_name(name: &str, punctuation: &[u8]) -> bool {
    let mut bytes = name.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_alphanumeric())
        && bytes.all(|b| b.is_ascii_alphanumeric() || punctuation.contains(&b))
}

fn project_root(project: &str) -> Result<PathBuf, String> {
    // Node resolves `..` lexically before accessing the filesystem.
    let absolute = std::path::absolute(if project.is_empty() { "." } else { project })
        .map_err(|error| error.to_string())?;
    let mut normalized = PathBuf::new();
    for part in absolute.components() {
        match part {
            Component::ParentDir => {
                normalized.pop();
            }
            Component::CurDir => {}
            _ => normalized.push(part),
        }
    }
    let stat = fs::metadata(&normalized).map_err(|error| {
        if error.kind() == ErrorKind::NotFound {
            format!("project directory not found: {}", normalized.display())
        } else {
            io_error(&error, "stat", &normalized)
        }
    })?;
    if !stat.is_dir() {
        return Err(format!(
            "project path is not a directory: {}",
            normalized.display()
        ));
    }
    #[cfg(windows)]
    let canonical = fs::canonicalize(&normalized).map(|path| {
        // Drop the ordinary verbatim prefix for user-facing paths, as Node's realpath does.
        let text = path.to_string_lossy();
        if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
            PathBuf::from(format!(r"\\{unc}"))
        } else if let Some(disk) = text.strip_prefix(r"\\?\") {
            PathBuf::from(disk)
        } else {
            path
        }
    });
    #[cfg(not(windows))]
    let canonical = fs::canonicalize(&normalized);
    canonical.map_err(|error| io_error(&error, "realpath", &normalized))
}

fn timestamp() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn stage_write(path: &Path, bytes: &[u8]) -> Result<tempfile::NamedTempFile, String> {
    let result = (|| {
        let mut temporary =
            tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
        temporary.write_all(bytes)?;
        Ok(temporary)
    })();
    result.map_err(|error| io_error(&error, "write", path))
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    stage_write(path, bytes)?
        .persist(path)
        .map_err(|error| io_error(&error.error, "write", path))?;
    Ok(())
}

fn phase_names(root: &Path) -> Result<Vec<String>, String> {
    let dir = root.join("tasks");
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(io_error(&error, "scandir", &dir)),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| io_error(&error, "scandir", &dir))?;
        let name = entry.file_name();
        let Some(stem) = name.to_str().and_then(|name| name.strip_suffix(".json")) else {
            continue;
        };
        if stem
            .strip_prefix("phase_")
            .is_some_and(|name| safe_name(name, b"_-"))
            && entry
                .file_type()
                .map_err(|error| io_error(&error, "lstat", &entry.path()))?
                .is_file()
        {
            names.push(stem.to_owned());
        }
    }
    names.sort_by(|a, b| {
        phase_number(a)
            .partial_cmp(&phase_number(b))
            .unwrap_or(Ordering::Equal)
            .then_with(|| compare_ascii_names(a, b))
    });
    Ok(names)
}

fn phase_number(name: &str) -> f64 {
    let suffix = &name["phase_".len()..];
    if suffix.bytes().all(|b| b.is_ascii_digit()) {
        return suffix.parse().unwrap_or(f64::INFINITY);
    }
    9_007_199_254_740_991.0 // JS Number.MAX_SAFE_INTEGER for non-numeric phases
}

fn compare_ascii_names(a: &str, b: &str) -> Ordering {
    // ponytail: match default en-US collation for phase names' restricted ASCII alphabet;
    // use a locale-aware collator if localized ordering becomes part of the contract.
    let primary = |b: u8| match b {
        b'_' => 0,
        b'-' => 1,
        b'.' => 2,
        _ => b.to_ascii_lowercase(),
    };
    a.bytes()
        .map(primary)
        .cmp(b.bytes().map(primary))
        .then_with(|| {
            a.bytes()
                .map(|b| b.is_ascii_uppercase())
                .cmp(b.bytes().map(|b| b.is_ascii_uppercase()))
        })
}

fn io_error(error: &io::Error, action: &str, path: &Path) -> String {
    let (code, message) = match error.kind() {
        ErrorKind::NotFound => ("ENOENT", "no such file or directory"),
        ErrorKind::PermissionDenied => ("EACCES", "permission denied"),
        ErrorKind::NotADirectory => ("ENOTDIR", "not a directory"),
        ErrorKind::IsADirectory => ("EISDIR", "illegal operation on a directory"),
        _ => return format!("{error}, {action} '{}'", path.display()),
    };
    format!("{code}: {message}, {action} '{}'", path.display())
}

fn js_trim(text: &str) -> &str {
    text.trim_matches(|ch| matches!(ch, '\u{0009}'..='\u{000D}' | ' ' | '\u{00A0}' | '\u{1680}' | '\u{2000}'..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}'))
}

fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::String(value) => !value.is_empty(),
        Value::Number(value) => value.as_f64().is_some_and(|value| value != 0.0),
        Value::Array(_) | Value::Object(_) => true,
    }
}

fn js_string(value: &Value) -> String {
    match value {
        Value::String(value) => value.clone(),
        Value::Object(_) => "[object Object]".into(),
        Value::Array(items) => items
            .iter()
            .map(|v| {
                if v.is_null() {
                    String::new()
                } else {
                    js_string(v)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Number(number) => number.as_f64().map_or_else(
            || number.to_string(),
            |n| {
                if n == 0.0 {
                    "0".into()
                } else if n.abs() < 1e-6 {
                    format!("{n:e}")
                } else if n.abs() >= 1e21 {
                    format!("{n:e}").replace('e', "e+")
                } else {
                    n.to_string()
                }
            },
        ),
        _ => value.to_string(),
    }
}
