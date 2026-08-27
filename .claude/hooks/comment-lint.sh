#!/usr/bin/env bash
# PostToolUse hook: lint the comments/prose in a file the agent just wrote.
#
# Reads the PostToolUse payload on stdin and takes `.tool_input.file_path` and
# `.session_id`. Exits 0 for anything that is not an existing `.rs` or `.md`
# file -- vale is only ever invoked past that check, so it never spawns on a
# write to any other kind of file. Otherwise runs vale and, if there is
# anything new to say, prints to stderr and exits 2. Exit 2 on PostToolUse does
# not block anything -- the edit has already landed -- it only surfaces stderr
# back to the agent, which is the entire point: reconsider the comment once,
# nothing is prevented.
#
# Only alerts ABOVE the committed baseline are reported, and only the first
# time a given (path, check) pair comes up in this session. Without the
# baseline, an agent asked to change one function would open a file, see forty
# alerts on comments it did not write, and spend the session rewriting them
# instead of doing the task. Without the session dedup, the same unresolved
# alert would resurface on every subsequent edit to the same file, which is
# nagging rather than a nudge to reconsider once.
set -uo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
baseline="$root/.vale/baseline.tsv"

command -v jq   >/dev/null 2>&1 || exit 0
command -v vale >/dev/null 2>&1 || exit 0

input="$(cat)"
path="$(jq -r '.tool_input.file_path // empty' <<<"$input" 2>/dev/null)"
[ -n "$path" ] || exit 0
case "$path" in *.rs|*.md) ;; *) exit 0 ;; esac
[ -f "$path" ] || exit 0

session_id="$(jq -r '.session_id // empty' <<<"$input" 2>/dev/null)"
session_id="$(printf '%s' "$session_id" | tr -cd 'A-Za-z0-9_-')"
[ -n "$session_id" ] || session_id="unknown"

# Vale resolves StylesPath relative to .vale.ini, so run from the repo root and
# address the file relatively -- the relative path is also the baseline key.
case "$path" in
  "$root"/*) rel="${path#"$root"/}" ;;
  /*)        exit 0 ;;   # outside the repo; not ours to lint
  *)         rel="$path" ;;
esac

alerts="$(cd "$root" && vale --minAlertLevel=warning --output=line "$rel" 2>/dev/null)"
[ -n "$alerts" ] || exit 0

# Session state: which (path, check) pairs this session has already been shown.
# Kept under .git/, which is local to this checkout and untracked, so it needs
# no .gitignore entry and nothing here is ever committed.
state_dir="$root/.git/claude-comment-lint"
mkdir -p "$state_dir" 2>/dev/null || exit 0
state_file="$state_dir/$session_id.tsv"
touch "$state_file" 2>/dev/null || exit 0
# Stale session files (a session that ended days ago) are cleaned up here
# rather than by a separate job, since this hook is the only thing that reads
# or writes this directory.
find "$state_dir" -maxdepth 1 -type f -mtime +7 -delete 2>/dev/null || true

# Counts per rule against the baseline, and against what this session has
# already been shown. Counts rather than line numbers because Vale 3.9.1
# reports drifting line numbers inside a run of /// comments, so a line-keyed
# baseline would go stale on any edit that shifted a doc comment. The cost of
# counting is that swapping one violation for another inside one file nets to
# zero and is not reported.
report="$(
  printf '%s\n' "$alerts" \
    | awk -F: -v rel="$rel" -v base="$baseline" -v state="$state_file" '
        BEGIN {
          while ((getline line < base) > 0) {
            if (line ~ /^#/ || line ~ /^[[:space:]]*$/) { continue }
            split(line, b, "\t")
            if (b[1] == rel) { was[b[2]] = b[3] + 0 }
          }
          while ((getline line < state) > 0) {
            if (line == "") { continue }
            seen[line] = 1
          }
        }
        { check = $4; now[check]++; text[check] = text[check] $0 "\n" }
        END {
          for (c in now) {
            key = rel "\t" c
            if (now[c] > was[c] && !(key in seen)) {
              print key >> state
              printf "%s: %d alert(s), baseline %d\n", c, now[c], was[c]
              printf "%s", text[c]
            }
          }
        }
      ' | sort
)"
[ -n "$report" ] || exit 0

# Cap: at most 5 alert lines, and roughly 300 characters of body, so a file
# with a large backlog above baseline does not fill the agent's context.
capped="$(printf '%s\n' "$report" | awk '
  /alert\(s\), baseline/ { headers++; print; next }
  { alerts++; if (alerts <= 5) print; else more++ }
  END { if (more > 0) print "(+" more " more alert(s) not shown)" }
')"
if [ "${#capped}" -gt 300 ]; then
  capped="${capped:0:300}..."
fi

{
  echo "Comment lint (new this session) on $rel:"
  echo
  printf '%s\n' "$capped"
  echo
  echo "Reconsider the comment once. Rejecting the alert and leaving the"
  echo "comment exactly as it is is as valid an outcome as rewriting it --"
  echo "take an edit only if the comment is actually wrong, not to clear the"
  echo "alert."
} >&2
exit 2
