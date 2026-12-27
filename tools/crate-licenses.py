"""Copies the licence of every crate `cargo metadata` lists on stdin into the folder given."""
import json, pathlib, shutil, sys
out = pathlib.Path(sys.argv[1])
for p in json.load(sys.stdin)["packages"]:
    if not p["source"]:
        continue
    home = pathlib.Path(p["manifest_path"]).parent
    to = out / (p["name"] + "-" + p["version"])
    to.mkdir(parents=True, exist_ok=True)
    (to / "origin.txt").write_text("{}\n{}\n".format(p["license"], p["repository"] or p["source"]))
    for f in home.iterdir():
        if f.is_file() and f.name.upper().startswith(("LICEN", "COPYING", "NOTICE", "UNLICENSE")):
            shutil.copy(f, to)
