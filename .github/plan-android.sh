#!/usr/bin/env bash
# Decide how much of android.yml to run. Prints full=yes|no, phones=<list> and parts=<list>.
set -euo pipefail
all='["28","29","36"]'
say() { printf 'full=%s\nphones=%s\nparts=%s\n' "$1" "$2" "$3"; }

# Everything that ends up in the Android app or decides how it's tested, except the version number.
code=(android src/shared.rs src/shield.rs src/release.rs src/recon.rs src/vault.rs src/secrets.rs src/ui/page.js src/ui/login.js src/ui/fill.js assets/update.pub tools/make_manifest.py .github/workflows/android.yml)

# Has the same code been through every phone and part, in a run where everything passed?
passed() {
  local run sha names want ok
  while read -r run sha; do
    git merge-base --is-ancestor "$sha" HEAD 2>/dev/null && git diff --quiet "$sha" HEAD -- "${code[@]}" || continue
    names=$(gh api "repos/$GITHUB_REPOSITORY/actions/runs/$run/jobs?per_page=100" -q '.jobs[]|select(.conclusion=="success").name')
    ok=yes
    for want in "test ("{28,29,36}", "{1,2,3}")"; do
      grep -qxF "$want" <<< "$names" || ok=no
    done
    if [ $ok = yes ]; then echo "Already tested in run $run" >&2; return 0; fi
  done < <(gh api "repos/$GITHUB_REPOSITORY/actions/workflows/android.yml/runs?per_page=50" -q '.workflow_runs[]|select(.conclusion=="success")|"\(.id) \(.head_sha)"')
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
  say no '["36"]' '[1,2,3]'
fi
