#!/usr/bin/env bash
# Builds the image for this machine from the working tree, the same way the
# release workflow does: release binaries, UI builds, module tarballs, then
# the image.
#
# usage: docker/build-local.sh [tag]   (default oshi-engine:local)
set -euo pipefail
cd "$(dirname "$0")/.."

tag=${1:-oshi-engine:local}
arch=$(uname -m)
work=target/docker
rm -rf "$work"
mkdir -p "$work/dist"

cargo build --release --locked --workspace
.github/scripts/build_uis.sh
mkdir -p "$work/stage"
cp target/release/oshi "$work/stage/"
tar -C "$work/stage" -czf "$work/dist/oshi-$arch-linux.tar.gz" oshi
python3 .github/scripts/package_modules.py target/release "$arch-linux" "$work/dist"
docker/context.sh "$work/dist" "$work/context" "$arch"
case $arch in x86_64) docker_arch=amd64 ;; aarch64) docker_arch=arm64 ;; esac
docker build --build-arg TARGETARCH="$docker_arch" -f docker/Dockerfile -t "$tag" "$work/context"
echo "built $tag"
