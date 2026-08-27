#!/usr/bin/env bash
# Find comment edits that cleared a lint alert by swapping one word for the one
# the message suggested, and changed nothing else.
#
# Why this exists. Vocab.LLMRegister flags the right line about 95% of the time
# and names the right replacement about 52% of the time (.vale/RUNDOWN.md). A
# message that reads "Use 'contains' instead of 'carries'." therefore hands a
# reader a ready-made minimal edit that is a coin flip on the merits. Taking it
# clears the alert whether or not the sentence improved, so the alert count
# stops measuring anything. Eight of the 32 comment rewrites in this repo's own
# history are that shape, and they are the weakest eight: every one traded a
# generic transport verb for a generic containment verb.
#
# What this does NOT claim. A single-word swap is sometimes exactly right. This
# script does not decide; it separates the edits that need a human eye from the
# ones that visibly did more than clear the alert.
#
# Reads only literal swap keys. A key containing regex metacharacters is skipped,
# because its match is not a single predictable token.
#
# Usage:  .vale/wooden-fixes.sh              # working tree against HEAD
#         .vale/wooden-fixes.sh HEAD~3..HEAD # an explicit range
#
# Exits 1 when it finds candidates, so a pre-commit hook can pause on them.
set -uo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"
range="${1:-HEAD}"

# The swap list is a flat `  key: value` map by design, so awk can read it
# without a YAML parser. Regex keys are skipped, as is everything before `swap:`.
awk '
  /^swap:/ { inswap = 1; next }
  !inswap || /^[^ ]/ { next }
  {
    line = $0
    sub(/^[[:space:]]+/, "", line)
    p = index(line, ": ")
    if (p == 0) next
    k = substr(line, 1, p - 1); v = substr(line, p + 2)
    gsub(/^'"'"'|'"'"'$/, "", k)
    if (k ~ /[\\()?\[\]|]/) next          # regex key: not one predictable token
    print tolower(k) "\t" tolower(v)
  }
' .vale/styles/Vocab/LLMRegister.yml > /tmp/.wf_pairs.$$

git diff -U0 "$range" -- '*.rs' \
| awk -v pairs="/tmp/.wf_pairs.$$" '
  BEGIN {
    while ((getline l < pairs) > 0) { split(l, a, "\t"); swap[a[1]] = a[2] }
  }
  # Score the hunk just finished before moving on. Both a new file header and a
  # new hunk header end one, and the file header must flush before it reassigns
  # `file`, or the last hunk of every file is scored against the next files name.
  /^\+\+\+ b\// { flush(); file = substr($0, 7); next }
  /^@@/ { flush(); next }
  # Comment bodies only. Code changes are not this checks business.
  /^-[[:space:]]*\/\// { b[++nb] = strip($0); next }
  /^\+[[:space:]]*\/\// { a[++na] = strip($0); next }
  END { flush() }

  function strip(s) {
    sub(/^[+-][[:space:]]*/, "", s)
    sub(/^\/\/[\/!]?[[:space:]]?/, "", s)
    return s
  }
  function norm(t) { gsub(/^[^[:alnum:]]+|[^[:alnum:]-]+$/, "", t); return tolower(t) }
  function flush(   i, j, bw, aw, nbw, naw, d, x, y, hits) {
    # Lines are paired by position inside the hunk: a reworded comment keeps its
    # place, and a restructured one will not line up, which is the point.
    for (i = 1; i <= nb && i <= na; i++) {
      nbw = split(b[i], bw, /[[:space:]]+/)
      naw = split(a[i], aw, /[[:space:]]+/)
      if (nbw != naw) continue
      d = 0
      for (j = 1; j <= nbw; j++) if (bw[j] != aw[j]) { d++; x = bw[j]; y = aw[j] }
      if (d != 1) continue
      if (swap[norm(x)] != norm(y)) continue
      printf "%s\n  %s -> %s\n    - %s\n    + %s\n\n", file, norm(x), norm(y), b[i], a[i]
      hits++
    }
    found += hits
    nb = na = 0
  }
  END { if (found) exit 9 }
'
status=$?
rm -f "/tmp/.wf_pairs.$$"

if [ "$status" -eq 9 ]; then
  cat <<'MSG'
Each edit above cleared its alert by changing one word to the one the message
named, and nothing else. That is the shape of an edit made to satisfy the
checker rather than the reader. Check each one: if the sentence says no more
than it did before, the word was not the problem and the fix is to say what
actually happens, or to delete the comment.
MSG
  exit 1
fi
echo "No single-word swap edits in $range."
