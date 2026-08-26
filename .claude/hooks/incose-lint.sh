#!/usr/bin/env bash
# PostToolUse hook: lint the comments in a Rust file the agent just wrote.
#
# Reads the PostToolUse payload on stdin and takes `.tool_input.file_path`.
# Exits 0 for anything that is not an existing `.rs` file. Otherwise runs Vale
# and, if there is anything to say, prints to stderr and exits 2 -- exit 2 is
# what returns the diagnostics to the agent, where exit 1 would silently do
# nothing.
#
# OFF unless INCOSE_LINT_HOOK=1 is set in the environment.
#
# Only alerts ABOVE the committed baseline are reported. Without that, an agent
# asked to change one function would open a file, see forty alerts on comments
# it did not write, and spend the session rewriting them instead of doing the
# task. Regenerate the baseline with .claude/hooks/incose-baseline.sh after
# deliberately fixing comments.
set -uo pipefail

[ "${INCOSE_LINT_HOOK:-}" = "1" ] || exit 0

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
baseline="$root/.vale/baseline.tsv"

command -v jq   >/dev/null 2>&1 || exit 0
command -v vale >/dev/null 2>&1 || exit 0

path="$(jq -r '.tool_input.file_path // empty' 2>/dev/null)"
[ -n "$path" ] || exit 0
case "$path" in *.rs) ;; *) exit 0 ;; esac
[ -f "$path" ] || exit 0

# Vale resolves StylesPath relative to .vale.ini, so run from the repo root and
# address the file relatively -- the relative path is also the baseline key.
case "$path" in
  "$root"/*) rel="${path#"$root"/}" ;;
  /*)        exit 0 ;;   # outside the repo; not ours to lint
  *)         rel="$path" ;;
esac

alerts="$(cd "$root" && vale --minAlertLevel=error --output=line "$rel" 2>/dev/null)"
[ -n "$alerts" ] || exit 0

# Counts per rule, compared against the baseline for this file. Counts rather
# than line numbers because Vale 3.9.1 reports drifting line numbers inside a
# run of /// comments, so a line-keyed baseline would go stale on any edit that
# shifted a doc comment. The cost of counting is that swapping one violation for
# another inside one file nets to zero and is not reported.
report="$(
  printf '%s\n' "$alerts" \
    | awk -F: -v rel="$rel" -v base="$baseline" '
        BEGIN {
          while ((getline line < base) > 0) {
            if (line ~ /^#/ || line ~ /^[[:space:]]*$/) { continue }
            split(line, b, "\t")
            if (b[1] == rel) { was[b[2]] = b[3] + 0 }
          }
        }
        { check = $4; now[check]++; text[check] = text[check] $0 "\n" }
        END {
          for (c in now) {
            if (now[c] > was[c]) {
              printf "%s: %d alert(s), baseline %d\n", c, now[c], was[c]
              printf "%s", text[c]
            }
          }
        }
      ' | sort
)"
[ -n "$report" ] || exit 0

{
  echo "Comment lint (INCOSE-derived Vale rules) on $rel:"
  echo
  printf '%s\n' "$report"
  echo
  echo "These are above the committed baseline, so they are in comments this"
  echo "session wrote. Fix the comment, or if the alert is wrong for this code,"
  echo "say so rather than rewording around the checker."
} >&2
exit 2
