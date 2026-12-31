#!/usr/bin/env bash
# Builds an AppImage of the current files into dist/. Needs podman and git.
# The first run downloads the build tools. Later runs reuse them from the cache folder.
set -euo pipefail
cd "$(dirname "$0")/.."
cache=${PACKAGING_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/openstudio-packaging}
mkdir -p "$cache" dist

podman build -q -t openstudio-build -f packaging/Containerfile packaging

# The source goes in through a pipe, so the build cannot change anything here except dist/.
# SELinux labels are left alone, because relabelling the cache folder is slow.
git ls-files -co --exclude-standard -z | tar -c --null -T - | podman run --rm -i --security-opt label=disable \
    -v "$cache:/cache" -v "$PWD/dist:/out" \
    -e CARGO_TARGET_DIR=/cache/target -e XDG_CACHE_HOME=/cache/tools -e npm_config_cache=/cache/npm \
    -e APPIMAGE_EXTRACT_AND_RUN=1 \
    openstudio-build bash -euc '
        mkdir /src && cd /src && tar -x --no-same-owner
        find /cache/target/release/bundle -name "*.AppImage" -delete 2>/dev/null || true
        cd app && npm ci --no-fund --no-audit
        npx tauri build --bundles appimage --ci
        cp /cache/target/release/bundle/appimage/*.AppImage /out/'
ls -lh dist/*.AppImage
