# 2026-08-26: INCOSE comment lint

## Current State
- `.vale/incose_gtwr.yaml` stores the INCOSE GtWR catalogue as fetched, sha256 `2a0e45d7c4731cb6b5defe98a96944a6d27aedf357620c603b71c35e541f409a`, 44 rules, under a header naming the source URL and fetch date.
- `.vale/TRIAGE.md` assigns each of the 44 rule ids to one of `vale` (14), `judgement` (9), `md_only` (6), `n/a` (15), and records the code-comment adaptation for each rule kept.
- `.vale/styles/Incose/` implements 15 rules, one file per catalogue id; `.vale/styles/Vocab/` implements `LLMRegister` (substitution) and `Narration` (existence).
- `.vale.ini` enables `Incose` and `Vocab` for `*.rs` and `*.md`, and disables qr0005, qr0007, qr0011, qr0020, qr0026 and qr0034 for both — each scored below 0.95 precision in `.vale/eval/EVAL.md`.
- `.vale/eval/run.sh` extracts all 91 labelled exemplars from the catalogue with awk, generates one Rust comment fixture per exemplar, and scores each rule against its own nonconforming exemplars while cross-running the rest.
- `.claude/hooks/incose-lint.sh` runs on PostToolUse for `Edit|MultiEdit|Write`, exits 0 unless `INCOSE_LINT_HOOK=1`, and reports only alerts exceeding `.vale/baseline.tsv`.
- The hook takes 362-389 ms per file; `vale --version` alone takes 192 ms on this machine — the 150 ms target is below the CLI's own startup cost and is not reachable without a resident process.
- Vale 3.9.1 extracts `//`, `///` and `//!` comment bodies from Rust and extracts nothing from `/* */` or `/** */`.
- Vale 3.9.1 reports line numbers one higher per preceding comment in a run of `///` or `//!` lines, and reports them exactly for runs of `//` lines — `.vale/baseline.tsv` is therefore keyed on per-file alert counts rather than line numbers.
- A literal `%` in a Vale pattern is consumed before the regex compiles; `qr0028_realism_avoidabsolutes` matches `100%` only when the pattern is written `\x25` (`.vale/styles/Incose/qr0028_realism_avoidabsolutes.yml`).
- 24 comments across 10 files were rewritten from lint output: 21 from `Vocab.LLMRegister`, 2 from qr0005, 1 from qr0007 (`.vale/RUNDOWN.md`).
- `Vocab.LLMRegister` supplied a replacement word that survived review in 11 of the 21 comments it flagged; the other 10 took a different word (`.vale/RUNDOWN.md`).
- qr0036 scored 1.00 precision against the catalogue exemplars and flagged 7 occurrences of the noun "prompt" in `src/` and `tests/`, none of which was the adjective the rule names.
- qr0020, qr0026 and qr0034 produced 725 alerts across `src/`, `tests/` and `examples/` and no comment change.
- `.vale/baseline.tsv` lists one entry: `src/gitgateway.rs`, `Vocab.LLMRegister`, count 1 — "the boundary it just widened", where `just` is temporal rather than filler.
- `cargo test` passes 103 tests and `cargo fmt --check` reports no changes after the comment rewrites.

## Missing
- No corpus of comment alerts from this codebase labelled by hand; `.vale/eval/run.sh` scores only against the catalogue's requirement-register exemplars.
- No implementation of the 9 `judgement` rules; `REPORT.md` sketches the interface an `/incose-review` command would need.
- The `LLMRegister` swap list matches `carries` and not `carry`, so `src/host.rs:150` retains "can carry a token inline".
