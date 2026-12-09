#!/bin/bash
# scripts/maintainer/live-suite.sh - run the live sandbox suite (tests/it_sandbox.rs), one test at
# a time, resumable, before a release tag.
#
# Usage: scripts/maintainer/live-suite.sh [test name ...]
#   No name: every test of tests/it_sandbox.rs. A name: only that test (repeatable).
# Needs: the variables of CONTRIBUTING.md (CREWBOARD_IT_OWNER, CREWBOARD_IT_PROJECT,
#   CREWBOARD_IT_REPO, CREWBOARD_IT_REPO2, CREWBOARD_IT_REGISTRY), a logged-in `gh`, and the sandbox board.
# Settings (optional):
#   LIVE_SUITE_DIR   where the logs and the pass markers go
#                    (default ~/.cache/crewboard-it/suite/<commit>)
#   LIVE_SUITE_MIN   the REST requests that must be left before a test starts (default 3500: the
#                    largest test uses about 2700, and a test that runs out fails with HTTP 403)
#   CARGO_TARGET_DIR as for cargo
#
# Each test gets one log file. A test that passes gets a marker for this commit, so a second run
# of the script after a stop runs only what has not passed yet: a stop costs minutes, not the
# whole suite. Before each test the script waits until the REST budget has LIVE_SUITE_MIN
# requests left (until the reset if needed) and until no other run of the suite is active on this
# host. It prints no token. Exit 0: every chosen test passed (now or in an earlier run of this
# commit). Exit 1: a test failed; its log is named. Exit 2: a setup fault (a variable, gh, git).
set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
cd "$ROOT" || exit 2

for v in CREWBOARD_IT_OWNER CREWBOARD_IT_PROJECT CREWBOARD_IT_REPO CREWBOARD_IT_REPO2 CREWBOARD_IT_REGISTRY; do
  if [ -z "${!v:-}" ]; then
    echo "live-suite: $v is not set (see CONTRIBUTING.md, Test tiers)" >&2
    exit 2
  fi
done
command -v gh >/dev/null 2>&1 || { echo "live-suite: gh is not installed" >&2; exit 2; }
commit=$(git rev-parse --short=12 HEAD) || exit 2
if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
  echo "live-suite: the checkout has changes that are not committed; the markers name a commit" >&2
  exit 2
fi
DIR=${LIVE_SUITE_DIR:-$HOME/.cache/crewboard-it/suite/$commit}
MIN=${LIVE_SUITE_MIN:-3500}
mkdir -p "$DIR" || exit 2

# the tests: the names given, or every `fn it_` of the file except the helper of the retire watcher
if [ $# -gt 0 ]; then
  tests=("$@")
else
  # a loop, not mapfile: the bash of macOS (3.2) has no mapfile
  tests=()
  while IFS= read -r name; do
    tests+=("$name")
  done < <(grep -oE '^fn it_[a-z0-9_]+' tests/it_sandbox.rs | sed 's/^fn //' |
    grep -vx 'it_exit_retire_watcher')
fi
[ ${#tests[@]} -gt 0 ] || { echo "live-suite: no test found" >&2; exit 2; }

remaining() { gh api rate_limit --jq .resources.core.remaining 2>/dev/null; }
reset_at() { gh api rate_limit --jq .resources.core.reset 2>/dev/null; }

wait_budget() {
  local left reset now
  while :; do
    left=$(remaining)
    case "$left" in '' | *[!0-9]*)
      echo "live-suite: cannot read the REST budget (gh api rate_limit)" >&2
      return 2 ;;
    esac
    [ "$left" -ge "$MIN" ] && { echo "budget: $left requests left"; return 0; }
    reset=$(reset_at); now=$(date +%s)
    echo "budget: $left left, under $MIN; waiting until the reset at $(date -r "$reset" +%H:%M:%S 2>/dev/null || date -d "@$reset" +%H:%M:%S)"
    sleep $(( reset > now ? reset - now + 30 : 60 ))
  done
}

wait_alone() {
  # the retire watcher of a run that just ended uses the same binary for a short time
  local n=0
  while pgrep -f 'deps/it_sandbox-' >/dev/null 2>&1; do
    [ $n -eq 0 ] && echo "another run of the live suite is active on this host; waiting"
    n=$((n + 1))
    [ $n -gt 60 ] && { echo "live-suite: another run is still active after 30 minutes" >&2; return 2; }
    sleep 30
  done
}

echo "live suite of $commit: ${#tests[@]} test(s); logs in $DIR"
failed=""
for t in "${tests[@]}"; do
  if [ -e "$DIR/$t.pass" ]; then
    echo "skip  $t (passed earlier on $commit)"
    continue
  fi
  wait_budget || exit 2
  wait_alone || exit 2
  echo "run   $t"
  start=$(date +%s)
  CREWBOARD_IT=1 cargo test --locked --test it_sandbox -- --ignored --exact --test-threads=1 "$t" \
    >"$DIR/$t.log" 2>&1
  rc=$?
  secs=$(( $(date +%s) - start ))
  if [ $rc -eq 0 ] && grep -q "^test $t ... ok" "$DIR/$t.log"; then
    touch "$DIR/$t.pass"
    echo "ok    $t (${secs}s)"
  else
    echo "FAIL  $t (rc=$rc, ${secs}s): $DIR/$t.log"
    failed="$failed $t"
  fi
done

if [ -n "$failed" ]; then
  echo "live suite of $commit: failed:$failed"
  exit 1
fi
echo "live suite of $commit: every test passed"
