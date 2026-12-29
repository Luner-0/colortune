"""Writes THIRD-PARTY-LICENSES.txt: the licence texts of everything that ends up in colortune.exe.

Run it after changing dependencies: python tools/licenses.py
"""
import json, re, subprocess, sys
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TARGET = "x86_64-pc-windows-msvc"
ALLOWED = {"MIT", "Apache-2.0", "0BSD", "BSD-2-Clause", "BSD-3-Clause", "BSL-1.0", "ISC", "Zlib", "Unlicense", "Unicode-3.0", "OFL-1.1", "Ubuntu-font-1.0"}
FILE = re.compile(r"(un)?licen[sc]e|copying|notice|copyright", re.I)
# Published without a licence file: take the text from the project's repository, saved in tools/licenses/.
MISSING = {
    r"accesskit.*": ["accesskit.txt"], r"(egui.*|eframe|ecolor|emath|epaint)": ["egui.txt"],
    r"clipboard-win": ["clipboard-win.txt"], r"profiling": ["profiling.txt"], r"spirv": ["apache-2.0.txt"],
}

def allowed(expr):
    """Can the licence expression be met with ALLOWED licences alone?"""
    expr = expr.replace("/", " OR ")
    words = re.sub(r"[\w.\-]+", lambda m: {"AND": "and", "OR": "or"}.get(m[0], str(m[0] in ALLOWED)), expr)
    return eval(words, {"__builtins__": {}})  # only True, False, and, or and brackets are left

def main():
    meta = json.loads(subprocess.check_output(["cargo", "metadata", "--locked", "--format-version=1", "--filter-platform", TARGET], cwd=ROOT))
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    seen, todo = set(), [meta["resolve"]["root"]]
    while todo:
        if (i := todo.pop()) in seen: continue
        seen.add(i)
        todo += [d["pkg"] for d in nodes[i]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
    seen.remove(meta["resolve"]["root"])

    texts, listing, problems = defaultdict(list), [], []
    for p in sorted((packages[i] for i in seen), key=lambda p: (p["name"], p["version"])):
        name, folder = f'{p["name"]} {p["version"]}', Path(p["manifest_path"]).parent
        listing.append(f'{name} ({p["license"]}) {p["repository"] or ""}'.rstrip())
        if not allowed(p["license"] or ""): problems.append(f'{name}: check the licence "{p["license"]}"')
        files = [f for f in folder.iterdir() if f.is_file() and FILE.search(f.name)]
        files += [f for d in folder.iterdir() if d.is_dir() and FILE.match(d.name) for f in d.iterdir() if f.is_file()]
        files += folder.glob("fonts/*.txt")
        if not any(f.parent == folder or f.parent.name != "fonts" for f in files):
            files += [ROOT / "tools/licenses" / f for pat, fs in MISSING.items() if re.fullmatch(pat, p["name"]) for f in fs]
        if not files: problems.append(f"{name}: no licence text found")
        for f in sorted(files, key=lambda f: f.as_posix()): # same order on every system
            text = "\n".join(l.rstrip() for l in f.read_text("utf-8", "replace").replace("\f", "\n").splitlines()).strip()
            label = f"{name}, {f.name}" if f.parent.name == "fonts" else name
            if label not in texts[text]: texts[text].append(label)
    if problems: sys.exit("\n".join(problems))

    line = "=" * 80
    out = ["ColorTune includes the software below, and the Rust standard library (MIT OR Apache-2.0,", "https://github.com/rust-lang/rust, copyright The Rust Project Developers).",
           "Their licence texts follow the list.", "", *listing]
    for text, users in texts.items():
        out += ["", line, "Used by: " + ", ".join(users), line, "", text]
    (ROOT / "THIRD-PARTY-LICENSES.txt").write_text("\n".join(out) + "\n", "utf-8", newline="\n")
    print(f"{len(listing)} packages, {len(texts)} texts")

main()
