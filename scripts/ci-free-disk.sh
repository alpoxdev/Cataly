#!/usr/bin/env bash
# Reclaim unused pre-installed SDK directories on GitHub-hosted Linux runners so
# cold workspace + voice or reproducible double builds have comfortable disk headroom.
set -euo pipefail

if [ "${RUNNER_ENVIRONMENT:-}" != "github-hosted" ] || [ "${RUNNER_OS:-}" != "Linux" ]; then
	echo "ci-free-disk: skipped (not a GitHub-hosted Linux runner)"
	exit 0
fi

echo "Disk before cleanup:"
df -h /

paths=(
	/usr/share/dotnet
	/usr/local/lib/android
	/opt/ghc
	/opt/hostedtoolcache/CodeQL
	/usr/local/share/boost
)

for path in "${paths[@]}"; do
	if [ -e "$path" ]; then
		sudo rm -rf -- "$path"
	fi
done

echo "Disk after cleanup:"
df -h /
