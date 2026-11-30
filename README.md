# Pi Plan Manager

Agent Skill and native Rust CLI (`ppm`) for planning, executing, and auditing multi-phase project plans with AI coding agents, designed for orchestrators that dispatch work to parallel sub agents.

Works with pi (native tool + pi-web panel), OpenCode, Claude Code, Codex, and any Agent Skills-compatible client.

![Dashboard](assets/Example.png)

## Features

- **Structured plans**: small plan files under `<project>/.ppm/<plan>/` (`metadata.json` with title, dates, file index, and change-log; `plan.objective.md`, `plan.constraint_invariant.md`, `plan.approach.md`, `plan.risk.md`) so agents read only what they need, plus one JSON file per phase.
- **Parallel-aware scheduling**: phases are sync barriers; tasks inside a phase run in waves driven by `pre_request` dependencies.
- **File ownership**: each task declares the files it may modify. `plan_validate` rejects plans where concurrent tasks own the same file.
- **Sub-agent role hints**: `agent: explore | implement | review | verify` lets the orchestrator pick the right worker.
- **Plan linting**: detects cycles, serial phases, missing ownership, incomplete task context, and missing integration tasks.
- **Wave view**: `plan_waves` prints the parallel schedule, critical path, and average parallelism.
- **Safe execution**: status transition guards, phase-order enforcement, lock-protected writes for parallel workers, append-only progress log.
- **Plan adjustment**: restructure the unfinished part of an older or partially executed plan to current rules; completed work stays frozen and a backup plus adjustment log are kept.
- **Token-efficient output**: one line per item, empty fields omitted, status commands report what got unblocked.
- **Local dashboard**: responsive UI with waves, agent badges, validation errors and warnings, and copy-ready Execute/Audit prompts. Bound to `127.0.0.1` only.

## Requirements

- Stable Rust and Cargo to build or install from source. The installed `ppm` binary does not need Rust, Node.js, or npm to run.
- An Agent Skills-compatible client if you want to use the skill.

## Installation

### pi (native tool)

From a local checkout:

```bash
cargo install --locked --path .
pi install .
```

Pi registers the TypeScript `ppm` tool, the `pi-plan-manager` skill, and the pi-web **Project Plan** panel. It calls the native CLI from `PATH`. If Pi uses a different `PATH`, set `PPM_RUST_BIN` to the absolute path of the binary before starting Pi. Tool params mirror CLI flags: `ppm({ op: "task_get", plan: "demo", phase: "phase_0", task_id: "API-1" })`.

### One-shot installer (Linux/macOS, WSL, Git Bash)

```bash
git clone https://github.com/Alfar-Lab/pi-plan-manager.git
cd pi-plan-manager
./install.sh                     # OpenCode (default), copy mode
./install.sh --client claude     # Claude Code
./install.sh --client codex      # Codex
./install.sh --client pi         # Pi
./install.sh --client all        # all four
./install.sh --mode link         # symlink this checkout instead of copying (for development)
./install.sh --uninstall         # remove the skill; add --client to target one client
```

The installer builds and installs `ppm` with Cargo, then copies or links the skill into the selected clients' directories. A checkout already in a skills directory is used in place. `--uninstall` only removes the selected skill copies or links; `cargo uninstall ppm` removes the shared binary.

| Client | Skills directory |
|---|---|
| OpenCode | `~/.config/opencode/skills/pi-plan-manager` |
| Claude Code | `~/.claude/skills/pi-plan-manager` |
| Codex | `~/.agents/skills/pi-plan-manager` |
| Pi | `~/.pi/agent/skills/pi-plan-manager` |

### Manual installation

```bash
git clone https://github.com/Alfar-Lab/pi-plan-manager.git ~/.claude/skills/pi-plan-manager
cd ~/.claude/skills/pi-plan-manager
cargo install --locked --path .
```

For other clients, use their configured skills directory, keeping the folder name `pi-plan-manager`. For CLI-only use, build from any checkout and skip the skill installation.

Run `command -v ppm` (Windows: `where.exe ppm`) and confirm it resolves to the Cargo-installed binary, normally in `~/.cargo/bin` (`%USERPROFILE%\.cargo\bin` on Windows). Add Cargo's bin directory to `PATH` if needed, then restart your shell and agent. If an old Node.js shim comes first, remove it or put Cargo's bin directory before it. Existing `.ppm` plans do not need conversion.

### Optional: automatic use

To make the agent use this skill automatically for planning, execution, and audits, add this block to your client's **user-level** `AGENTS.md` (or ask the agent to run the installation flow, which asks before editing anything):

```markdown
<!-- pi-plan-manager:start -->
For planning, executing/resuming, auditing, or adjusting plans, load and use the `pi-plan-manager` skill. Follow its routed prompt files and use the `ppm` CLI.
<!-- pi-plan-manager:end -->
```

## Quickstart

Ask your agent, for example:

- "Plan adding OAuth login using pi-plan-manager"
- "Audit plan oauth-login"
- "Execute plan oauth-login"
- "Adjust plan oauth-login to the current plan format" (for plans created before v2)

