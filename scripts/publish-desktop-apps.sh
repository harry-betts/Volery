#!/usr/bin/env bash
# Adds each desktop app to the release as soon as its build job finishes, so a
# slow or missing runner for one platform doesn't hold up the others. Run by
# the release workflow once the release exists.
#
#   publish-desktop-apps.sh <version> <tauri cli> <volery-release>
#
# With SIGNED=true it also rewrites latest.json (what the apps update
# themselves from) after each platform, listing the platforms published so far.
# Fails at the end if a platform didn't build, so "Re-run failed jobs" retries
# that build and this.
set -euo pipefail
version=$1 tauri=$2 signer=$3
repo=$GITHUB_REPOSITORY run=$GITHUB_RUN_ID attempt=$GITHUB_RUN_ATTEMPT tag=$GITHUB_REF_NAME
poll=${POLL_SECONDS:-20}

out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
pending=(Linux macOS Windows)
failed=()

publish() { # platform
  local dl=$out/dl
  rm -rf "$dl"
  gh run download "$run" -R "$repo" -n "desktop-$1" -D "$dl" || return 1
  gh release upload "$tag" "$dl"/* --clobber -R "$repo" || return 1
  mv "$dl"/* "$out"/
  if [ "${SIGNED:-false}" = true ]; then
    "$(dirname "$0")/sign-app-updates.sh" "$out" "$version" "$tauri" "$signer" || return 1
    gh release upload "$tag" "$out/latest.json" --clobber -R "$repo" || return 1
  fi
}

while [ ${#pending[@]} -gt 0 ]; do
  if ! jobs=$(gh api --paginate "repos/$repo/actions/runs/$run/attempts/$attempt/jobs" -q '.jobs[] | "\(.name)\t\(.status)\t\(.conclusion)"'); then
    sleep "$poll"
    continue
  fi
  waiting=()
  for p in "${pending[@]}"; do
    state=$(awk -F '\t' -v n="Desktop app ($p)" '$1 == n { print $2 " " $3 }' <<<"$jobs")
    case $state in
      "completed success")
        echo "== $p is built, publishing"
        publish "$p" || { echo "::error::Couldn't publish the $p app."; failed+=("$p"); }
        ;;
      "completed "*)
        echo "::error::The $p app didn't build (${state#completed })."
        failed+=("$p")
        ;;
      *) waiting+=("$p") ;;
    esac
  done
  pending=(${waiting[@]+"${waiting[@]}"})
  if [ ${#pending[@]} -gt 0 ]; then sleep "$poll"; fi
done

if [ ${#failed[@]} -gt 0 ]; then
  echo "Not published: ${failed[*]}. Re-run the failed jobs to try again."
  exit 1
fi
