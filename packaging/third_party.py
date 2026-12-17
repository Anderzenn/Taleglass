#!/usr/bin/env python3
"""Writes THIRD-PARTY-NOTICES.txt: the licences of everything that ships with Taleglass.

    python3 packaging/third_party.py OUTPUT [--target TRIPLE] [--ffmpeg "where FFmpeg came from"]

Run it from the repository after a build, so Cargo has the crates' sources on disk.
"""

import argparse
import collections
import json
import pathlib
import subprocess

ROOT = pathlib.Path(__file__).resolve().parent.parent
LICENCES = ROOT / "packaging" / "licenses"
FILES = ("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT", "UNLICENSE")

FFMPEG_SOURCES = {
    "linux": "https://johnvansickle.com/ffmpeg/ (the build's source is linked from that page)",
    "windows": "https://www.gyan.dev/ffmpeg/builds/ (each build links its source)",
    "macos": "https://ffmpeg.martin-riedl.de/ (each build links its source)",
}


MIT = """Permission is hereby granted, free of charge, to any person obtaining a copy of this
software and associated documentation files (the "Software"), to deal in the Software without
restriction, including without limitation the rights to use, copy, modify, merge, publish,
distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the
Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or
substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT
NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES
OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN
CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
"""


def rule(title):
    return f"\n{'=' * 78}\n{title}\n{'=' * 78}\n\n"


def crates(target):
    cmd = ["cargo", "metadata", "--format-version", "1", "--locked"]
    if target:
        cmd += ["--filter-platform", target]
    meta = json.loads(subprocess.check_output(cmd, cwd=ROOT))
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    ours = set(meta["workspace_members"])
    # Everything linked into the programs: normal dependencies, followed from our own packages.
    seen, todo = set(), list(ours)
    while todo:
        pid = todo.pop()
        if pid in seen:
            continue
        seen.add(pid)
        for dep in nodes[pid]["deps"]:
            if any(k["kind"] is None for k in dep["dep_kinds"]):
                todo.append(dep["pkg"])
    return sorted((packages[p] for p in seen - ours), key=lambda p: (p["name"], p["version"]))


def licence_texts(pkg):
    folder = pathlib.Path(pkg["manifest_path"]).parent
    texts = []
    for f in sorted(folder.iterdir()):
        if f.is_file() and f.name.upper().startswith(FILES):
            texts.append(f.read_text(encoding="utf-8", errors="replace").strip())
    if pkg.get("license_file"):
        f = folder / pkg["license_file"]
        if f.is_file():
            texts.append(f.read_text(encoding="utf-8", errors="replace").strip())
    return list(dict.fromkeys(texts))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("output")
    ap.add_argument("--target")
    ap.add_argument("--ffmpeg", choices=sorted(FFMPEG_SOURCES))
    args = ap.parse_args()

    out = []
    out.append(
        "Third-party software in Taleglass\n\n"
        "Taleglass itself is released under the GNU GPL, version 3 or later (see LICENSE). It is an independent\n"
        "project and isn't affiliated with, endorsed by or sponsored by Amazon or Audible. Amazon\n"
        "and Audible are trademarks of Amazon.com, Inc. or its affiliates.\n\n"
        "Taleglass is built with the software below. Each part keeps its own licence.\n"
    )

    if args.ffmpeg:
        out.append(rule("FFmpeg (ffmpeg and ffprobe)"))
        out.append(
            "The download includes the ffmpeg and ffprobe programs from the FFmpeg project\n"
            "(https://ffmpeg.org). They run as separate programs and are not part of Taleglass's\n"
            "own code. These builds are licensed under the GNU General Public License, version 3;\n"
            "its full text is at the end of this file.\n\n"
            f"The builds come from {FFMPEG_SOURCES[args.ffmpeg]}.\n"
            "FFmpeg's source code is at https://ffmpeg.org/download.html. Run `ffmpeg -version` to\n"
            "see which version is included. If you can't find the source for it, open an issue at\n"
            "https://github.com/Anderzenn/Taleglass/issues and it will be provided.\n"
        )

    out.append(rule("Slint (user interface toolkit), used under the Slint Royalty-free License 2.0"))
    out.append("Copyright SixtyFPS GmbH. https://slint.dev\n\n")
    out.append((LICENCES / "slint-royalty-free-2.0.md").read_text(encoding="utf-8").strip() + "\n")

    out.append(rule("Geist and Geist Mono fonts"))
    out.append((ROOT / "ui" / "fonts" / "OFL.txt").read_text(encoding="utf-8").strip() + "\n")

    out.append(rule("Lucide icons"))
    out.append((LICENCES / "lucide.txt").read_text(encoding="utf-8").strip() + "\n")

    # Rust crates: a list, then each distinct licence text once with the crates that use it.
    pkgs = [p for p in crates(args.target) if not p["name"].startswith(("slint", "i-slint-"))]
    out.append(rule(f"Rust libraries ({len(pkgs)})"))
    by_text = collections.defaultdict(list)
    no_text = []
    for p in pkgs:
        label = f"{p['name']} {p['version']}"
        out.append(f"{label}  ({p.get('license') or 'see its licence file'})\n")
        texts = licence_texts(p)
        if not texts:
            no_text.append(p)
        for t in texts:
            by_text[t].append(label)
    for text, names in sorted(by_text.items(), key=lambda kv: kv[1][0]):
        out.append(rule("Licence text used by: " + ", ".join(names)))
        out.append(text + "\n")
    if no_text:
        out.append(rule("Libraries that state their licence only in their package details"))
        for p in no_text:
            repo = p.get("repository") or p.get("homepage") or ""
            out.append(f"{p['name']} {p['version']}: {p.get('license')}  {repo}\n")
        out.append(
            "\nThe MIT License and the Apache License 2.0 these refer to read as follows.\n\n"
            + MIT
            + "\n"
            + (LICENCES / "Apache-2.0.txt").read_text(encoding="utf-8").strip()
            + "\n"
        )

    if args.ffmpeg:
        out.append(rule("GNU General Public License, version 3 (applies to the FFmpeg programs)"))
        out.append((LICENCES / "GPL-3.0.txt").read_text(encoding="utf-8").strip() + "\n")

    pathlib.Path(args.output).write_text("".join(out), encoding="utf-8")


if __name__ == "__main__":
    main()
