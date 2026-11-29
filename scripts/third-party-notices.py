#!/usr/bin/env python3
"""Writes THIRD_PARTY_NOTICES.md from the libraries that end up inside the app.

Run after adding or updating a dependency:  scripts/third-party-notices.py
buddi, which shares this code, runs it on its own folder:
    third-party-notices.py --root <folder> --name buddi
"""
import argparse
import json
import os
import subprocess
from pathlib import Path

OPTIONS = argparse.ArgumentParser()
OPTIONS.add_argument("--root", type=Path, default=Path(__file__).resolve().parent.parent)
OPTIONS.add_argument("--name", default="blankr.")
OPTIONS = OPTIONS.parse_args()
ROOT = OPTIONS.root.resolve()
# Downloads stay inside the project, as in scripts/cargo-env.sh.
if "CI" not in os.environ:
    os.environ.setdefault("CARGO_HOME", str(ROOT / ".cargo-home"))
TARGETS = ("aarch64-apple-darwin", "x86_64-pc-windows-msvc")

MIT = """Permission is hereby granted, free of charge, to any person obtaining a copy of this
software and associated documentation files (the "Software"), to deal in the Software
without restriction, including without limitation the rights to use, copy, modify, merge,
publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons
to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or
substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED,
INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR
PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE
FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
DEALINGS IN THE SOFTWARE."""

WEBVIEW2 = """Copyright (C) Microsoft Corporation. All rights reserved.

Redistribution and use in source and binary forms, with or without modification, are
permitted provided that the following conditions are met:

   * Redistributions of source code must retain the above copyright notice, this list of
     conditions and the following disclaimer.
   * Redistributions in binary form must reproduce the above copyright notice, this list
     of conditions and the following disclaimer in the documentation and/or other
     materials provided with the distribution.
   * The name of Microsoft Corporation, or the names of its contributors may not be used
     to endorse or promote products derived from this software without specific prior
     written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY
EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF
MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE
COPYRIGHT OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL,
EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF
SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION)
HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR
TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE."""


def cargo(*arguments):
    return subprocess.run(["cargo", *arguments], cwd=ROOT, check=True, capture_output=True, text=True).stdout


def shipped():
    """Names and versions of linked libraries; build-time tools are left out."""
    found = set()
    for target in TARGETS:
        tree = cargo("tree", "--locked", "--workspace", "-e", "normal,no-proc-macro", "--target", target,
                     "--prefix", "none", "--format", "{p}")
        for line in tree.splitlines():
            if line.strip():
                name, version = line.split()[:2]
                found.add((name, version.lstrip("v")))
    return found


def license_text(package):
    folder = Path(package["manifest_path"]).parent
    files = sorted(p for p in folder.iterdir() if p.is_file() and p.name.lower().startswith(("license", "copying")))
    # Where there is a choice of licences, the MIT one is used.
    mit = [p for p in files if "mit" in p.name.lower()]
    if mit:
        return mit[0].read_text(encoding="utf-8", errors="replace").strip()
    if files:
        return "\n\n".join(p.read_text(encoding="utf-8", errors="replace").strip() for p in files)
    if "MIT" not in (package["license"] or ""):
        raise SystemExit(f"no licence text for {package['name']}")
    authors = ", ".join(a.split(" <")[0] for a in package["authors"]) or f"the {package['name']} authors"
    return f"Copyright (c) {authors}\n\n{MIT}"


def main():
    metadata = json.loads(cargo("metadata", "--locked", "--format-version", "1"))
    wanted = shipped()
    packages = sorted(
        (
            p
            for p in metadata["packages"]
            # The crates shared between blankr. and buddi are their own code.
            if (p["name"], p["version"]) in wanted and p["source"] and not p["name"].startswith("blankr-")
        ),
        key=lambda p: (p["name"], p["version"]),
    )
    # Identical texts are printed once, with every library they cover.
    texts = {}
    for package in packages:
        texts.setdefault(license_text(package), []).append(f"{package['name']} {package['version']}")
    out = [
        "# Third-party notices",
        "",
        f"{OPTIONS.name} includes the open-source software below. Some libraries are only part of the",
        "macOS or only of the Windows version.",
        "",
        "## Acknowledgement",
        "",
        "The clipboard history was inspired by [Maccy](https://github.com/p0deje/Maccy) (MIT,",
        "copyright Alexey Rodionov). It is written from scratch and contains none of Maccy's code.",
        "",
        "## Microsoft Edge WebView2 loader (Windows)",
        "",
        "```text",
        WEBVIEW2,
        "```",
        "",
        "## SQLite (Windows builds it in)",
        "",
        "SQLite is in the public domain: <https://sqlite.org/copyright.html>.",
        "",
        "## Rust libraries",
    ]
    for text, names in texts.items():
        out += ["", f"### {', '.join(names)}", "", "````text", text, "````"]
    (ROOT / "THIRD_PARTY_NOTICES.md").write_text("\n".join(out) + "\n", encoding="utf-8")
    print(f"{len(packages)} libraries")


if __name__ == "__main__":
    main()
