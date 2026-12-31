"""Lists everything the build downloads, because Flatpak builds have no network.

Usage: python3 sources.py <repository> <out.json>
"""
import base64, json, sys, tomllib
from pathlib import Path

root = Path(sys.argv[1])
sources = []

for p in tomllib.loads((root / "Cargo.lock").read_text())["package"]:
    if "source" not in p:
        continue
    assert p["source"].startswith("registry+https://github.com/rust-lang/crates.io-index"), p
    name, version, dest = p["name"], p["version"], f"vendor/{p['name']}-{p['version']}"
    sources.append({"type": "archive", "archive-type": "tar-gzip", "url": f"https://static.crates.io/crates/{name}/{name}-{version}.crate", "sha256": p["checksum"], "dest": dest})
    sources.append({"type": "inline", "contents": json.dumps({"package": p["checksum"], "files": {}}), "dest": dest, "dest-filename": ".cargo-checksum.json"})
config = '[source.crates-io]\nreplace-with = "vendored"\n[source.vendored]\ndirectory = "vendor"\n'
sources.append({"type": "inline", "contents": config, "dest": ".cargo", "dest-filename": "config.toml"})

ARCHES = {"x64": "x86_64", "arm64": "aarch64"}
for path, p in json.loads((root / "app/package-lock.json").read_text())["packages"].items():
    # Some packages have a version for each system.
    if not path or "linux" not in p.get("os", ["linux"]) or "glibc" not in p.get("libc", ["glibc"]):
        continue
    arches = [ARCHES[c] for c in p.get("cpu", ARCHES) if c in ARCHES]
    if not arches:
        continue
    kind, digest = p["integrity"].split("-", 1)
    source = {"type": "archive", "archive-type": "tar-gzip", "url": p["resolved"], kind: base64.b64decode(digest).hex(), "dest": f"app/{path}"}
    if "cpu" in p:
        source["only-arches"] = arches
    sources.append(source)

Path(sys.argv[2]).write_text(json.dumps(sources, indent=1))
print(len(sources), "sources")
