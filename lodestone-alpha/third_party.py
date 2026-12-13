"""Lists the crates a package is built from, with their licences.

Reads `cargo metadata` JSON on stdin and prints, for the package named on the
command line, every crate in its normal (not dev or build) dependency graph:
name, version, licence and repository.
"""

import json
import sys


def main() -> None:
    root_name = sys.argv[1]
    meta = json.load(sys.stdin)
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    root = next(p["id"] for p in meta["packages"] if p["name"] == root_name)
    seen, todo = set(), [root]
    while todo:
        pid = todo.pop()
        if pid in seen:
            continue
        seen.add(pid)
        for dep in nodes[pid]["deps"]:
            if any(k["kind"] in (None, "normal") for k in dep["dep_kinds"]):
                todo.append(dep["pkg"])
    print(f"Crates compiled into {root_name}, with the licences their authors declare.\n")
    for p in sorted((packages[i] for i in seen), key=lambda p: (p["name"], p["version"])):
        licence = p.get("license") or "see " + (p.get("license_file") or "the crate")
        print(f"{p['name']} {p['version']}: {licence}  {p.get('repository') or ''}".rstrip())


if __name__ == "__main__":
    main()