The quoted name is the plan's display `title`. The CLI `--plan` argument is the directory slug (`oauth-login`). Plans created before `metadata.json` still work; run `ppm migrate_metadata` to convert them.

`SKILL.md` routes each request to the matching flow in `prompts/`: planning, execution, audition, adjustment, or installation.

A phase file looks like this:

```json
{
  "phase": "phase_1",
  "title": "Endpoints",
  "tasks": [
    {
      "id": "API-1",
      "title": "Users endpoint",
      "agent": "implement",
      "files": ["src/users/"],
      "details": { "goal": "...", "contract": "...", "steps": [], "verify": "npm test; Done when: ..." },
      "status": "todo",
      "progress": []
    },
    {
      "id": "API-3",
      "title": "Register routes and run suite",
      "agent": "verify",
      "files": ["src/routes.ts"],
      "details": { "goal": "...", "contract": "", "steps": ["..."], "verify": "..." },
      "status": "todo",
      "progress": [],
      "pre_request": ["API-1"]
    }
  ]
}
```

Check it before execution:

```text
$ ppm plan_waves --plan oauth-login
## phase_1 - Endpoints
Wave 1 (1): API-1 [implement]
Wave 2 (1): API-3 [verify]
Critical path (2): API-1 -> API-3
...
```

## CLI reference

Run from a project root, or add `--project <path>` to any command. `ppm` with no arguments prints usage.

### Setup and dashboard

```bash
ppm init [--plan <name>] [--project <path>]
ppm plan_init --plan <name> [--project <path>]        # alias of init --plan
ppm migrate [--project <path>] [--dry-run]            # legacy docs/plans/ -> .ppm/
ppm migrate_format --plan <name> [--dry-run] [--project <path>]  # legacy task JSON (detail/progress strings, fail_desc) -> current format; backs up tasks/ first
ppm clean_roots [--dry-run]                           # drop dead project registrations
ppm dashboard_serve [--project <path>] [--port <port>]
ppm check_dashboard [--port <port>]
```

### Plans

```bash
ppm plan_validate --plan <name> [--strict] [--project <path>]
ppm plan_status --plan <name> [--project <path>]
ppm plan_waves --plan <name> [--project <path>]
ppm metadata --plan <name> [--project <path>]                                 # read-only: print metadata.json
ppm migrate_metadata --plan <name> [--project <path>] [--dry-run]            # legacy plan.md metadata -> metadata.json
```

`metadata.json` shape:

```json
{
  "title": "OAuth login",
  "created-at": "02-01-2026 18:07",
  "updated-at": "02-01-2026 18:07",
  "base-commit": "3f6cf3bf0945910786584378ce24aeceef7002a4",
  "files": { "plan.objective.md": "plan.objective.md", "phase_0.json": "tasks/phase_0.json" },
  "change-log": { "02-01-2026 18:07": "created" }
}
```

- `title` (required): display and search name, free text. `--plan` is never the title.
- `created-at`, `updated-at` (required): `DD-MM-YYYY HH:MM` in UTC. `created-at` is set once. CLI task and phase writes refresh `updated-at` without modifying the changelog.
- `files` (required, informational): filename to plan-relative path. Synced whenever a phase file is added, renamed, or removed.
- `change-log` (required): `DD-MM-YYYY HH:MM` (UTC) keys to descriptions. A second change in the same minute is appended to the existing value on a new line, not overwritten.
- `base-commit` (optional): git HEAD the plan was written against. Execution uses it to detect `HEAD` moves.

- `plan_validate` errors on schema problems, `pre_request` cycles, concurrent tasks owning overlapping `files`, empty phases, and a missing plan file. It warns on a legacy single-file `plan.md`, phases not described in `plan.approach.md`, serial phases, missing ownership, incomplete task context, missing closing task, and missing `agent` hints. `--strict` turns warnings into errors.
- `plan_status` prints `done/total` per phase, lists in-progress and failed task IDs, and names the current phase.
- `plan_waves` prints the wave schedule, critical path, peak width, and average parallelism.

`ppm init --plan` creates an initial `metadata.json`; planning fills it in. `ppm metadata` refuses legacy plans (plan.md only) and says to run `ppm migrate_metadata`. Legacy plans otherwise remain usable until migrated.

### Migrating legacy metadata

`ppm migrate_metadata --plan <name> --dry-run` prints `Would write <project-path>/.ppm/<name>/metadata.json:` followed by the JSON it would create, and writes nothing. Run it again without `--dry-run` to write `metadata.json`, then read it back with `ppm metadata`. If a valid `metadata.json` already exists, the command reports nothing to migrate.

