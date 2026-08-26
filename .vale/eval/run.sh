#!/usr/bin/env bash
# Eval gate for the Incose/Vocab Vale styles.
#
# The catalogue's `example` blocks are labelled data: every exemplar carries an
# `evaluation` field of `conforming` or `nonconforming`. This script turns each
# one into a Rust comment fixture, runs Vale over all of them at once, and
# scores each implemented rule against its own exemplars while counting what it
# fires on across everyone else's.
#
# Dependencies: bash, awk, jq, vale. No YAML library -- the catalogue is
# machine-generated and its literal-scalar `text:` blocks are extracted by awk,
# so the vendored file stays the single source of truth with no derived copy to
# drift out of date.
#
# Usage:  .vale/eval/run.sh            # score and write EVAL.md
#         .vale/eval/run.sh --keep     # also leave fixtures/ in place
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"
catalogue="$root/.vale/incose_gtwr.yaml"
fixtures="$here/fixtures"
out="$here/out"

command -v vale >/dev/null || { echo "vale not on PATH" >&2; exit 1; }
command -v jq   >/dev/null || { echo "jq not on PATH" >&2; exit 1; }

rm -rf "$fixtures" "$out"
mkdir -p "$fixtures" "$out"

# ---------------------------------------------------------------------------
# 1. Fixtures, one per exemplar.
# ---------------------------------------------------------------------------
# Each exemplar becomes `<ruleid>__<nn>__<label>.rs`, its text wrapped as a `//`
# comment block. Plain `//` is used rather than `///`: Vale 3.9.1 reports
# drifting line numbers inside a run of doc comments, and a fixture whose
# reported line is wrong makes every alert harder to attribute.
awk -v dir="$fixtures" -v idxfile="$out/index.tsv" '
  # Rule ids sit at column 0 and end in a colon.
  /^qr[0-9]{4}_[a-z_]+:[[:space:]]*$/ {
    rule = substr($0, 1, length($0) - 1); n = 0; intext = 0; nlines = 0; next
  }
  rule == "" { next }

  # A literal-scalar `text:` opens a block. The threshold for its body is the
  # column of the `text` keyword itself, not the column of any leading `- `:
  # in the list form the sibling `reasoning:` key is indented past the dash, so
  # anchoring on the dash would swallow it into the body.
  /^[[:space:]]*-?[[:space:]]*text:[[:space:]]*\|[[:space:]]*$/ {
    match($0, /text:/); keyindent = RSTART - 1
    intext = 1; nlines = 0; next
  }

  intext {
    if ($0 ~ /^[[:space:]]*$/) { next }
    match($0, /[^[:space:]]/)
    if (RSTART - 1 > keyindent) {
      line = $0; sub(/^[[:space:]]+/, "", line)
      # The catalogue hard-wraps its prose at about fifty columns. That wrap is
      # typography, not content: preserving it would split "and so on" across
      # two comment lines and make qr0010 miss its own exemplar. Continuation
      # lines are rejoined, and a new line is started only where the exemplar
      # itself starts one: a dash-space list item, which separates two
      # requirement statements presented as a single exemplar.
      if (line ~ /^- / || nlines == 0) { body[++nlines] = line }
      else { body[nlines] = body[nlines] " " line }
      next
    }
    intext = 0   # not part of the body; fall through so this line is still read
  }

  # The exemplar label closes the mapping the text belongs to.
  /evaluation:/ && nlines > 0 {
    label = $0
    sub(/^.*evaluation:[[:space:]]*/, "", label)
    gsub(/[[:space:]"]/, "", label)
    if (label == "conforming" || label == "nonconforming") {
      n++
      file = sprintf("%s/%s__%02d__%s.rs", dir, rule, n, label)
      for (i = 1; i <= nlines; i++) { print "// " body[i] > file }
      print "fn fixture" n "() {}" > file
      close(file)
      printf "%s\t%s\t%s__%02d__%s.rs\n", rule, label, rule, n, label >> idxfile
    }
    nlines = 0
  }
' "$catalogue"

echo "fixtures: $(ls "$fixtures" | wc -l)"

# Every rule enabled at suggestion level, so the cross-run sees everything.
# qr0039 is markdown-only in the project config and stays off here for the same
# reason: one fixture file is not a document.
cat > "$fixtures/.vale.ini" <<INI
StylesPath = $root/.vale/styles
MinAlertLevel = suggestion
Vocab = Project
[*.rs]
BasedOnStyles = Incose, Vocab
Incose.qr0039_uniformlanguage_defineacronyms = NO
INI

# ---------------------------------------------------------------------------
# 2. One Vale run over the whole corpus.
# ---------------------------------------------------------------------------
# Scoring needs the full fixture-by-rule matrix, and a single run produces it:
# per-fixture invocations would be the same information at 100x the cost.
( cd "$fixtures" && vale --output=JSON . ) > "$out/alerts.json" 2>"$out/vale.err" || true
if ! jq -e 'type == "object"' "$out/alerts.json" >/dev/null 2>&1; then
  echo "vale produced no usable JSON:" >&2; cat "$out/vale.err" >&2; exit 1
fi

# file<TAB>check<TAB>match, one line per alert.
jq -r 'to_entries[] | .key as $f | .value[] | "\($f)\t\(.Check)\t\(.Match)"' "$out/alerts.json" \
  | sed 's#^\./##' | sort -u > "$out/alerts.tsv"

# Apply skip.tsv before scoring, and keep what was dropped so the skips stay
# visible in EVAL.md rather than quietly improving the numbers.
awk -F'\t' -v skipfile="$here/skip.tsv" -v skiplog="$out/skipped.tsv" -v pairfile="$out/skippairs.tsv" '
  BEGIN {
    while ((getline line < skipfile) > 0) {
      if (line ~ /^#/ || line ~ /^[[:space:]]*$/) { continue }
      split(line, a, "\t"); ns++; sc[ns] = a[1]; sf[ns] = a[2]; sm[ns] = a[3]
      if (a[3] == "-") { print a[1] "\t" a[2] >> pairfile }
    }
  }
  {
    for (i = 1; i <= ns; i++) {
      if ($2 == sc[i] && $1 ~ sf[i] && (sm[i] == "-" || $3 ~ sm[i])) {
        print $0 "\t" (sm[i] == "-" ? "pair" : "match") >> skiplog; next
      }
    }
    print $1 "\t" $2
  }
' "$out/alerts.tsv" | sort -u > "$out/fired.tsv"
touch "$out/skipped.tsv" "$out/skippairs.tsv"

# ---------------------------------------------------------------------------
# 3. Score each implemented rule against the labelled data.
# ---------------------------------------------------------------------------
# A rule's own nonconforming exemplars are its positives. Everything else in the
# corpus -- every conforming exemplar, and every other rule's nonconforming
# exemplars -- is a negative for it, which is the cross-run the brief asks for.
# Nonconforming exemplars of other rules are counted separately, because an
# exemplar written to violate one rule may honestly violate another too.
CHECKS="$here/checks.txt" PAIRS="$out/skippairs.tsv" awk -F'\t' '
  NR == FNR { fired[$1 "\t" $2] = 1; next }
  { rule[$3] = $1; label[$3] = $2; files[++nf] = $3 }
  END {
    # Rules implemented under Incose take their id from the filename; the two
    # Vocab rules have no catalogue exemplars and are reported as hits only.
    while ((getline line < ENVIRON["CHECKS"]) > 0) { checks[++nc] = line }
    # (check, fixture) pairs excluded from scoring entirely: neither positive
    # nor negative for that rule.
    while ((getline line < ENVIRON["PAIRS"]) > 0) {
      split(line, a, "\t"); np++; pc[np] = a[1]; pf[np] = a[2]
    }
    for (c = 1; c <= nc; c++) {
      check = checks[c]
      id = check; sub(/^Incose\./, "", id)
      tp = fn = fp_conf = fp_cross = skipped = 0
      for (i = 1; i <= nf; i++) {
        f = files[i]
        excluded = 0
        for (j = 1; j <= np; j++) { if (pc[j] == check && f ~ pf[j]) { excluded = 1 } }
        if (excluded) { skipped++; continue }
        hit = ((f "\t" check) in fired)
        own = (rule[f] == id)
        if (own && label[f] == "nonconforming")      { if (hit) tp++; else fn++ }
        else if (own && label[f] == "conforming")    { if (hit) fp_conf++ }
        else if (label[f] == "conforming")           { if (hit) fp_conf++ }
        else                                          { if (hit) fp_cross++ }
      }
      printf "%s\t%d\t%d\t%d\t%d\t%d\n", check, tp, fn, fp_conf, fp_cross, skipped
    }
  }
' "$out/fired.tsv" "$out/index.tsv" > "$out/scores.tsv"

# ---------------------------------------------------------------------------
# 4. EVAL.md
# ---------------------------------------------------------------------------
{
  echo "# Eval: Incose rules against the catalogue's own labelled exemplars"
  echo
  echo "Generated by \`.vale/eval/run.sh\`. Do not hand-edit; rerun instead."
  echo
  echo "Corpus: $(ls "$fixtures"/*.rs | wc -l) fixtures"
  echo "(\`$(grep -c 'nonconforming' "$out/index.tsv")\` nonconforming,"
  echo "\`$(grep -cv 'nonconforming' "$out/index.tsv")\` conforming),"
  echo "each an exemplar \`text\` wrapped as a \`//\` comment block."
  echo
  echo "**Positives** for a rule are its own nonconforming exemplars."
  echo "**FP (conf)** counts conforming exemplars it fired on, anywhere in the"
  echo "corpus. **FP (cross)** counts nonconforming exemplars belonging to other"
  echo "rules; those are reported apart because an exemplar written to violate"
  echo "one rule can honestly violate another, so that column is an upper bound"
  echo "on the rule's real error rate rather than a count of mistakes."
  echo
  echo "Precision and recall are computed over the strict reading"
  echo "(FP = FP conf + FP cross), which is the pessimistic one."
  echo
  echo "| rule | TP | FN | FP (conf) | FP (cross) | skipped | precision | recall | ships |"
  echo "| ---- | -- | -- | --------- | ---------- | ------- | --------- | ------ | ----- |"
  awk -F'\t' '{
    tp=$2; fn=$3; fpc=$4; fpx=$5; fp=fpc+fpx
    prec = (tp+fp) ? tp/(tp+fp) : 0
    rec  = (tp+fn) ? tp/(tp+fn) : 0
    # No alerts at all means precision is undefined, not zero; so does having
    # no scorable exemplars. Neither is grounds to disable a rule here, so both
    # defer the decision to the run over real src/, recorded in REPORT.md.
    if (tp+fp == 0) { p = "n/a (no alerts)" }      else { p = sprintf("%.2f", prec) }
    if (tp+fn == 0) { r = "n/a (no exemplars)" }   else { r = sprintf("%.2f", rec) }
    if (tp+fn == 0)      { ship = "unscored" }
    else if (tp+fp == 0) { ship = "enabled" }
    else if (prec >= 0.95) { ship = "enabled" }
    else                 { ship = "**disabled**" }
    printf "| `%s` | %d | %d | %d | %d | %d | %s | %s | %s |\n", $1, tp, fn, fpc, fpx, $6, p, r, ship
  }' "$out/scores.tsv"
  echo
  echo "\`ships: disabled\` means the rule is listed with \`= NO\` in \`.vale.ini\`"
  echo "for \`[*.rs]\`. Precision below 0.95 is not a reason to tune a regex until"
  echo "it memorises these fixtures; it is a reason to disable the rule and say so."
  echo
  echo "\`ships: unscored\` means the corpus left nothing to score the rule"
  echo "against -- every one of its exemplars was skipped:n/a -- so the decision"
  echo "was made from the run over real \`src/\` instead. See REPORT.md."
  echo
  echo "## Rules with no exemplars to score against"
  echo
  echo "The \`Vocab\` rules are not derived from the catalogue and have no labelled"
  echo "data here. Their corpus-wide hit counts, enumerated from the style directory"
  echo "so a rule added later is not silently left out of this report:"
  echo
  for f in "$root"/.vale/styles/Vocab/*.yml; do
    v="Vocab.$(basename "$f" .yml)"
    echo "- \`$v\`: $(grep -c "	$v\$" "$out/fired.tsv" || true) fixtures"
  done
  echo
  echo "## skipped:n/a"
  echo
  echo "Alerts dropped before scoring as artefacts of the requirements register,"
  echo "per \`.vale/eval/skip.tsv\`. These are not counted as TP, FP, or FN."
  echo
  if [ -s "$out/skipped.tsv" ]; then
    echo "| check | dropped | distinct matches |"
    echo "| ----- | ------- | ---------------- |"
    awk -F'\t' '{ n[$2]++; seen[$2 "\t" $3] = 1 }
                 END { for (c in n) {
                         d = 0
                         for (k in seen) { split(k, a, "\t"); if (a[1] == c) { d++ } }
                         printf "| `%s` | %d | %d |\n", c, n[c], d
                       } }' "$out/skipped.tsv" | sort
    echo
    grep -v -e '^#' -e '^[[:space:]]*$' "$here/skip.tsv" \
      | awk -F'\t' '{ if ($3 == "-") { w = "whole fixtures matching `" $2 "`" }
                       else { w = "matches of `" $3 "`" }
                       printf "- `%s`, %s\n\n  %s\n\n", $1, w, $4 }'
  else
    echo "None."
  fi
} > "$here/EVAL.md"

echo "wrote $here/EVAL.md"
[ "${1:-}" = "--keep" ] || rm -rf "$fixtures"
