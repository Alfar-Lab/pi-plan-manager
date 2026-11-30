#!/usr/bin/env bash
# install.sh - install pi-plan-manager skill and compile the native `ppm` CLI
#
# Usage:
#   ./install.sh [--client opencode|claude|codex|pi|all] [--mode copy|link]
#   ./install.sh --uninstall [--client opencode|claude|codex|pi|all]
#
# Modes:
#   copy - copy skill files into the agent's skills directory (default, frozen install)
#   link - symlink the source repo into the agent's skills directory (development)
#
# Installs `ppm` via Cargo. --uninstall removes skills only; run cargo uninstall ppm for the CLI.
# Requires Rust and Cargo to install. On Windows use WSL or Git Bash.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SKILL_NAME="pi-plan-manager"

CLIENT="opencode"
MODE="copy"
ACTION="install"

need_value() { [[ $# -ge 2 && -n "$2" && "$2" != --* ]] || { echo "missing value for $1" >&2; exit 2; }; }

while [[ $# -gt 0 ]]; do
	case "$1" in
		--client) need_value "$@"; CLIENT="$2"; shift 2 ;;
		--mode) need_value "$@"; MODE="$2"; shift 2 ;;
		--uninstall) ACTION="uninstall"; shift ;;
		-h|--help)
			sed -n '2,14p' "$0"
			exit 0
			;;
		*) echo "unknown argument: $1" >&2; exit 2 ;;
	esac
done

log()  { printf '\033[1;36m▸\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m⚠\033[0m %s\n' "$*" >&2; }
fail() { printf '\033[1;31m✗\033[0m %s\n' "$*" >&2; exit 1; }
ok()   { printf '\033[1;32m✓\033[0m %s\n' "$*"; }

client_dir() {
	case "$1" in
		opencode) echo "$HOME/.config/opencode/skills" ;;
		claude) echo "$HOME/.claude/skills" ;;
		codex) echo "$HOME/.agents/skills" ;;
		pi) echo "$HOME/.pi/agent/skills" ;;
		*) fail "unknown client: $1" ;;
	esac
}

clients() {
	case "$1" in
		opencode) echo "opencode" ;;
		claude) echo "claude" ;;
		codex) echo "codex" ;;
		pi) echo "pi" ;;
		all) echo "opencode claude codex pi" ;;
		*) fail "unknown --client: $1 (expected opencode|claude|codex|pi|all)" ;;
	esac
}

case "$MODE" in copy|link) ;; *) echo "unknown --mode: $MODE (expected copy|link)" >&2; exit 2 ;; esac
# Validate here: clients() runs inside $(...), where its `fail` would only exit the subshell.
case "$CLIENT" in opencode|claude|codex|pi|all) ;; *) echo "unknown --client: $CLIENT (expected opencode|claude|codex|pi|all)" >&2; exit 2 ;; esac

# Absolute physical path, or empty when it does not exist.
real_dir() { (cd "$1" 2>/dev/null && pwd -P) || true; }

# True when the target skill dir IS this source checkout (cloned in place), so deleting it would delete the repo.
is_source() { [[ "$(real_dir "$1")" == "$(real_dir "$REPO_ROOT")" ]]; }

copy_tree() {
	local dest="$1"
	mkdir -p "$dest"
	if is_source "$dest/$SKILL_NAME"; then
		warn "$dest/$SKILL_NAME is this source checkout; using it in place"
		return 0
	fi
	rm -rf "$dest/$SKILL_NAME"
	if [[ "$MODE" == "link" ]]; then
		ln -s "$REPO_ROOT" "$dest/$SKILL_NAME"
		ok "linked skill -> $dest/$SKILL_NAME"
	else
		mkdir -p "$dest/$SKILL_NAME"
		# Ship build sources in copies so the skill's install flow works from there too.
		local item
		for item in package.json index.ts SKILL.md prompts README.md LICENSE Cargo.toml Cargo.lock operations.json src panel; do
			cp -R "$REPO_ROOT/$item" "$dest/$SKILL_NAME/$item"
		done
		ok "copied skill -> $dest/$SKILL_NAME"
	fi
}

remove_skill() {
	local dir="$1"
	if is_source "$dir/$SKILL_NAME"; then
		warn "skipping $dir/$SKILL_NAME: it is this source checkout (delete it manually if intended)"
		return 0
	fi
	rm -rf "$dir/$SKILL_NAME"
	ok "removed skill from $dir/$SKILL_NAME"
}

if [[ "$ACTION" == "uninstall" ]]; then
	log "uninstalling $SKILL_NAME"
	for c in $(clients "$CLIENT"); do
		d="$(client_dir "$c")"
		remove_skill "$d"
	done
	ok "uninstall complete; shared CLI unchanged (cargo uninstall ppm to remove it)"
	exit 0
fi

command -v cargo >/dev/null || fail "cargo not found in PATH; install stable Rust first"

log "installing $SKILL_NAME"
log "  source : $REPO_ROOT"
log "  client : $CLIENT"
log "  mode   : $MODE"

cargo install --locked --path "$REPO_ROOT" || fail "Cargo installation failed"

for c in $(clients "$CLIENT"); do
	d="$(client_dir "$c")"
	copy_tree "$d"
done

# Cargo prints its actual install directory if a custom install root is configured.
if command -v ppm >/dev/null 2>&1; then
	ok "ppm resolves to $(command -v ppm); check it matches the installed Cargo binary"
else
	warn "ppm is not on PATH; add Cargo's install bin directory (normally ~/.cargo/bin)"
fi
ok "install complete"