- Converts only metadata (title, dates, base commit, change-log). It does not split monolithic topic content and does not overwrite an existing `metadata.json`.
- Keeps the original `plan.md` unchanged.
- Legacy `## Files` links and `name: path` entries become `files` entries (filename to relative path). Standard doc names map to themselves when present.
- If `Created` or `Last updated` is absent, the date falls back to the `plan.md` file birth or modification time.
- `Created`, `Last updated`, and changelog timestamps become `DD-MM-YYYY HH:MM` (UTC); seconds are dropped.
- Date-only legacy values (`YYYY-MM-DD`) become `00:00`, because the legacy format has no time. This applies to `created-at`, `updated-at`, and changelog keys.
- Runs per plan. There is no batch migration across all plans.
- For monolithic (pre-split) plans, follow the adjustment flow: copy topic sections into the `plan.*.md` files first, then run the migration.

### Tasks

```bash
ppm task_list --plan <name> --phase <phase_x>
ppm task_ready --plan <name> --phase <phase_x>
ppm task_blocked --plan <name> --phase <phase_x>
ppm task_get --plan <name> --phase <phase_x> --task-id <id>
ppm task_in_progress --plan <name> --phase <phase_x> --task-id <id> [--force]
ppm task_completed --plan <name> --phase <phase_x> --task-id <id> [--force]
ppm task_fail --plan <name> --phase <phase_x> --task-id <id> [--force]
ppm task_reset --plan <name> --phase <phase_x> --task-id <id> [--force]
ppm task_write_progress --plan <name> --phase <phase_x> --task-id <id> --progress-text <text> [--replace]
ppm task_upsert --plan <name> --phase <phase_x> --task <json|-> [--title <phase title>] [--force]  # add or merge-patch tasks by id; creates the phase file
ppm task_remove --plan <name> --phase <phase_x> --task-id <id> [--force]                       # todo/fail task with no dependents
```

When `ppm` writes a phase, it sets the phase's `updated_at` and each task it adds, edits, or reformats to the same UTC time (`YYYY-MM-DDTHH:MM:SSZ`) from the system clock. Task removal updates the phase, not the remaining tasks unless their legacy fields were also normalized. `migrate_format` follows the same rules on phases it rewrites. Read-only commands, dry runs, and rejected edits leave timestamps unchanged. Plans without `metadata.json` still work; task commands do not create it.

- Status transitions: `todo|fail -> in_progress -> completed|fail`, `todo -> fail`, and `task_reset` returns any status to `todo`. `task_in_progress` also refuses tasks with unmet `pre_request` and tasks in a phase whose earlier phases are not complete. `--force` skips these guards for manual repair only.
- `task_write_progress` appends a timestamped entry; `--replace` overwrites the log. Newly written `detail` is trimmed, then limited to 400 Unicode scalar characters for both append and replace; the CLI rejects over-limit text without truncating it. Legacy entries remain readable and unchanged.
- Writes to a phase file are serialized with a lockfile, so parallel workers do not lose updates.

### Task fields

| Field | Required | Meaning |
|---|---|---|
| `id`, `title`, `details` | yes | Stable ID, short title, self-contained context packet `{ goal, contract, steps[], verify }`. `steps` may be `[]` when no useful non-redundant ordered actions exist. Owned paths go in `files`, never in `details`. |
| `status` | yes | `todo`, `in_progress`, `completed`, or `fail` |
| `progress` | yes | Execution log: array of `{ time, detail }` (may be `[]`) |
| `pre_request` | no | IDs in the same phase that must be `completed` first |
| `files` | no | Write ownership: repo-relative paths or globs. A literal path also covers everything under it. |
| `agent` | no | `explore`, `implement`, `review`, or `verify` |

## Dashboard

```bash
ppm dashboard_serve            # http://127.0.0.1:4173/index.html (or /task.html)
```

In pi-web, the same view is available as the **Project Plan** panel (`panel/index.html`) without running a server. The **Project** dropdown lists worktrees of the session's Git repository. Picking one reads its own `.ppm/` without changing the chat session.

The standalone dashboard shows every registered project (or only `--project`). Plans are sorted by completion, lowest first. Use the plan status checkboxes to show any combination of **Not Started**, **On Progress**, and **Completed**. By default, only **Not Started** and **On Progress** are checked. Phases and tasks are collapsible, and the current phase opens by default. Buttons copy ready-made Execute/Audit prompts for your agent. The page loads Tailwind and fonts from public CDNs, so it needs internet access to render styled.

## Data locations

- Plans and task data: `<project>/.ppm/` (per plan: `metadata.json`, four `plan.*.md` topic files, `tasks/phase_*.json`)
- Registered project roots: `~/.config/project-plan-manager/config.json`
- Dashboard page: served from `panel/index.html`; nothing is copied into projects.

## Security and privacy

Plan data stays on your machine. The dashboard binds to `127.0.0.1`, rejects requests whose `Host` header is not `127.0.0.1` or `localhost` on the serving port (DNS-rebinding guard), and has no authentication. It uses `GET` for viewing and a guarded `POST` for the explicit Reformat Plan action. Do not publish `.ppm/` or `config.json` if your plans contain private information.

## Development

```bash
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked           # runs the CLI against temporary projects with no Node.js on PATH
cargo build --locked --release
./target/release/ppm --help   # use ppm.exe on Windows
```

## License

[MIT](LICENSE)
