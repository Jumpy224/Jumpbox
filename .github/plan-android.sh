#!/usr/bin/env bash
# Decide how much of android.yml to run. Prints full=yes|no, phones=<list> and parts=<list>.
set -euo pipefail
all='["28","29","36"]'
say() { printf 'full=%s\nphones=%s\nparts=%s\n' "$1" "$2" "$3"; }

# Has this exact commit been through every phone and part, in a run where everything passed?
passed() {
  local run names want ok
  for run in $(gh api "repos/$GITHUB_REPOSITORY/actions/workflows/android.yml/runs?head_sha=$GITHUB_SHA" -q '.workflow_runs[]|select(.conclusion=="success").id'); do
    names=$(gh api "repos/$GITHUB_REPOSITORY/actions/runs/$run/jobs?per_page=100" -q '.jobs[]|select(.conclusion=="success").name')
    ok=yes
    for want in "test ("{28,29,36}", "{1,2,3}")"; do
      grep -qxF "$want" <<< "$names" || ok=no
    done
    [ $ok = no ] || return 0
  done
  return 1
}

version() { git show "$1:Cargo.toml" 2>/dev/null | sed -n 's/^version = "\(.*\)"/\1/p' | head -1; }

if [ "${RELEASE:-}" = true ]; then
  if passed; then say yes '["passed"]' '[1]'; else say yes "$all" '[1,2,3]'; fi
elif [ "$EVENT" != push ]; then
  say yes "$all" '[1,2,3]'
elif [ "$(version HEAD)" != "$(version "${BEFORE:-none}")" ]; then
  say yes "$all" '[1,2,3]' # about to be released
else
  say no '["36"]' '[1,2]'
fi
