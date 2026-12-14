#!/usr/bin/env bash
# Reclaim unused pre-installed SDK directories on GitHub-hosted Linux runners
# without blocking build setup for 1-2 minutes of synchronous deletion.
#
# Each target directory is moved via an O(1) same-filesystem rename into a
# temporary trash directory and deleted in a detached background session while
# toolchain setup and cache restore proceed in parallel. Pass `--wait` to block
# until the background deletion completes.
#
# Environment overrides for local testing:
#   FREE_DISK_ROOT  prefix for targets and trash directory (default `/`)
#   FREE_DISK_SUDO  privilege escalation command (default `sudo`; empty disables)
#   RUNNER_TEMP     directory where the background deletion PID file is stored
set -euo pipefail

MODE="${1:-}"
case "$MODE" in
	"" | --wait)
		;;
	*)
		echo "ci-free-disk: unknown argument '$MODE' (only --wait is supported)" >&2
		exit 2
		;;
esac

if [ "${RUNNER_ENVIRONMENT:-}" != "github-hosted" ] || [ "${RUNNER_OS:-}" != "Linux" ]; then
	echo "ci-free-disk: skipped (not a GitHub-hosted Linux runner)"
	exit 0
fi

TARGETS=(
	/usr/share/dotnet
	/usr/local/lib/android
	/opt/ghc
	/opt/hostedtoolcache/CodeQL
	/usr/local/share/boost
)
ROOT="${FREE_DISK_ROOT:-/}"
ROOT="${ROOT%/}"
SUDO="${FREE_DISK_SUDO-sudo}"
STATE_DIR="${RUNNER_TEMP:-/tmp}"
PID_FILE="$STATE_DIR/ci-free-disk.pid"
WAIT_LIMIT=600

run_root() {
	if [ -n "$SUDO" ]; then
		"$SUDO" "$@"
	else
		"$@"
	fi
}

wait_for_deletion() {
	if [ ! -f "$PID_FILE" ]; then
		return 0
	fi
	local pid deadline
	pid="$(cat "$PID_FILE")"
	if [ -z "$pid" ]; then
		rm -f "$PID_FILE"
		return 0
	fi
	deadline=$((SECONDS + WAIT_LIMIT))
	while kill -0 "$pid" 2>/dev/null; do
		if ((SECONDS >= deadline)); then
			echo "ci-free-disk: deletion pid $pid still running after ${WAIT_LIMIT}s" >&2
			exit 1
		fi
		sleep 1
	done
	rm -f "$PID_FILE"
	df -h /
}

if [ "$MODE" = "--wait" ]; then
	wait_for_deletion
	exit 0
fi

rm -f "$PID_FILE"

trash="$ROOT/.ci-free-disk-trash-$$"
created_trash=0
moved=0

for target in "${TARGETS[@]}"; do
	path="$ROOT$target"
	[ -e "$path" ] || continue
	if ((created_trash == 0)); then
		run_root mkdir -p -- "$trash"
		created_trash=1
	fi
	if run_root mv -- "$path" "$trash/"; then
		moved=1
	else
		run_root rm -rf -- "$path"
	fi
done

if ((moved == 1)); then
	detach=(nohup)
	if command -v setsid >/dev/null 2>&1; then
		setsid_help="$(setsid --help 2>&1 || true)"
		if grep -q -- '--wait' <<<"$setsid_help"; then
			detach=(nohup setsid --wait)
		fi
	fi
	if [ -n "$SUDO" ]; then
		"${detach[@]}" "$SUDO" rm -rf -- "$trash" </dev/null >/dev/null 2>&1 &
	else
		"${detach[@]}" rm -rf -- "$trash" </dev/null >/dev/null 2>&1 &
	fi
	echo "$!" >"$PID_FILE"
	echo "ci-free-disk: moved unused toolchains to $trash; deleting in background (pid=$!)"
elif ((created_trash == 1)); then
	run_root rmdir -- "$trash" 2>/dev/null || true
fi

df -h /
