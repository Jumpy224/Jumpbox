#!/usr/bin/env bash
# Decide how much of android.yml to run. Prints full=yes|no and phones=<list>.
set -euo pipefail
all='["28","29","36"]'
say() { echo "full=$1"; echo "phones=$2"; echo "full=$1 phones=$2" >&2; }

# Has this exact commit been through every phone, in a run where everything passed?
passed() {
  local run names
  for run in $(gh api "repos/$GITHUB_REPOSITORY/actions/workflows/android.yml/runs?head_sha=$GITHUB_SHA&status=success" -q '.workflow_runs[].id'); do
    names=$(gh api "repos/$GITHUB_REPOSITORY/actions/runs/$run/jobs" -q '[.jobs[]|select(.conclusion=="success").name]|sort|join(",")')
    [[ $names == *"test (28),test (29),test (36)"* ]] && return 0
  done
  return 1
}

version() { git show "$1:Cargo.toml" 2>/dev/null | sed -n 's/^version = "\(.*\)"/\1/p' | head -1; }

if [ "${RELEASE:-}" = true ]; then
  if passed; then say yes '["passed"]'; else say yes "$all"; fi
elif [ "$EVENT" != push ]; then
  say yes "$all"
elif [ "$(version HEAD)" != "$(version "${BEFORE:-none}")" ]; then
  say yes "$all" # about to be released
else
  say no '["36"]'
fi
