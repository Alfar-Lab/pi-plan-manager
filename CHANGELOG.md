# Changelog

## [3.1.2]

### Fixed

- Match CLI validation in the Project Plan panel: empty or omitted task steps no longer trigger a warning. Missing goals and verification still warn.

### Added

- Switch between plans in Git worktrees from the Project Plan panel without switching chats.

## [3.1.1]

### Changed

- Cap new progress entries at 400 characters after trimming. Long entries already saved remain readable; new entries over the cap are rejected without truncation.
- Make task steps optional in strict validation and clarify how planners write runnable checks and workers record concise evidence.

## [3.1.0]

### Added

- CLI task and phase writes automatically stamp the phase and affected tasks in UTC and refresh the existing plan metadata's last-updated time.

### Changed

- Use the same four-row dashboard toolbar at every viewport width: title and refresh, project, status filters and sort, then search.
- Refresh the README dashboard screenshot.

## [3.0.1]

### Changed

- Filter plans with any combination of **Not Started**, **On Progress**, and **Completed**. Completed plans are hidden by default.
- Update the README screenshot to show the current dashboard.

## [3.0.0]

### Breaking changes

- The standalone dashboard server and all CLI commands now ship in one Rust binary. The npm package no longer installs a CLI. Build with `cargo install --locked --path .` from the release checkout, or use a matching release binary.
- The Pi extension still registers its `ppm` tool in TypeScript. Put the native CLI on `PATH`, or set `PPM_RUST_BIN` to the binary's absolute path. If an old Node.js shim shadows it, move the native CLI earlier on `PATH`.
- New plans use `metadata.json` and separate topic documents instead of `plan.md`. Existing `.ppm` directories do not need conversion to run the Rust CLI. To convert a legacy `plan.md` to metadata, run `ppm migrate_metadata --plan <name>`; the original file stays in place.

### Added

- Patch tasks by ID and track progress without rewriting phase files manually.
- View plans, dependency waves, and task progress in the pi-web Project Plan panel. The dashboard can also reformat legacy task data.

### Changed

- All 23 CLI commands run without Node.js or npm. Rust and Cargo are only needed to build from source.

[3.1.2]: https://github.com/Alfar-Lab/pi-plan-manager/compare/v3.1.1...v3.1.2
[3.1.1]: https://github.com/Alfar-Lab/pi-plan-manager/compare/v3.1.0...v3.1.1
[3.1.0]: https://github.com/Alfar-Lab/pi-plan-manager/compare/v3.0.1...v3.1.0
[3.0.1]: https://github.com/Alfar-Lab/pi-plan-manager/compare/v3.0.0...v3.0.1
[3.0.0]: https://github.com/Alfar-Lab/pi-plan-manager/compare/v2.0.0...v3.0.0
