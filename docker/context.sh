#!/usr/bin/env bash
# Lays out the image build context from release archives.
#
# usage: docker/context.sh <dist dir> <out dir> [arch...]
#
# <dist dir> holds what the release workflow builds: oshi-<arch>-linux.tar.gz
# and the module tarballs with their .sha256 files. For each arch
# (x86_64, aarch64; default both) this writes <out>/<docker arch>/oshi and
# <out>/<docker arch>/store/ with the modules for that arch, the `any`
# modules and an index.json that points at them by relative path.
set -euo pipefail
cd "$(dirname "$0")/.."

dist=$(realpath "$1")
out=$2
shift 2
arches=("$@")
[ ${#arches[@]} -gt 0 ] || arches=(x86_64 aarch64)

for arch in "${arches[@]}"; do
  case $arch in
    x86_64) docker_arch=amd64 ;;
    aarch64) docker_arch=arm64 ;;
    *) echo "unknown arch $arch" >&2; exit 1 ;;
  esac
  dir=$out/$docker_arch
  rm -rf "$dir"
  mkdir -p "$dir/store"
  # The archive holds only the binary, as `./oshi` (release) or `oshi`.
  tar -xzf "$dist/oshi-$arch-linux.tar.gz" -C "$dir"
  [ -x "$dir/oshi" ] || { echo "no oshi binary in oshi-$arch-linux.tar.gz" >&2; exit 1; }
  for f in "$dist"/*-"$arch"-linux.tar.gz "$dist"/*-any.tar.gz; do
    [ -e "$f" ] || continue
    case $(basename "$f") in oshi-*) continue ;; esac
    cp "$f" "$f.sha256" "$dir/store/"
  done
  python3 .github/scripts/store_fragment.py "$dir/store" . "$(date -u +%Y-%m-%dT%H:%M:%SZ)" > /dev/null
  mv "$dir/store/store.json" "$dir/store/index.json"
  rm -f "$dir/store/"*.sha256
  echo "$dir: $(ls "$dir/store" | wc -l) files in the bundled store"
done
