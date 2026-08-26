# INCOSE-derived Vale style + Claude Code comment hook

Branch: `claude/incose-vale-comment-lint-hnutpv`. The task named
`feat/incose-comment-lint`; this session was pinned to the branch above, so that
is where the work is. No existing source comment was changed -- `git diff` over
`src/`, `tests/` and `examples/` across these commits is empty.

## Phase 0 -- the catalogue

Fetched with `curl -sL` (WebFetch was not tried first: the raw gist is a
plain-text blob and curl preserves it byte-for-byte, where a markdown conversion
would not).

```
url    https://gist.githubusercontent.com/lmmx/4d04681b50e306b4a19162e3a9ce318d/raw/db8b08adfd5c1b0de53acbd1b592daa93e4d2a3e/gistfile1.txt
sha256 2a0e45d7c4731cb6b5defe98a96944a6d27aedf357620c603b71c35e541f409a
bytes  181466
rules  44
```

Vendored to `.vale/incose_gtwr.yaml` under a provenance header. The header says
the file must not be hand-edited, so re-fetching and comparing the hash stays a
valid drift check.

## Phase 1 -- triage

Full reasoning per rule in `.vale/TRIAGE.md`; every one of the 44 ids appears
there exactly once, verified mechanically against the parsed YAML.

| bucket      | count | ids |
| ----------- | ----- | --- |
| `vale`      | 14    | qr0005, 0007, 0008, 0009, 0010, 0011, 0014, 0017, 0020, 0026, 0028, 0034, 0036, 0037 |
| `judgement` | 9     | qr0002, 0012, 0013, 0015, 0019, 0024, 0025, 0029, 0030 |
| `md_only`   | 6     | qr0004, 0027, 0032, 0038, 0039, 0040 |
| `n/a`       | 15    | qr0001, 0003, 0006, 0016, 0018, 0021, 0022, 0023, 0031, 0033, 0035, 0041, 0042, 0043, 0044 |

### Inversions

Three rules invert in the code-comment register and are therefore not
implemented, in either direction:

- **qr0033 (avoid stating a solution)** -- flagged in the task, confirmed. The
  code beside a comment already states the how, so a good comment states the
  why. The one residual defect the rule points at, a comment restating the
  mechanism, is covered by `Vocab.Narration`, which is not derived from qr0033
  and is not claimed to be.
- **qr0022 (avoid stating purpose)** -- inverts harder than qr0033. It bans "in
  order to", "so that", "thus allowing" because purpose belongs in a separate
  rationale attribute. A comment has no rationale attribute, and `CLAUDE.md` in
  this repo says comments "explain why a line is the way it is, at the line."
  Implementing it would flag exactly the comments this repo wants most.
- **qr0018 (avoid the oblique)** -- the oblique is ambiguous in requirement
  prose and is the path separator, URL separator, and comment marker in code.

## Phase 2 -- what was built

`.vale/styles/Incose/` has one file per rule, named for the catalogue id, so
`Incose.qr0009_precision_noescapeclauses` appears verbatim in every alert.
`.vale/styles/Vocab/` has `LLMRegister.yml` (one flat alphabetised swap list)
and `Narration.yml`. `.vale.ini` scopes `[*.rs]` and `[*.md]`, and
`styles/config/vocabularies/Project/accept.txt` carries 83 domain nouns.

### What Vale 3.9.1 can actually do here

Probed before writing any rule, not assumed. Working on `.rs`: `existence`,
`substitution`, `occurrence` (`scope: text`/`raw`), `conditional`,
`repetition`, `consistency`, `spelling`. **Not** working on `.rs`: `sequence`
(sentence-scoped, fires on `.md` and never on `.rs`), `occurrence` with
`scope: sentence` (silently matches nothing), and the `comment.line` /
`comment.block` scopes (rejected with E201 -- they postdate 3.9.1). Those gaps
are what push qr0002 and qr0013 into `judgement` rather than `vale`.

Two extraction defects, both reproduced on minimal fixtures:

- **Block comments are invisible.** `/* */` and `/** */` yield zero alerts; only
  `//`, `///` and `//!` are extracted. `src/` has no block comments today, so
  nothing is missed, but no rule covers one.
- **`///` and `//!` runs report drifting line numbers.** Across a four-line
  `///` run every alert fires, reported on lines 1, 3, 4, 5. Plain `//` is
  exact. Detection is complete; only the position is wrong. This is why the hook
  baseline is keyed on counts.

### Two bugs the work surfaced

