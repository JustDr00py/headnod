#!/usr/bin/env bash
# Builds a Flatpak of the current files into dist/. Needs git, python3 and, from Flathub:
#   flatpak install --user flathub org.flatpak.Builder org.gnome.Platform//51 org.gnome.Sdk//51 \
#     org.freedesktop.Sdk.Extension.rust-stable//26.08 org.freedesktop.Sdk.Extension.node24//26.08
set -euo pipefail
cd "$(dirname "$0")/.."
id=io.github.justdr00py.Headnod
work=${PACKAGING_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/headnod-packaging}/flatpak
mkdir -p "$work" dist

git ls-files -co --exclude-standard -z | tar -c --null -T - -f "$work/source.tar"
# Without its checksum, the builder does not notice that the archive changed and packs an old build.
sum=$(sha256sum "$work/source.tar" | cut -d' ' -f1)
sed "s/\"path\": \"source.tar\"/&, \"sha256\": \"$sum\"/" packaging/flatpak/$id.json > "$work/$id.json"
grep -q "$sum" "$work/$id.json"
python3 packaging/flatpak/sources.py . "$work/sources.json"

(cd "$work" && flatpak run --user org.flatpak.Builder --force-clean --disable-rofiles-fuse --repo=repo build $id.json)
flatpak build-bundle "$work/repo" dist/Headnod.flatpak $id --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo
ls -lh dist/Headnod.flatpak
