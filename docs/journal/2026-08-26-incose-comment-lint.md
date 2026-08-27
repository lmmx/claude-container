# 2026-08-26: INCOSE comment lint

## Current State
- The INCOSE GtWR catalogue was fetched from `https://gist.githubusercontent.com/lmmx/4d04681b50e306b4a19162e3a9ce318d/raw/db8b08adfd5c1b0de53acbd1b592daa93e4d2a3e/gistfile1.txt`, sha256 `2a0e45d7c4731cb6b5defe98a96944a6d27aedf357620c603b71c35e541f409a`, 44 rules, and vendored (since deleted) as `.vale/incose_gtwr.yaml`.
- Triage (since deleted, was `.vale/TRIAGE.md`) sorted the 44 rules into `vale` 14 (expressible as a Vale extension point), `judgement` 9 (needs an LLM, not a regex), `md_only` 6 (spec-markdown concerns: glossary terms, acronym consistency), `n/a` 15 (presuppose a requirements-document subject, layer, or tolerance).
- Of the 14 `vale`-bucket rules, 7 shipped enabled against `src/`, `tests/` and `examples/`: 751 alerts, 3 comment edits worth making (`.vale/RUNDOWN.md`, since folded into this entry's history — see git log for the full table).
- `Incose.qr0036_quantification_measurable` scored 1.00 precision against the catalogue's own 91 labelled exemplars and flagged 7 occurrences in `src/`/`tests/`, all of them the noun "prompt" (as in `--system-prompt`), none the adjective ("promptly") the rule names — the clearest evidence that the exemplar-based eval gate did not predict behaviour on this codebase's register.
- `qr0007_precision_avoidadverbs`, `qr0009_precision_noescapeclauses`, `qr0010_precision_noopenended` and `qr0017_nonambiguity_avoidandor` were the rules that measured non-zero and non-noise; their token lists were harvested into `.vale/styles/Vocab/Hedges.yml` before the rest was deleted. Everything from `qr0005`, `qr0020`, `qr0026`, `qr0034` and `qr0036` measured at or near zero signal (`qr0020` and `qr0026` alone produced 685 of the 751 alerts, 0 acted on) and was not carried forward.
- `.vale/styles/Incose/`, `.vale/eval/`, `.vale/incose_gtwr.yaml` and `.vale/TRIAGE.md` were deleted in the same change that added `Hedges.yml`; `.vale.ini` no longer names `Incose` in `BasedOnStyles` and carries no `qr00xx = NO` lines.
- The re-fetch command for provenance, if the catalogue is wanted again: `curl -sL <source-url above> | sha256sum`, compared against the hash above.

## Missing
- No corpus of comment alerts from this codebase labelled by hand for the four harvested `Hedges` rules; they are carried forward on their real-code signal, not re-scored against a held-out set.
- The 9 `judgement`-bucket rules (subject/voice, punctuation, singularity of thought) have no implementation; the interface they would need is not sketched anywhere after this entry, since `REPORT.md` was folded into it.
