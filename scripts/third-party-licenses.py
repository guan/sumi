"""Writes the license texts of every crate in the app, which must ship with the binary.

Usage: third-party-licenses.py <target triple> <output file>
"""

import json
import pathlib
import subprocess
import sys

target, output = sys.argv[1:]


def cargo(*args):
    return subprocess.run(
        ["cargo", *args, "--locked"], check=True, capture_output=True, encoding="utf-8"
    ).stdout


tree = cargo("tree", "-e", "normal", "--prefix", "none", "--target", target, "-f", "{p}")
used = {tuple(line.split()[:2]) for line in tree.splitlines() if line}
packages = json.loads(cargo("metadata", "--format-version", "1"))["packages"]

# Many crates share the same text, so print each text once.
crates_by_text = {}
for package in packages:
    if package["source"] is None or (package["name"], "v" + package["version"]) not in used:
        continue
    folder = pathlib.Path(package["manifest_path"]).parent
    files = [
        path
        for path in sorted(folder.iterdir())
        if path.is_file()
        and path.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE"))
    ]
    texts = [path.read_text(encoding="utf-8", errors="replace").strip() for path in files]
    name = f"{package['name']} {package['version']} ({package['license']})"
    if not texts:
        texts = ["No license text in the package. See " + (package["repository"] or "crates.io")]
    for text in texts:
        crates_by_text.setdefault(text, []).append(name)

sections = ["Sumi includes the following software.\n"]
for text, crates in crates_by_text.items():
    sections.append("\n".join(crates) + "\n\n" + text + "\n")
pathlib.Path(output).write_text(("\n" + "=" * 80 + "\n\n").join(sections), encoding="utf-8")
print(f"{output}: {len(used) - 1} crates")
