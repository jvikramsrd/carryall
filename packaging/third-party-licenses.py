#!/usr/bin/env python3
"""Write THIRD-PARTY-LICENSES.txt: the licences of every library inside the Windows and Linux programs.

    python3 packaging/third-party-licenses.py           # after changing dependencies
    python3 packaging/third-party-licenses.py --check   # fails when the file is out of date (CI)
"""
import json, pathlib, re, subprocess, sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "THIRD-PARTY-LICENSES.txt"
TARGETS = ["x86_64-unknown-linux-gnu", "x86_64-unknown-linux-musl", "x86_64-pc-windows-msvc"]
NAME = re.compile(r"^(licen[cs]e|copying|copyright|notice|unlicense|ofl|ufl)|licen[cs]e.*\.txt$", re.I)


def shipped():
    """Libraries that end up in a program: not build tools, procedural macros or test helpers."""
    found = {}
    for target in TARGETS:
        m = json.loads(subprocess.check_output(["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target], cwd=ROOT))
        packages = {p["id"]: p for p in m["packages"]}
        nodes = {n["id"]: n for n in m["resolve"]["nodes"]}
        root = m["resolve"]["root"]
        todo, seen = [root], set()
        while todo:
            i = todo.pop()
            if i in seen or any("proc-macro" in t["kind"] for t in packages[i]["targets"]):
                continue
            seen.add(i)
            todo += [d["pkg"] for d in nodes[i]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
        found.update({(packages[i]["name"], packages[i]["version"]): packages[i] for i in seen - {root}})
    return [found[k] for k in sorted(found)]


def texts(package):
    base = pathlib.Path(package["manifest_path"]).parent
    files = [f for f in base.iterdir() if f.is_file() and NAME.search(f.name)]
    files += [f for f in (base / "LICENSES", base / "licenses", base / "fonts") if f.is_dir() for f in f.glob("*.txt")]
    # the C library inside zstd-sys has its own
    files += [f for f in (base / "zstd" / "LICENSE",) if f.is_file()]
    if package["license_file"]:
        files.append(base / package["license_file"])
    for f in sorted(set(files)):
        yield "\n".join(l.rstrip() for l in f.read_text("utf-8", "replace").replace("\f", "").splitlines()).strip()


def build():
    packages, groups, bare = shipped(), {}, []
    for p in packages:
        label = f"{p['name']} {p['version']}"
        mine = [t for t in texts(p) if t]
        for t in mine:
            who = groups.setdefault(" ".join(t.split()), (t, []))[1]
            if label not in who:
                who.append(label)
        if not mine:
            bare.append((label, p))
    out = ["Carryall contains the libraries below. Each stays under its own licence; the texts follow the list.",
           "The source code of each one is at the address beside it.", ""]
    for p in packages:
        out.append(f"{p['name']} {p['version']}  ({p['license'] or 'see its text'})  {p['repository'] or 'https://crates.io/crates/' + p['name']}")
    if bare:
        out += ["", "These come without a licence file. Their authors state this (the texts of these licences are below):"]
        out += [f"{label}: {p['license']}" + (f", by {', '.join(re.sub(r' *<[^>]*>', '', a) for a in p['authors'])}" if p["authors"] else "") for label, p in bare]
    out += ["", "The Rust standard library is also inside: MIT OR Apache-2.0, https://github.com/rust-lang/rust"]
    for text, who in groups.values():
        out += ["", "=" * 100, "For: " + ", ".join(who), "=" * 100, "", text]
    return "\n".join(out) + "\n"


new = build()
if "--check" in sys.argv:
    if not OUT.exists() or OUT.read_text("utf-8") != new:
        sys.exit("THIRD-PARTY-LICENSES.txt is out of date. Run: python3 packaging/third-party-licenses.py")
    print("THIRD-PARTY-LICENSES.txt is up to date")
else:
    OUT.write_text(new, "utf-8", newline="\n")
    print(f"{OUT.name}: {len(new) // 1024} KB")
