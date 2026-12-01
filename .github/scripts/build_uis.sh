#!/usr/bin/env bash
# Builds every web UI: frontend/ (the settings module) and each
# modules/<id>/web that has a package.json. Each build writes the ui/
# directory of its module; afterwards the manifest's [ui] entry must exist.
set -euo pipefail
cd "$(dirname "$0")/../.."

# web-shared has the packages the shared avatar renderer imports.
echo "::group::npm ci in web-shared"
(cd web-shared && npm ci)
echo "::endgroup::"

built=()
build() {
  local src=$1 module=$2
  echo "::group::npm build in $src"
  (cd "$src" && npm ci && npm run build)
  echo "::endgroup::"
  built+=("$module")
}

build frontend modules/settings
for web in modules/*/web; do
  [ -f "$web/package.json" ] || continue
  build "$web" "$(dirname "$web")"
done

status=0
for dir in "${built[@]}"; do
  entry=$(python3 -c 'import sys, tomllib; m = tomllib.load(open(sys.argv[1], "rb")); print(m.get("ui", {}).get("entry", ""))' "$dir/oshi-module.toml")
  if [ -n "$entry" ] && [ ! -f "$dir/$entry" ]; then
    echo "$dir: $entry is missing after the build" >&2
    status=1
  fi
done
exit $status
