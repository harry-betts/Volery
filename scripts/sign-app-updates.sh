#!/usr/bin/env bash
# Writes <dir>/latest.json, which the desktop apps update themselves from: each
# platform's download with a minisign signature (Tauri's updater requires one)
# and Volery's post-quantum signature. Run by the release workflow.
#
#   sign-app-updates.sh <dir with the bundles> <version> <tauri cli> <volery-release>
#
# Reads TAURI_SIGNING_PRIVATE_KEY and VOLERY_APP_UPDATE_KEY from the environment.
# VOLERY_DOWNLOAD_BASE overrides where the files are served from (for testing).
set -euo pipefail
dir=$1 version=$2 tauri=$3 signer=$4
base=${VOLERY_DOWNLOAD_BASE:-https://github.com/harry-betts/Volery/releases/download/v$version}
export TAURI_SIGNING_PRIVATE_KEY_PASSWORD=${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-}

key=$(mktemp)
trap 'rm -f "$key"' EXIT
printf '%s' "$VOLERY_APP_UPDATE_KEY" > "$key"

platforms='{}'
add() { # target, file name
  local target=$1 name=$2 file=$dir/$2
  if [ ! -f "$file" ]; then
    echo "no $name: $target won't be offered this update" >&2
    return
  fi
  "$tauri" signer sign "$file" >/dev/null
  local pq
  pq=$("$signer" sign-app "$key" "$version" "$target" "$file")
  platforms=$(jq --arg t "$target" --arg url "$base/$name" --rawfile sig "$file.sig" --arg pq "$pq" \
    '.[$t] = {url: $url, signature: $sig, volery_signature: $pq}' <<<"$platforms")
}
add linux-x86_64 "Volery_${version}_amd64.AppImage"
add darwin-aarch64 "Volery_${version}_aarch64.app.tar.gz"
add windows-x86_64 "Volery_${version}_x64-setup.exe"

[ "$platforms" != '{}' ] || { echo "error: no desktop bundles to sign" >&2; exit 1; }
jq -n --arg version "$version" --argjson platforms "$platforms" '{version: $version, platforms: $platforms}' > "$dir/latest.json"
echo "Wrote $dir/latest.json for: $(jq -r '.platforms | keys | join(", ")' "$dir/latest.json")"
