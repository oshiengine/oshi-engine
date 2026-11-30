#!/usr/bin/env python3
"""Packages every module under modules/ as a store tarball.

usage: package_modules.py <cargo target dir> <arch-os> <out dir>

A module whose [entry] command is a binary in the cargo target dir becomes
<id>-<version>-<arch-os>.tar.gz. A module without a built binary (scripts,
UI-only modules without [entry]) becomes <id>-<version>-any.tar.gz; the
caller should then build it on one runner only. A module with [ui] must
have its entry file built first (.github/scripts/build_uis.sh: frontend/
for settings, modules/<id>/web for the others). UI sources in web/ are not
packaged; a UI module with neither web/ nor a built entry is skipped. Each
tarball gets a .sha256 file next to it.
"""

import hashlib
import shutil
import sys
import tarfile
import tomllib
from pathlib import Path

SKIP = {"src", "web", "target", "node_modules", "Cargo.toml", "Cargo.lock", ".gitignore"}


def sha256(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def main() -> int:
    target_dir, arch, out = Path(sys.argv[1]), sys.argv[2], Path(sys.argv[3])
    only_native = "--native-only" in sys.argv
    out.mkdir(parents=True, exist_ok=True)
    for manifest_path in sorted(Path("modules").glob("*/oshi-module.toml")):
        mod_dir = manifest_path.parent
        manifest = tomllib.loads(manifest_path.read_text())
        meta = manifest["module"]
        command = manifest.get("entry", {}).get("command", "")
        binary = target_dir / command if command else None
        native = binary is not None and binary.is_file()
        if only_native and not native:
            continue
        ui = manifest.get("ui")
        if ui and not (mod_dir / ui["entry"]).is_file():
            # A UI module whose source is not in the tree yet is left out.
            if not native and not command and not (mod_dir / "web").is_dir() and mod_dir.name != "settings":
                print(f"{meta['id']}: no web/ source and no {ui['entry']}, skipped", file=sys.stderr)
                continue
            print(f"{meta['id']}: {ui['entry']} is missing, build the UI first", file=sys.stderr)
            return 1
        ext = manifest.get("extension") or {}
        listed = [t["css"] for t in ext.get("themes", [])] + [x["file"] for x in ext.get("stickers", [])]
        missing = [f for f in listed if not (mod_dir / f).is_file()]
        if missing:
            print(f"{meta['id']}: {', '.join(missing)} missing", file=sys.stderr)
            return 1
        target = arch if native else "any"
        stage = out / "stage" / meta["id"]
        if stage.exists():
            shutil.rmtree(stage)
        stage.mkdir(parents=True)
        if native:
            shutil.copy2(manifest_path, stage / "oshi-module.toml")
            shutil.copy2(binary, stage / command)
        else:
            for item in mod_dir.iterdir():
                if item.name in SKIP:
                    continue
                dest = stage / item.name
                if item.is_dir():
                    shutil.copytree(item, dest, ignore=shutil.ignore_patterns(*SKIP))
                else:
                    shutil.copy2(item, dest)
        name = f"{meta['id']}-{meta['version']}-{target}.tar.gz"
        tarball = out / name
        with tarfile.open(tarball, "w:gz") as tar:
            for item in sorted(stage.iterdir()):
                tar.add(item, arcname=item.name)
        (out / f"{name}.sha256").write_text(f"{sha256(tarball)}  {name}\n")
        print(name)
    shutil.rmtree(out / "stage", ignore_errors=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