- **A literal `%` in a Vale pattern is eaten before the regex compiles.**
  `raw: ['100%']` matches nothing; `'100\x25'` and `'100%%'` both match `100%`.
  qr0028 silently detected nothing until this was found. Bisected down from
  `\b100\b` (matches) to `100%` (does not).
- **The catalogue hard-wraps its exemplar prose at about fifty columns**, which
  split "and so on" across two comment lines and made qr0010 miss its own
  exemplar. The fixture generator rejoins continuation lines, breaking only
  where the exemplar itself starts a new list item.

## Phase 3 -- eval

`.vale/eval/run.sh` (bash, awk, jq, vale -- no YAML library) extracts all 91
labelled exemplars from the vendored file, wraps each as a `//` comment fixture,
runs Vale once over the corpus, and scores each rule against its own
nonconforming exemplars while counting what it fires on across everyone else's.
Extraction fidelity was checked against a real YAML parse: 91 of 91, no
mismatches, no spurious entries.

Full table in `.vale/eval/EVAL.md`. Summary:

| ships | rules |
| ----- | ----- |
| enabled, precision 1.00 | qr0008, qr0010, qr0017, qr0028, qr0036, qr0037 |
| enabled, no alerts to score | qr0009 (recall 0.00, see below) |
| **disabled**, precision < 0.95 | qr0005 (0.14), qr0007 (0.33), qr0011 (0.50), qr0020 (0.07), qr0026 (0.25), qr0034 (0.07) |
| unscored | qr0014 -- every exemplar skipped:n/a |

- **qr0009 misses its own exemplar.** The escape clause there is "where there is
  sufficient space", which is not one of the six phrases the catalogue
  enumerates. Adding it would mean inventing a token the source did not name, so
  the rule ships with the recall gap recorded instead.
- **qr0014 has nothing left to score.** Its nonconforming exemplar is
  "ordinance" written for "Ordnance" -- both real dictionary words. The
  catalogue says so itself: "in these cases a spell checker will not find an
  error." Scoring a spell checker against an exemplar the source says a spell
  checker cannot catch measures nothing, so it is `skipped:n/a`. The other 98
  dropped alerts are glossary terms in the catalogue's own
  `Capitalised_Underscore` convention, which no Rust comment contains. Both
  skips are declared in `.vale/eval/skip.tsv` with their reasons.

No regex was tuned to raise a score. The six failing rules keep their faithful
token lists and are turned off in `.vale.ini`, so a list can be pruned by hand
and the rule turned back on.

### What fires on the real code

`vale src tests examples`, with the shipped configuration: **29 alerts across
10 files**. With every rule enabled including the disabled six: **774** (measured before
`npm` was added to `accept.txt`, which removed the one spelling hit). That
gap is the disable decision paying for itself.

| rule | hits (shipped) | hits (all rules on) |
| ---- | -------------: | ------------------: |
| `Vocab.LLMRegister` | 22 | 22 |
| `Incose.qr0036_quantification_measurable` | 7 | 7 |
| `Incose.qr0014_nonambiguity_correctspelling` | 0 | 0 |
| `Incose.qr0026_completeness_avoidpronouns` | off | 390 |
| `Incose.qr0020_singularity_avoidcombinators` | off | 295 |
| `Incose.qr0034_quantifiers_universals` | off | 40 |
| `Incose.qr0005_precision_quantify` | off | 18 |
| `Incose.qr0007_precision_avoidadverbs` | off | 1 |

Every other implemented rule fires zero times on this codebase. There are eight
rules with any hits, not twenty; the top-20 request is answered by the whole
list.

Three sampled hits each:

