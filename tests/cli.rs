use serde_json::{json, Value};
use std::{
    env, fs,
    io::{Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);
const PPM: &str = env!("CARGO_BIN_EXE_ppm");

struct Workspace(PathBuf);

impl Workspace {
    fn new() -> Self {
        let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = env::temp_dir().join(format!("ppm-cli-{}-{stamp}-{id}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn project(&self) -> PathBuf {
        let path = self.0.join("project");
        fs::create_dir_all(&path).unwrap();
        path
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn command(args: &[&str], project: &Path, home: &Path) -> Output {
    let mut command = Command::new(PPM);
    command.args(args);
    if args.first() != Some(&"check_dashboard") {
        command.arg("--project").arg(project);
    }
    command
        .env_clear()
        .env("PATH", home.join("no-such-bin-directory"))
        .env("HOME", home)
        .env("TZ", "Pacific/Auckland")
        .current_dir(project)
        .output()
        .unwrap()
}

fn success(args: &[&str], project: &Path, home: &Path) -> String {
    let output = command(args, project, home);
    assert!(
        output.status.success(),
        "ppm {} failed: {}{}",
        args.join(" "),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn failure(args: &[&str], project: &Path, home: &Path, expected: &str) -> String {
    let output = command(args, project, home);
    assert!(
        !output.status.success(),
        "ppm {} unexpectedly succeeded",
        args.join(" ")
    );
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(text.contains(expected), "expected {expected:?} in {text:?}");
    text
}

fn init(project: &Path, home: &Path, plan: &str) {
    success(&["init", "--plan", plan], project, home);
}

fn phase_file(project: &Path, plan: &str, phase: &str) -> PathBuf {
    project
        .join(".ppm")
        .join(plan)
        .join("tasks")
        .join(format!("{phase}.json"))
}

fn task(id: &str, extra: Value) -> Value {
    let mut value = json!({"id": id, "title": id, "detail": "d", "status": "todo", "progress": ""});
    if let (Some(base), Some(add)) = (value.as_object_mut(), extra.as_object()) {
        for (key, item) in add {
            base.insert(key.clone(), item.clone());
        }
    }
    value
}

fn write_phase(project: &Path, plan: &str, phase: &str, tasks: Vec<Value>) {
    let path = phase_file(project, plan, phase);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        path,
        serde_json::to_vec(&json!({"phase": phase, "title": phase, "tasks": tasks})).unwrap(),
    )
    .unwrap();
}

fn tasks(project: &Path, plan: &str, phase: &str) -> Vec<Value> {
    serde_json::from_slice::<Value>(&fs::read(phase_file(project, plan, phase)).unwrap()).unwrap()
        ["tasks"]
        .as_array()
        .unwrap()
        .clone()
}

fn utc_second() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn assert_utc_second(value: &Value, before: &str, after: &str) {
    let timestamp = value.as_str().expect("timestamp string");
    assert_eq!(timestamp.len(), 20, "{timestamp}");
    assert!(timestamp.ends_with('Z'), "{timestamp}");
    chrono::DateTime::parse_from_rfc3339(timestamp).expect("RFC3339 timestamp");
    assert!(
        timestamp >= before && timestamp <= after,
        "{timestamp} not in [{before}, {after}]"
    );
}

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn metadata_minute(phase: &Value) -> String {
    chrono::DateTime::parse_from_rfc3339(phase["updated_at"].as_str().unwrap())
        .unwrap()
        .format("%d-%m-%Y %H:%M")
        .to_string()
}

#[test]
fn init_metadata_and_metadata_migration_are_isolated_and_idempotent() {
    let temp = Workspace::new();
    let project = temp.project();
    init(&project, &temp.0, "demo");
    let plan_dir = project.join(".ppm/demo");
    let metadata: Value =
        serde_json::from_str(&success(&["metadata", "--plan", "demo"], &project, &temp.0)).unwrap();
    assert_eq!(metadata["title"], "demo");
    let created = metadata["created-at"].as_str().unwrap();
    assert!(
        created.len() == 16
            && created.chars().nth(2) == Some('-')
            && created.chars().nth(5) == Some('-')
    );
    assert_eq!(metadata["updated-at"], created);
    assert_eq!(metadata["files"]["plan.objective.md"], "plan.objective.md");
    assert!(!plan_dir.join("plan.md").exists());

    let legacy = project.join(".ppm/legacy/plan.md");
    fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    let source = "# Legacy title\n\nCreated: 2025-12-31\nLast updated: 2026-01-02T18:07:30Z\nBase commit: abc123\n\n## Files\n- [notes.md](notes/notes.md)\n- [objective.md](plan.objective.md)\n- design.md: `docs/Design Notes.md`\n- build: Dockerfile\n- plan.risk.md: prose, not a path\n\n## Changelog\n- 2025-12-31: created\n- 2026-01-02T18:07:30Z: first\n- 2026-01-02T18:07:59Z: second\n";
    fs::write(&legacy, source).unwrap();
    init(&project, &temp.0, "legacy");
    failure(
        &["metadata", "--plan", "legacy"],
        &project,
        &temp.0,
        "migrate_metadata",
    );
    success(
        &["migrate_metadata", "--plan", "legacy", "--dry-run"],
        &project,
        &temp.0,
    );
    let json_file = project.join(".ppm/legacy/metadata.json");
    assert!(!json_file.exists());
    success(&["migrate_metadata", "--plan", "legacy"], &project, &temp.0);
    let before = fs::read(&json_file).unwrap();
    let migrated: Value = serde_json::from_slice(&before).unwrap();
    assert_eq!(migrated["title"], "Legacy title");
    assert_eq!(migrated["created-at"], "31-12-2025 00:00");
    assert_eq!(migrated["updated-at"], "02-01-2026 18:07");
    assert_eq!(migrated["base-commit"], "abc123");
    assert_eq!(migrated["files"]["notes.md"], "notes/notes.md");
    assert_eq!(migrated["files"]["design.md"], "docs/Design Notes.md");
    assert_eq!(migrated["files"]["build"], "Dockerfile");
    assert!(migrated["files"].get("plan.risk.md").is_none());
    assert_eq!(migrated["change-log"]["02-01-2026 18:07"], "first\nsecond");
    success(&["migrate_metadata", "--plan", "legacy"], &project, &temp.0);
    assert_eq!(fs::read(&json_file).unwrap(), before);
    assert_eq!(fs::read(&legacy).unwrap(), source.as_bytes());
}

#[test]
fn migrates_legacy_plan_directories_and_cleans_stale_roots() {
    let temp = Workspace::new();
    let project = temp.project();
    let source = project.join("docs/plans/legacy");
    let destination = project.join(".ppm/legacy");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("plan.md"), "# Legacy plan\n").unwrap();
    success(&["migrate", "--dry-run"], &project, &temp.0);
    assert!(source.exists() && !destination.exists());
    success(&["migrate"], &project, &temp.0);
    assert!(!source.exists());
    assert_eq!(
        fs::read_to_string(destination.join("plan.md")).unwrap(),
        "# Legacy plan\n"
    );

    let config_path = temp.0.join(".config/project-plan-manager/config.json");
    let mut config: Value = serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
    config["projects"]
        .as_array_mut()
        .unwrap()
        .push(json!({"path": temp.0.join("missing")}));
    let before = serde_json::to_vec(&config).unwrap();
    fs::write(&config_path, &before).unwrap();
    let clean = |dry_run| {
        let mut cmd = Command::new(PPM);
        cmd.arg("clean_roots").env_clear().env("HOME", &temp.0);
        if dry_run {
            cmd.arg("--dry-run");
        }
        let output = cmd.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    assert!(clean(true).contains("Invalid: 1; active: 1"));
    assert_eq!(fs::read(&config_path).unwrap(), before);
    assert!(clean(false).contains("Cleaned: 1; active: 1"));
    let after: Value = serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
    assert_eq!(after["projects"].as_array().unwrap().len(), 1);
}

#[test]
fn task_patch_guards_dependencies_and_progress_are_preserved() {
    let temp = Workspace::new();
    let project = temp.project();
    init(&project, &temp.0, "demo");
    success(
        &[
            "task_upsert",
            "--plan",
            "demo",
            "--phase",
            "phase_0",
            "--title",
            "Zero",
            "--task",
            r#"[{"id":"A","title":"A","agent":"implement","files":["a.rs"],"details":{"goal":"g","steps":["s"],"verify":"v"}},{"id":"B","title":"B","agent":"implement","pre_request":["A"],"details":{"goal":"b","steps":["s"],"verify":"v"}}]"#,
        ],
        &project,
        &temp.0,
    );
    success(
        &[
            "task_upsert",
            "--plan",
            "demo",
            "--phase",
            "phase_0",
            "--task",
            r#"{"id":"B","title":"B2","details":{"steps":["patched"]}}"#,
        ],
        &project,
        &temp.0,
    );
    failure(
        &[
            "task_upsert",
            "--plan",
            "demo",
            "--phase",
            "phase__bad",
            "--task",
            r#"{"id":"A","title":"bad"}"#,
        ],
        &project,
        &temp.0,
        "invalid phase name",
    );
    assert!(!phase_file(&project, "demo", "phase__bad").exists());
    let patched = tasks(&project, "demo", "phase_0");
    assert_eq!(patched[1]["title"], "B2");
    assert_eq!(patched[1]["details"]["goal"], "b");
    assert_eq!(patched[1]["details"]["steps"], json!(["patched"]));
    failure(
        &[
            "task_completed",
            "--plan",
            "demo",
            "--phase",
            "phase_0",
            "--task-id",
            "A",
        ],
        &project,
        &temp.0,
        "invalid transition",
    );
    failure(
        &[
            "task_in_progress",
            "--plan",
            "demo",
            "--phase",
            "phase_0",
            "--task-id",
            "B",
        ],
        &project,
        &temp.0,
        "blocked by unmet pre_request: A",
    );
    failure(
        &[
            "task_upsert",
            "--plan",
            "demo",
            "--phase",
            "phase_0",
            "--task",
            r#"{"id":"B","title":"changed","status":"completed"}"#,
        ],
        &project,
        &temp.0,
        "status is set only by",
    );
    failure(
        &[
            "task_remove",
            "--plan",
            "demo",
            "--phase",
            "phase_0",
            "--task-id",
            "A",
        ],
        &project,
        &temp.0,
        "is in pre_request of: B",
    );
    assert_eq!(
        success(
            &[
                "task_in_progress",
                "--plan",
                "demo",
                "--phase",
                "phase_0",
                "--task-id",
                "A"
            ],
            &project,
            &temp.0
        ),
        "A: todo -> in_progress.\n"
    );
    success(
        &[
            "task_write_progress",
            "--plan",
            "demo",
            "--phase",
            "phase_0",
            "--task-id",
            "B",
            "--progress-text",
            "first",
        ],
        &project,
        &temp.0,
    );
    let appended = tasks(&project, "demo", "phase_0");
    assert_eq!(appended[1]["progress"][0]["detail"], "first");
    success(
        &[
            "task_write_progress",
            "--plan",
            "demo",
            "--phase",
            "phase_0",
            "--task-id",
            "B",
            "--progress-text",
            "replacement",
            "--replace",
        ],
        &project,
        &temp.0,
    );
    let replaced = tasks(&project, "demo", "phase_0");
    assert_eq!(replaced[1]["progress"].as_array().unwrap().len(), 1);
    assert_eq!(replaced[1]["progress"][0]["detail"], "replacement");
}

#[test]
fn progress_limit_applies_only_to_new_entries() {
    let temp = Workspace::new();
    let project = temp.project();
    init(&project, &temp.0, "demo");
    let legacy = "old evidence ".repeat(40);
    let entry = json!({"time": "2000-01-01T00:00:00Z", "detail": legacy});
    let mut task = json!({"id": "A", "title": "A", "status": "todo"});
    task["progress"] = json!([entry]);
    write_phase(&project, "demo", "phase_0", vec![task]);

    let at_limit = "é".repeat(400);
    let padded = format!("  {at_limit}\n");
    let mut args = vec![
        "task_write_progress",
        "--plan",
        "demo",
        "--phase",
        "phase_0",
        "--task-id",
        "A",
        "--progress-text",
        &padded,
    ];
    success(&args, &project, &temp.0);
    let rows = tasks(&project, "demo", "phase_0");
    assert_eq!(rows[0]["progress"][0], entry);
    assert_eq!(rows[0]["progress"][1]["detail"], at_limit);

    let path = phase_file(&project, "demo", "phase_0");
    let snapshot = fs::read(&path).unwrap();
    let over_limit = format!("{at_limit}é");
    *args.last_mut().unwrap() = &over_limit;
    for replace in [false, true] {
        if replace {
            args.push("--replace");
        }
        failure(
            &args,
            &project,
            &temp.0,
            "got 401 characters; maximum is 400",
        );
        assert_eq!(fs::read(&path).unwrap(), snapshot);
    }
}

#[test]
fn task_steps_can_be_empty_or_omitted_in_strict_plans() {
    let temp = Workspace::new();
    let project = temp.project();
    init(&project, &temp.0, "demo");
    for file in [
        "plan.objective.md",
        "plan.constraint_invariant.md",
        "plan.approach.md",
        "plan.risk.md",
    ] {
        fs::write(project.join(".ppm/demo").join(file), "# Phase phase_0\n").unwrap();
    }
    for raw in [
        r#"{"id":"A","title":"A","agent":"verify","details":{"goal":"Check","verify":"true. Expect exit 0."}}"#,
        r#"{"id":"A","details":{"steps":[]}}"#,
    ] {
        let output = success(
            &[
                "task_upsert",
                "--plan",
                "demo",
                "--phase",
                "phase_0",
                "--task",
                raw,
            ],
            &project,
            &temp.0,
        );
        assert!(!output.contains("warning:"), "{output}");
        assert_eq!(
            tasks(&project, "demo", "phase_0")[0]["details"]["steps"],
            json!([])
        );
        success(
            &["plan_validate", "--plan", "demo", "--strict"],
            &project,
            &temp.0,
        );
    }
}

#[test]
fn successful_task_mutations_stamp_phase_and_touched_task_timestamps() {
    let temp = Workspace::new();
    let project = temp.project();
    init(&project, &temp.0, "demo");
    let metadata = project.join(".ppm/demo/metadata.json");
    let path = phase_file(&project, "demo", "phase_0");
    let mut expected = read_json(&metadata);
    let stamp = "2000-01-01T00:00:00Z";
    let batch =
        r#"[{"id":"A","title":"A","updated_at":"2000-01-01T00:00:00Z"},{"id":"B","title":"B"}]"#;
    let cases: &[(&str, &[&str], &[&str])] = &[
        (
            "task_upsert",
            &["--title", "Zero", "--task", batch],
            &["A", "B"],
        ),
        (
            "task_upsert",
            &["--title", "Renamed", "--task", r#"{"id":"A","title":"A2"}"#],
            &["A"],
        ),
        ("task_in_progress", &["--task-id", "A"], &["A"]),
        (
            "task_write_progress",
            &["--task-id", "A", "--progress-text", "worked"],
            &["A"],
        ),
        ("task_completed", &["--task-id", "A"], &["A"]),
        ("task_reset", &["--task-id", "A"], &["A"]),
        ("task_fail", &["--task-id", "A"], &["A"]),
        ("task_remove", &["--task-id", "B"], &[]),
    ];
    for &(op, options, touched) in cases {
        if path.exists() {
            let mut phase = read_json(&path);
            phase["updated_at"] = json!(stamp);
            for task in phase["tasks"].as_array_mut().unwrap() {
                task["updated_at"] = json!(stamp);
            }
            fs::write(&path, serde_json::to_vec(&phase).unwrap()).unwrap();
        }
        expected["updated-at"] = json!("01-01-2000 00:00");
        fs::write(&metadata, serde_json::to_vec(&expected).unwrap()).unwrap();
        let mut args = vec![op, "--plan", "demo", "--phase", "phase_0"];
        args.extend_from_slice(options);
        let before = utc_second();
        success(&args, &project, &temp.0);
        let after = utc_second();
        let phase = read_json(&path);
        assert_utc_second(&phase["updated_at"], &before, &after);
        let tasks = phase["tasks"].as_array().unwrap();
        assert_eq!(tasks.len(), if op == "task_remove" { 1 } else { 2 });
        for task in tasks {
            let id = task["id"].as_str().unwrap();
            let timestamp = if touched.contains(&id) {
                &phase["updated_at"]
            } else {
                &json!(stamp)
            };
            assert_eq!(&task["updated_at"], timestamp, "{op} {id}");
        }
        expected["updated-at"] = json!(metadata_minute(&phase));
        assert_eq!(read_json(&metadata), expected, "{op}");
    }
    assert_eq!(read_json(&path)["title"], "Renamed");
    assert_eq!(read_json(&path)["tasks"][0]["id"], "A");

    let snapshot = (fs::read(&path).unwrap(), fs::read(&metadata).unwrap());
    success(
        &["task_list", "--plan", "demo", "--phase", "phase_0"],
        &project,
        &temp.0,
    );
    failure(
        &[
            "task_upsert",
            "--plan",
            "demo",
            "--phase",
            "phase_0",
            "--task",
            r#"{"id":"A","title":null}"#,
        ],
        &project,
        &temp.0,
        "title",
    );
    assert_eq!(
        (fs::read(&path).unwrap(), fs::read(&metadata).unwrap()),
        snapshot
    );
}

#[test]
fn task_mutation_keeps_legacy_plan_without_metadata() {
    let temp = Workspace::new();
    let project = temp.project();
    let legacy_phase = phase_file(&project, "legacy", "phase_0");
    fs::create_dir_all(legacy_phase.parent().unwrap()).unwrap();
    write_phase(&project, "legacy", "phase_0", vec![task("A", json!({}))]);
    let before = utc_second();
    success(
        &[
            "task_write_progress",
            "--plan",
            "legacy",
            "--phase",
            "phase_0",
            "--task-id",
            "A",
            "--progress-text",
            "worked",
        ],
        &project,
        &temp.0,
    );
    let after = utc_second();
    let phase_data: Value = serde_json::from_slice(&fs::read(&legacy_phase).unwrap()).unwrap();
    assert_utc_second(&phase_data["updated_at"], &before, &after);
    assert_utc_second(&phase_data["tasks"][0]["updated_at"], &before, &after);
    assert_eq!(
        phase_data["tasks"][0]["updated_at"],
        phase_data["updated_at"]
    );
    assert!(!project.join(".ppm/legacy/metadata.json").exists());
}

#[test]
fn validation_catches_cycles_unknown_ids_warnings_and_file_conflicts() {
    let temp = Workspace::new();
    let project = temp.project();
    init(&project, &temp.0, "demo");
    for file in [
        "plan.objective.md",
        "plan.constraint_invariant.md",
        "plan.approach.md",
        "plan.risk.md",
    ] {
        fs::write(
            project.join(".ppm/demo").join(file),
            "# Plan\nphase_0 phase_1\n",
        )
        .unwrap();
    }
    write_phase(
        &project,
        "demo",
        "phase_0",
        vec![
            task("A", json!({"pre_request": ["B"]})),
            task("B", json!({"pre_request": ["A"]})),
        ],
    );
    failure(
        &["plan_validate", "--plan", "demo"],
        &project,
        &temp.0,
        "cycle detected",
    );
    write_phase(
        &project,
        "demo",
        "phase_0",
        vec![task("A", json!({"pre_request": ["missing"]}))],
    );
    failure(
        &["plan_validate", "--plan", "demo"],
        &project,
        &temp.0,
        "unknown task id",
    );
    write_phase(
        &project,
        "demo",
        "phase_0",
        vec![task("A", json!({"files": ["/absolute.rs"]}))],
    );
    failure(
        &["plan_validate", "--plan", "demo"],
        &project,
        &temp.0,
        "must be repo-relative",
    );
    write_phase(
        &project,
        "demo",
        "phase_0",
        vec![task("A", json!({"agent": "wizard"}))],
    );
    failure(
        &["plan_validate", "--plan", "demo"],
        &project,
        &temp.0,
        "agent must be one of",
    );
    write_phase(
        &project,
        "demo",
        "phase_0",
        vec![
            task("A", json!({"files": ["src/shared.rs"]})),
            task("B", json!({"files": ["src/**"]})),
        ],
    );
    failure(
        &["plan_validate", "--plan", "demo"],
        &project,
        &temp.0,
        "can run concurrently but share files",
    );
    failure(
        &["plan_validate", "--plan", "demo", "--strict"],
        &project,
        &temp.0,
        "Plan invalid",
    );
    failure(
        &["plan_status", "--plan", "../demo"],
        &project,
        &temp.0,
        "invalid plan name",
    );
    failure(
        &["plan_status", "--plan", "missing"],
        &project,
        &temp.0,
        "plan not found",
    );
    failure(
        &["plan_status", "--plan", "demo", "--plan", "demo"],
        &project,
        &temp.0,
        "duplicate option: --plan",
    );
}

#[test]
fn migration_format_dry_run_backup_and_repeat_are_safe() {
    let temp = Workspace::new();
    let project = temp.project();
    init(&project, &temp.0, "demo");
    write_phase(
        &project,
        "demo",
        "phase_1",
        vec![task(
            "D",
            json!({"status": "start", "detail": "Goal: g\nSteps:\n1. s\nVerify: v", "progress": "[2026-01-01T00:00:00Z] did", "fail_desc": "boom"}),
        )],
    );
    let path = phase_file(&project, "demo", "phase_1");
    let original = fs::read(&path).unwrap();
    let metadata_path = project.join(".ppm/demo/metadata.json");
    let mut expected_metadata = read_json(&metadata_path);
    expected_metadata["updated-at"] = json!("01-01-2000 00:00");
    let metadata_before = serde_json::to_vec(&expected_metadata).unwrap();
    fs::write(&metadata_path, &metadata_before).unwrap();
    let dry = success(
        &["migrate_format", "--plan", "demo", "--dry-run"],
        &project,
        &temp.0,
    );
    assert!(
        dry.contains("Would migrate 1 phase file(s), 1 task(s)"),
        "{dry}"
    );
    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(fs::read(&metadata_path).unwrap(), metadata_before);
    let before = utc_second();
    let output = success(&["migrate_format", "--plan", "demo"], &project, &temp.0);
    let after = utc_second();
    assert!(
        output.contains("Migrated 1 phase file(s), 1 task(s)"),
        "{output}"
    );
    let backup = output
        .split_once("Backup: ")
        .and_then(|(_, rest)| rest.lines().next())
        .unwrap();
    assert_eq!(
        fs::read(Path::new(backup).join("phase_1.json")).unwrap(),
        original
    );
    let migrated = tasks(&project, "demo", "phase_1");
    let migrated_phase = read_json(&path);
    assert_utc_second(&migrated_phase["updated_at"], &before, &after);
    assert_eq!(migrated[0]["updated_at"], migrated_phase["updated_at"]);
    expected_metadata["updated-at"] = json!(metadata_minute(&migrated_phase));
    assert_eq!(read_json(&metadata_path), expected_metadata);
    assert_eq!(migrated[0]["status"], "todo");
    assert_eq!(migrated[0]["details"]["goal"], "g");
    assert_eq!(migrated[0]["progress"][0]["detail"], "did");
    assert_eq!(
        migrated[0]["progress"][1]["detail"],
        "[legacy fail_desc] boom"
    );
    assert!(migrated[0].get("detail").is_none());
    assert!(
        success(&["migrate_format", "--plan", "demo"], &project, &temp.0)
            .contains("Migrated 0 phase file(s), 0 task(s)")
    );
}

#[test]
fn parallel_progress_appends_do_not_lose_updates() {
    let temp = Workspace::new();
    let project = temp.project();
    init(&project, &temp.0, "demo");
    let ids: Vec<String> = (0..10).map(|i| format!("T{i}")).collect();
    write_phase(
        &project,
        "demo",
        "phase_0",
        ids.iter().map(|id| task(id, json!({}))).collect(),
    );
    let mut children = Vec::new();
    for id in &ids {
        children.push(
            Command::new(PPM)
                .args([
                    "task_write_progress",
                    "--plan",
                    "demo",
                    "--phase",
                    "phase_0",
                    "--task-id",
                    id,
                    "--progress-text",
                ])
                .arg(format!("done {id}"))
                .arg("--project")
                .arg(&project)
                .env_clear()
                .env("PATH", temp.0.join("missing-bin"))
                .env("HOME", &temp.0)
                .current_dir(&project)
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
    }
    for child in children {
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let saved = tasks(&project, "demo", "phase_0");
    for item in saved {
        assert_eq!(
            item["progress"][0]["detail"],
            format!("done {}", item["id"].as_str().unwrap())
        );
    }
    assert!(!project.join(".ppm/demo/tasks/phase_0.json.lock").exists());
}

fn request(port: u16, host: &str, path: &str) -> std::io::Result<(u16, String)> {
    http_request(port, host, path, "GET", "")
}

fn http_request(
    port: u16,
    host: &str,
    path: &str,
    method: &str,
    headers: &str,
) -> std::io::Result<(u16, String)> {
    let mut stream = TcpStream::connect(("127.0.0.1", port))?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    write!(
        stream,
        "{method} {path} HTTP/1.0\r\nHost: {host}\r\nConnection: close\r\n{headers}\r\n"
    )?;
    let mut response = String::new();
    stream.read_to_string(&mut response)?;
    let status = response
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap();
    let body = response
        .split_once("\r\n\r\n")
        .map(|(_, body)| body)
        .unwrap_or("")
        .to_owned();
    Ok((status, body))
}

fn available_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn wait_request(port: u16, host: &str, path: &str) -> (u16, String) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if let Ok(response) = request(port, host, path) {
            return response;
        }
        assert!(
            Instant::now() < deadline,
            "dashboard did not accept requests"
        );
        thread::sleep(Duration::from_millis(30));
    }
}

#[test]
fn dashboard_serves_plan_data_assets_and_enforces_host_and_port_guards() {
    let temp = Workspace::new();
    let project = temp.project();
    init(&project, &temp.0, "demo");
    for file in [
        "plan.objective.md",
        "plan.constraint_invariant.md",
        "plan.approach.md",
        "plan.risk.md",
    ] {
        fs::write(project.join(".ppm/demo").join(file), "# Plan\nphase_0\n").unwrap();
    }
    write_phase(&project, "demo", "phase_0", vec![task("A", json!({}))]);
    let port = available_port();
    let port_arg = port.to_string();
    let check = ["check_dashboard", "--port", &port_arg];
    let offline = command(&check, &project, &temp.0);
    assert_eq!(offline.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&offline.stdout).contains("Dashboard not running"));
    let child: Child = Command::new(PPM)
        .args(["dashboard_serve", "--project"])
        .arg(&project)
        .args(["--port", &port.to_string()])
        .env_clear()
        .env("PATH", temp.0.join("missing-bin"))
        .env("HOME", &temp.0)
        .current_dir(&project)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut child = child;
    let outcome = std::panic::catch_unwind(|| {
        let (status, body) = wait_request(port, &format!("127.0.0.1:{port}"), "/api/tasks");
        assert_eq!(status, 200);
        assert!(success(&check, &project, &temp.0).contains("Dashboard running"));
        let data: Value = serde_json::from_str(&body).unwrap();
        let plan = &data["projects"][0]["plans"][0];
        assert_eq!(plan["name"], "demo");
        assert!(plan["phases"][0]["errors"].is_array());
        assert!(plan["phases"][0]["warnings"].is_array());
        assert!(plan["phases"][0]["wave"]["A"].is_number());
        assert!(plan["phases"][0]["criticalPath"].is_array());
        let host = format!("127.0.0.1:{port}");
        let path = project
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .bytes()
            .map(|byte| format!("%{byte:02X}"))
            .collect::<String>();
        let migrate = format!("/api/migrate_format?project={path}&plan=demo");
        let post = |path, headers| http_request(port, &host, path, "POST", headers).unwrap().0;
        assert_eq!(post(&migrate, ""), 403);
        assert_eq!(
            post(
                &migrate,
                "X-PPM-Action: 1\r\nSec-Fetch-Site: cross-site\r\n"
            ),
            403
        );
        assert_eq!(
            post(
                "/api/migrate_format?project=not-served&plan=demo",
                "X-PPM-Action: 1\r\n"
            ),
            404
        );
        assert_eq!(post(&migrate, "X-PPM-Action: 1\r\n"), 200);
        assert_eq!(
            request(port, &format!("evil.example:{port}"), "/api/tasks")
                .unwrap()
                .0,
            403
        );
        assert_eq!(
            request(port, &format!("127.0.0.1:{port}"), "/metadata.js")
                .unwrap()
                .0,
            200
        );
        assert_eq!(
            request(port, &format!("127.0.0.1:{port}"), "/ppm-data.js")
                .unwrap()
                .0,
            200
        );

        let second = Command::new(PPM)
            .args(["dashboard_serve", "--project"])
            .arg(&project)
            .args(["--port", &port.to_string()])
            .env_clear()
            .env("PATH", temp.0.join("missing-bin"))
            .env("HOME", &temp.0)
            .current_dir(&project)
            .output()
            .unwrap();
        assert!(!second.status.success());
        assert!(String::from_utf8_lossy(&second.stderr).contains("already in use"));
    });
    let _ = child.kill();
    let _ = child.wait();
    outcome.unwrap();
}
