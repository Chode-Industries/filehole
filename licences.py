#!/usr/bin/env python3
"""Writes the licence texts of everything built into the programs to the file you name. Run it after `cargo fetch`."""
import json, pathlib, re, subprocess, sys
meta = json.loads(subprocess.run(["cargo", "metadata", "--format-version", "1", "--locked"], check=True, capture_output=True).stdout)
ours, nodes = set(meta["workspace_members"]), {n["id"]: n for n in meta["resolve"]["nodes"]}
seen, todo = set(), list(ours)
while todo:
    at = todo.pop()
    if at in seen: continue
    seen.add(at)
    todo += [d["pkg"] for d in nodes[at]["deps"] if any(k["kind"] != "dev" for k in d["dep_kinds"])]
texts, names = {}, []
for p in sorted((p for p in meta["packages"] if p["id"] in seen - ours), key=lambda p: p["name"]):
    home = pathlib.Path(p["manifest_path"]).parent
    files = [f for f in sorted(home.rglob("*")) if f.is_file() and f.suffix not in (".rs", ".py") and re.match(r"(licen[cs]e|copying|notice|copyright|unlicense|ofl|ufl)", f.name, re.I)]
    names.append(f"{p['name']} {p['version']}  {p['license'] or 'see its text'}  {p['repository'] or 'https://crates.io/crates/' + p['name']}" + ("" if files else f"  by {', '.join(p['authors']) or 'its authors'}, without a text of its own: the general one is below"))
    for f in files: texts.setdefault(f.read_text("utf-8", "replace").strip().replace("\r\n", "\n"), []).append(f"{p['name']} {p['version']}")
here = pathlib.Path(__file__).parent
for f, who in [("window/src/art/Inter-OFL.txt", "The Inter typeface"), ("LICENSE-APACHE", "Apache 2.0, the general text"), ("LICENSE-MIT", "MIT, the general text, here with our own name")]: texts.setdefault((here / f).read_text("utf-8").strip(), []).append(who)
with open(sys.argv[1], "w", encoding="utf-8", newline="\n") as out:
    out.write("What File Hole and Pump Wagon are built with, besides our own code. Source of each package: crates.io, under the name and version given.\n\n" + "\n".join(names) + "\n")
    for t, who in texts.items(): out.write("\n" + "=" * 100 + "\n" + ", ".join(who) + "\n\n" + t + "\n")
print(len(names), "packages,", len(texts), "texts")