```
Vocab.LLMRegister (22)
  src/cli.rs:236        carries    /// json carries cost, duration, turn count and the session id.
  src/gitgateway.rs:448 holds      // Exactly one: sshd offers every key it holds unless told otherwise
  src/gitgateway.rs:190 simply     // ... simply ...

Incose.qr0036_quantification_measurable (7)
  src/cli.rs:328        prompt     /// The prompt is not here: it goes last on the command line
  src/cli.rs:226        prompt     /// Append TEXT to the default system prompt
  tests/cli.rs:134      prompt     // The prompt goes last on the command line, after the passthrough args

Incose.qr0014_nonambiguity_correctspelling (1)
  examples/allow-fragment.rs:7  npm  //! `cargo run --example allow-fragment -- github npm > allow.conf`
  (since fixed by adding npm to accept.txt; the rule now fires zero times)

Incose.qr0026_completeness_avoidpronouns (390, disabled)
  src/compose.rs:38     that       /// Kept alive so the generated file outlives the podman calls that read it.
  src/egress.rs:238     that       /// UTC rather than the shell version's local time: a log that outlives ...
  src/probe.rs:53       it         /// How long the command ran before it exited or was stopped.

Incose.qr0020_singularity_avoidcombinators (295, disabled)
  src/compose.rs:3      and        //! Layer order matters and is fixed:
  src/allow.rs:69       and        /// needs the hostnames for `gh`, the API and release downloads
  src/gitgateway.rs:81  and        /// The workspace's `known_hosts`, naming that key and no other.

Incose.qr0034_quantifiers_universals (40, disabled)
  src/probe.rs:62       ALL        /// works yields `ALL REQUESTS PERMITTED` naming exactly these two
  src/cli.rs:18         all        // `unknown_flags = "error"` is the point of recognising ... at all.
  src/cli.rs:15         any        /// The first directory is the workspace and is writable; any further ones

Incose.qr0005_precision_quantify (18, disabled)
  src/host.rs:1         about      //! Facts about the host that change what the runner may emit.
  src/host.rs:52        Effective  /// Effective uid, without pulling in libc for one number.
  src/egress.rs:21      about      /// What the header records about a run.

Incose.qr0007_precision_avoidadverbs (1, disabled)
  src/egress.rs:126     usually    /// ... because the log worth reading is usually the ...
```

**The most important thing in that table:** all 7 of qr0036's hits are the noun
"prompt" in the Claude Code sense, not the adjective meaning fast. The rule
scored 1.00 precision against the catalogue's exemplars and is 0-for-7 on real
code. It ships enabled because that is what the specified gate says, and it is
flagged here because the gate is what is wrong, not the measurement.

## Phase 4 -- hook

`.claude/hooks/incose-lint.sh`, wired into `.claude/settings.json` as a
`PostToolUse` hook with matcher `Edit|MultiEdit|Write`, guarded by
`INCOSE_LINT_HOOK=1` so it is off until enabled. Exits 0 for a missing
`file_path`, a non-`.rs` path, a file that does not exist, malformed stdin, a
path outside the repo, and a missing `vale` or `jq`. On anything to report it
prints to stderr and exits 2.

### Timing -- the 150ms target is not met

| measurement | mean of 20 |
| ----------- | ---------: |
| hook end to end, `src/cli.rs` (385 lines) | **389 ms** |
| hook end to end, `src/lib.rs` (24 lines) | **362 ms** |
| hook early exit, non-`.rs` path | 8 ms |
| hook with the guard unset | 2 ms |
| `vale --version` -- process startup, no config, no file | **192 ms** |

The floor is the problem. `vale --version` does no work at all and still costs
192 ms, so **no invocation of the Vale 3.9.1 CLI can come in under 150 ms on
this machine**, whatever the rule set. File size is not a factor: a 24-line file
and a 385-line file differ by under 30 ms. The remaining ~170 ms is loading and
compiling the 17 rules plus the vocabulary. Disabling the spelling rule saves
about 25 ms and does not change the conclusion.

The only route to the target is a resident process: Vale's language server
(`vale-ls`) is a separate binary and is not in this image. If sub-150ms matters
more than the checks, the alternative is to move the lint to a pre-commit hook
and drop the PostToolUse one.

### Baseline, and why not glob scoping

The hook reports only what exceeds `.vale/baseline.tsv`, regenerated by
`.claude/hooks/incose-baseline.sh`. Glob scoping was the alternative and cannot
do the job: the case that matters is an agent editing an existing file, and a
glob cannot separate a comment written this session from one already in that
file. A baseline can.

The baseline is keyed on `path + check + count`, not line numbers, because of
the `///` line drift above -- a line-keyed baseline would go stale on any edit
that shifted a doc comment. The cost, stated in the file itself: swapping one
violation for another inside one file nets to zero and is not reported.

Verified: unchanged file at baseline exits 0; three new violations appended to
`src/mounts.rs` reported "5 alert(s), baseline 2" and exited 2; a brand-new file
absent from the baseline reported everything.

### The hook currently enforces one rule

