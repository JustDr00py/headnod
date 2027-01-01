"""Writes THIRD-PARTY.txt: the licence of everything that is compiled into the Linux app.

python3 packaging/licences.py          # after `cd app && npm ci`
python3 packaging/licences.py --check  # fails if the file is out of date
"""
import json, re, subprocess, sys
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "THIRD-PARTY.txt"
NPM = ["@tauri-apps/api", "react", "react-dom", "scheduler", "zustand"]
LICENCE = re.compile(r"(un)?licen[sc]e|copying|notice|copyright", re.I)
# C and C++ code inside a package, with a licence of its own.
INSIDE = {"mp3lame-sys": ["lame/COPYING"], "aws-lc-sys": ["aws-lc/LICENSE"]}
MIT = """Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE."""


def run(*command):
    return subprocess.run(command, cwd=ROOT, check=True, capture_output=True, text=True).stdout


def texts(folder, licence):
    """The licence files of a package, without the Apache one where the MIT one is enough."""
    files = sorted(f for f in folder.iterdir() if f.is_file() and LICENCE.match(f.name) and f.suffix not in (".rs", ".html"))
    mit = [f for f in files if "mit" in f.name.lower()]
    if mit and re.search(r"\bOR\b|/", licence) and " AND " not in licence:
        files = mit
    return [f.read_text(errors="replace") for f in files]


def packages():
    """Name, version, licence, address and texts of each package."""
    linked = {tuple(line.split()[:2]) for line in run("cargo", "tree", "--locked", "-p", "headnod", "-e", "normal", "--prefix", "none",
        "--target", "x86_64-unknown-linux-gnu", "-f", "{p}").splitlines() if line.strip()}
    for p in json.loads(run("cargo", "metadata", "--locked", "--format-version", "1"))["packages"]:
        if not p["source"] or (p["name"], "v" + p["version"]) not in linked:
            continue
        folder, licence = Path(p["manifest_path"]).parent, p["license"] or "see below"
        found = texts(folder, licence) + [(folder / f).read_text(errors="replace") for f in INSIDE.get(p["name"], [])]
        yield p["name"], p["version"], licence, p["repository"] or "https://crates.io/crates/" + p["name"], found, p["authors"]
    for name in NPM:
        folder = ROOT / "app/node_modules" / name
        p = json.loads((folder / "package.json").read_text())
        address = p.get("repository", "")
        address = address if isinstance(address, str) else address["url"]
        yield name, p["version"], p["license"], re.sub(r"^git\+|\.git$", "", address), texts(folder, p["license"]), []


def document():
    everything, groups = sorted(packages(), key=lambda p: p[0].lower()), defaultdict(list)
    # A package without the text may have a sister in the same repository that has it.
    shared = {(address, licence): found for _, _, licence, address, found, _ in everything if found}
    for name, version, licence, address, found, authors in everything:
        found = found or shared.get((address, licence))
        if not found:
            # These packages name their licence but leave out its text.
            who = ", ".join(re.sub(r"\s*<.*?>", "", a) for a in authors) or f"the authors of {name}"
            if "MIT" in licence:
                found = [f"Copyright (c) {who}\n\n{MIT}"]
            elif licence == "MPL-2.0":
                found = ["Mozilla Public License 2.0: https://www.mozilla.org/MPL/2.0/"]
            else:
                found = [f"{licence}, copyright (c) {who}"]
        for text in found:
            text = "\n".join(line.rstrip() for line in text.replace("\r\n", "\n").split("\n")).strip()
            # Copies that differ only in where their lines break count as the same.
            groups[re.sub(r"\s+", " ", text)].append((f"{name} {version}", text))
    out = ["Headnod is free software under the GNU General Public License, version 3 or later (see LICENSE).",
        "It is built with the work of many others. This file lists what is compiled into it, with the licences.",
        "The source code of each is at the address next to it. This file is made by packaging/licences.py.", "",
        "The recorded drums come from Karoryfer Samples, who gave them to the public domain (CC0 1.0).",
        "MP3 files are made by LAME (https://lame.sourceforge.io), under the GNU Library General Public License.",
        "The Rust standard library is by the Rust project contributors, under the MIT licence or Apache 2.0.",
        "VST is a registered trademark of Steinberg Media Technologies GmbH.", ""]
    out += [f"{name} {version} · {licence} · {address}" for name, version, licence, address, *_ in everything]
    for group in sorted(groups.values(), key=lambda g: (-len(g), g[0][0].lower())):
        out += ["", "=" * 100, ", ".join(dict.fromkeys(name for name, _ in group)), "-" * 100, "", group[0][1]]
    return "\n".join(out) + "\n"


text = document()
if "--check" not in sys.argv:
    OUT.write_text(text)
elif not OUT.exists() or OUT.read_text() != text:
    sys.exit("THIRD-PARTY.txt is out of date. Run: python3 packaging/licences.py")
