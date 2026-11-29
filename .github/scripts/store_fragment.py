#!/usr/bin/env python3
"""Writes store.json: the store index entries for the module tarballs of one
release. The oshi-modules repository merges these files from every release
into its index.json.

usage: store_fragment.py <dist dir> <download base url> <published_at>
"""

import json
import sys
import tomllib
from pathlib import Path


def main() -> int:
    dist, base, published = Path(sys.argv[1]), sys.argv[2].rstrip("/"), sys.argv[3]
    manifests = {}
    for path in Path("modules").glob("*/oshi-module.toml"):
        meta = tomllib.loads(path.read_text())["module"]
        manifests[meta["id"]] = meta
    modules = {}
    for sum_file in sorted(dist.glob("*.tar.gz.sha256")):
        name = sum_file.name.removesuffix(".sha256")
        stem = name.removesuffix(".tar.gz")
        for mod_id, meta in manifests.items():
            prefix = f"{mod_id}-{meta['version']}-"
            if stem.startswith(prefix):
                target = stem.removeprefix(prefix)
                break
        else:
            continue
        digest = sum_file.read_text().split()[0]
        entry = modules.setdefault(
            mod_id,
            {
                "id": mod_id,
                "name": meta.get("name", mod_id),
                "kind": meta.get("kind", "other"),
                "description": meta.get("description", ""),
                "releases": [
                    {
                        "version": meta["version"],
                        "engine": meta.get("engine", "*"),
                        "published_at": published,
                        "artifacts": [],
                    }
                ],
            },
        )
        entry["releases"][0]["artifacts"].append(
            {"target": target, "url": f"{base}/{name}", "sha256": digest}
        )
    out = {"version": 1, "modules": sorted(modules.values(), key=lambda m: m["id"])}
    (dist / "store.json").write_text(json.dumps(out, indent=2) + "\n")
    print(json.dumps(out, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
