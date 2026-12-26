"""Writes THIRD-PARTY.txt: the licences of all that is built into Umbercast. Run it when Cargo.lock changes:
py tools/third-party.py"""
import json
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
LINE = "=" * 100
MICROSOFT = """
Copyright (C) Microsoft Corporation. All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are
met:

   * Redistributions of source code must retain the above copyright
notice, this list of conditions and the following disclaimer.
   * Redistributions in binary form must reproduce the above
copyright notice, this list of conditions and the following disclaimer
in the documentation and/or other materials provided with the
distribution.
   * The name of Microsoft Corporation, or the names of its contributors
may not be used to endorse or promote products derived from this
software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
"AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
"""

packages, used = {}, set()
for system in ("x86_64-pc-windows-msvc", "x86_64-unknown-linux-gnu", "aarch64-apple-darwin"):
    command = ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", system]
    data = json.loads(subprocess.run(command, cwd=ROOT, check=True, capture_output=True).stdout)
    packages |= {p["id"]: p for p in data["packages"]}
    needs = {n["id"]: [d["pkg"] for d in n["deps"] if any(k["kind"] is None for k in d["dep_kinds"])] for n in data["resolve"]["nodes"]}

    # Only what ends up in the programs, and not what is needed to build or to test them.
    here, todo = set(), list(data["workspace_members"])
    while todo:
        one = todo.pop()
        if one not in here:
            here.add(one)
            todo += needs[one]
    used |= here

texts, silent = {}, []
for package in sorted((packages[i] for i in used if i not in data["workspace_members"]), key=lambda p: (p["name"], p["version"])):
    name = f'{package["name"]} {package["version"]} ({package["license"] or "see its text"})'
    folder = pathlib.Path(package["manifest_path"]).parent
    files = sorted(f for f in folder.iterdir() if f.is_file() and f.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE", "COPYRIGHT")))
    if not files:
        silent.append(f'{name}\n    {re.sub(" <[^>]*>", "", ", ".join(package["authors"])) or "Its authors"}, {package["repository"]}')
    for file in files:
        texts.setdefault(file.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip(), []).append(name)

font = (ROOT / "assets/fonts/OFL.txt").read_text(encoding="utf-8").strip()
texts[font] = ["Barlow, the typeface (OFL-1.1)"]
texts[MICROSOFT.strip()] = ["WebView2 Loader by Microsoft, which comes with webview2-com-sys (BSD-3-Clause)"]
out = ["Umbercast is free software under the GNU General Public License, version 3: see LICENSE. It is built with the work of\nothers. Their names and licences follow. Thank you!"]
for text, names in texts.items():
    out.append(f"{LINE}\n" + "\n".join(dict.fromkeys(names)) + f"\n{LINE}\n\n{text}")
if silent:
    out.append(f"{LINE}\nThese bring no text of their own, and are used under the licence that they name\n{LINE}\n\n" + "\n".join(silent))
(ROOT / "THIRD-PARTY.txt").write_text("\n\n".join(out) + "\n", encoding="utf-8", newline="\n")
print(f"{len(used) - len(data['workspace_members'])} packages, {len(texts)} texts, {len(silent)} without one", file=sys.stderr)