`--minAlertLevel=error` and every `Incose` rule at `level: warning` means the
hook only ever blocks on `Vocab.LLMRegister`. That follows the brief exactly
(`level: error` was specified for `LLMRegister`, `MinAlertLevel = warning` "for
now" for the config) and it is worth saying out loud rather than quietly
redesigning. To make the hook enforce the passing Incose rules, change
`level: warning` to `level: error` in each of the six files that ship enabled.

## Assumptions

1. The designated branch overrides the branch named in the task.
2. `curl` rather than WebFetch preserves the catalogue byte-for-byte, so the
   sha256 in the header is the hash of what upstream serves.
3. The catalogue is the authority for token lists. Where its description
   enumerates vocabulary, that enumeration is lifted whole; no token was added
   and none dropped. The consequences are recorded, not smoothed over: qr0028 is
   a one-token rule, qr0009 misses its own exemplar, and qr0020 keeps `and`,
   `or` and `/`.
4. The catalogue's line wrapping is typography, not content, so the fixture
   generator rejoins continuation lines.
5. `Capitalised_Underscore` glossary terms cannot occur in a Rust comment, which
   is what makes the qr0014 skip legitimate rather than a fudge.
6. A contiguous run of `//` lines is one comment for scoping purposes.
   Confirmed: `occurrence` counted three commas across two adjacent lines as one
   scope, and treated a run separated by code as a second scope.
7. The built-in `Vale` style is deliberately not in `BasedOnStyles`, so
   `accept.txt` acts purely as an exception list and `Vale.Terms` never enforces
   casing on the vocabulary.
8. `accept.txt` entries are case-tolerant on the first letter (`[Pp]odman`),
   since both casings appear in this codebase.
9. A file absent from the baseline is treated as entirely new, so every alert in
   it is reported.
10. The hook uses `git ls-files` for the baseline, so an untracked file is
    correctly treated as new.
11. `sequence` and sentence-scoped rules were tested on this exact binary rather
    than trusted from the docs, because the docs name minimum versions above
    3.9.1 for several behaviours.

## Three things I am least confident about

1. **The eval gate does not predict behaviour on real code, and qr0036 proves
   it.** Six rules pass at 1.00 precision against 91 requirement-register
   exemplars, and that corpus shares almost no vocabulary with Rust comments.
   qr0036 passed and is 0-for-7 on `src/`. The other five may be equally wrong
   and simply have not fired yet. A corpus of hand-labelled comments from this
   repo would be worth more than the whole catalogue-derived eval, and I did not
   build one.
2. **The cross-run FP count is an upper bound of uncertain tightness.** An
   exemplar written to violate qr0020 may honestly also violate qr0026, and I
   counted every such firing against the rule. The numbers are reported split so
   the pessimism is visible, but I cannot say how much of qr0026's 3 cross-FPs
   are real errors versus honest co-violations. With 1 or 2 TPs per rule, one
   misjudged fixture moves precision by 0.25.
3. **The `///` line-number drift is characterised but not explained.** I know
   detection is complete and positions drift by one line per preceding doc
   comment in a run; I do not know the rule that generates the drift, so I do
   not know whether it can also mis-attribute an alert to the wrong *file*
   region in a way the count-keyed baseline would hide. If Vale is
   mis-positioning rather than merely offsetting, some hook output will point at
   the wrong line and be quietly confusing.

## Out of scope, as agreed

EARS patterns, CI wiring, and comment rewrites were not touched.

### Sketch: `/incose-review`, the judgement tier

Not built. The interface it would need:

- **Input.** The comment blocks touched by the current diff, each with the code
  it sits above and its file path. Blocks, not lines: qr0019 and qr0012 are
  about a whole thought, and a single `///` line is not one.
- **Rule payload.** For each of the nine `judgement` rules, the catalogue
  already carries what a prompt needs: `definition`, `instruction.evaluate`, and
  the labelled `example` pairs with their `reasoning`. Those go in verbatim,
  with the register adaptation from `TRIAGE.md` prepended, since every
  `instruction.evaluate` says "evaluate the given requirement statement" and
  must be restated before use.
- **Output.** One verdict per (block, rule) with the rule id, conforming or
  nonconforming, and a one-sentence reason quoting the offending span -- the
  same shape Vale emits, so both tiers can be read together.
- **Gate.** The same eval harness applies: the 9 judgement rules have 22
  exemplars between them, already extracted as fixtures by `run.sh`, so the
  reviewer can be scored on labelled data before it is trusted. That should be
  built before the reviewer is wired to anything.
- **What it must not do.** Re-check the `vale` tier. The value is qr0019
  (singularity of thought), qr0002 (who acts), and qr0025 (this needs a pointer
  to `docs/architecture.md`) -- none of which a regex reaches.
