# Triage of the INCOSE GtWR rule catalogue for Rust comment linting

Source of truth: `.vale/incose_gtwr.yaml` (sha256 `2a0e45d7c4731cb6b5defe98a96944a6d27aedf357620c603b71c35e541f409a`).
Every one of the 44 `qr####` keys appears exactly once below.

## Buckets

| bucket      | meaning                                                                                     | count |
| ----------- | ------------------------------------------------------------------------------------------- | ----- |
| `vale`      | applies to Rust comments **and** expressible as a Vale extension point                       | 14    |
| `judgement` | applies to comments but needs an LLM to evaluate                                             | 9     |
| `md_only`   | about spec markdown -- glossary terms, acronym consistency, uniqueness across a set          | 6     |
| `n/a`       | requirements-specific: presupposes "The <System> shall", layers, tolerances, or a requirements document | 15    |

`bucket` and `implemented` are separate questions. A rule can be correctly
bucketed `md_only` and still not be implemented, because the catalogue gives no
token list to lift.

## What the installed Vale can actually do on `.rs`

Probed empirically against **Vale 3.9.1** (`vale --version`) before any rule was
written, because the register adaptations below depend on it. Fixture files and
results are reproducible with the commands in `.vale/eval/run.sh`.

| extension point                    | works on `.rs`? | note                                                             |
| ---------------------------------- | --------------- | ---------------------------------------------------------------- |
| `existence`                        | yes             | the workhorse                                                    |
| `substitution`                     | yes             | `message` takes replacement first, observed second                |
| `occurrence` (`scope: text`/`raw`) | yes             | scope unit is one contiguous run of `//` lines                    |
| `conditional` (`scope: raw`)       | yes             |                                                                   |
| `repetition`, `consistency`        | yes             |                                                                   |
| `spelling`                         | yes             |                                                                   |
| `occurrence` (`scope: sentence`)   | **no**          | silently matches nothing; Rust blocks carry no sentence scope     |
| `sequence`                         | **no**          | sentence-scoped, so it fires on `.md` and never on `.rs`          |
| `scope: comment.line` / `.block`   | **no**          | E201; those scopes arrived after 3.9.1                            |

Two extraction defects, both confirmed on minimal fixtures:

- **Block comments are invisible.** `/* ... */` and `/** ... */` produce zero
  alerts. Only `//`, `///`, and `//!` are extracted. `src/` currently contains no
  block comments, so nothing is missed today, but a rule cannot be relied on to
  cover one.
- **`///` and `//!` runs report drifting line numbers.** In a four-line `///`
  run every alert fires, but they are reported on lines 1, 3, 4, 5. Plain `//`
  runs are exact. Detection is complete; only the reported position is wrong.
  This is why the hook baseline in Phase 4 is not keyed on line numbers.

## Register adaptation

Every `vale` rule is written about *requirement statements*. The adaptation
recorded per rule below answers three questions: what the catalogue says, what
it means for a code comment, and what changed. Three adaptations recur:

1. **The subject disappears.** A requirement has a named actor ("The
   Weapon_Subsystem shall ..."). A comment has none. Any rule whose test is
   "is the subject right" loses its object entirely.
2. **Verifiability becomes reviewability.** A requirement is bad when a test
   agency cannot verify it. A comment is bad when a reader cannot tell whether
   the code still matches it. Vague quantification fails both tests, which is
   why the token-list rules survive the move.
3. **Purpose inverts.** A requirement must not state why; a comment usually
   must. See qr0022 and qr0033.

---

## `vale` -- 14 rules

### qr0005_precision_quantify
- **bucket** `vale` -- description enumerates its banned vocabulary in prose.
- **original** "Quantify requirements precisely." Avoid vague quantification.
- **adapted** A comment that states a quantity, a bound, or a sufficiency claim
  must state it in terms a reader can check against the code. A vague quantifier
  leaves the reader unable to tell whether the code still satisfies the comment.
- **changed** Nothing in the token list; all 25 enumerated words are lifted
  verbatim. "Care should be taken to avoid unspecified units and unspecified
  value ranges" is dropped -- units and ranges are qr0006/qr0035, both `n/a`.
- **risk** `about` and `common` are ordinary prepositions/adjectives in comment
  prose ("information about the proxy"). Precision measured, not assumed.

### qr0007_precision_avoidadverbs
- **bucket** `vale` -- four adverbs named explicitly.
- **original** "Avoid the use of adverbs." Names usually/approximately/sufficiently/typically.
- **adapted** Unchanged; a vague adverb hides the same imprecision in a comment.
- **changed** The description's blanket clause "words that end in -ly should be
  avoided" is **not** implemented. A `-ly$` pattern flags only, early, apply,
  reply, family, likely -- it cannot reach 0.95 precision honestly, and tuning
  it into shape would mean memorising fixtures. Recorded as deferred, not done.

### qr0008_precision_avoidvagueadjectives
- **bucket** `vale` -- six adjectives named explicitly.
- **original** "Avoid the use of vague adjectives."
- **adapted** Unchanged.
- **changed** Nothing. `common` and `generic` are also legitimate code nouns
  ("the common path", "a generic parameter"); measured, not assumed.

### qr0009_precision_noescapeclauses
- **bucket** `vale` -- six clauses named explicitly.
- **original** "Escape clauses give an excuse to the supplier not to bother."
- **adapted** In a comment an escape clause states a behaviour the code either
  has or does not have. "Closes the socket where possible" tells the reader
  nothing about when it does not.
- **changed** "supplier" framing dropped; the token list is unchanged.

### qr0010_precision_noopenended
- **bucket** `vale` -- three phrases named explicitly.
- **original** "Open-ended clauses say that there is more required without stating what."
- **adapted** A comment ending "etc." leaves the reader to guess the rest of the
  set, and the guess cannot be checked against the code.
- **changed** Nothing.

### qr0011_concision_noinfinitives
- **bucket** `vale`.
- **original** "Avoid superfluous infinitives", citing "shall be designed to be
  able to" and "shall be designed to be capable of"; the nonconforming exemplar
  is "shall be able to store".
- **adapted** "The function is able to return None" states a capability where
  the comment should state the behaviour: "returns None when the path is absent."
- **changed** Tokens reduced to the two operative phrases, `be able to` and
  `be capable of`, which subsume the longer cited forms. **Not** extended to
  "is able to" / "can", the natural code-comment forms, because the catalogue
  did not name them -- so the rule under-fires in this register by design.

### qr0014_nonambiguity_correctspelling
- **bucket** `vale` -- Vale ships a `spelling` extension point.
- **original** "Use correct spelling", plus consistent acronym casing and hyphenation.
- **adapted** Only the spelling half. Domain nouns are exempted through
  `styles/config/vocabularies/Project/accept.txt`, seeded from identifiers
  already in `src/`.
- **changed** The acronym-casing and hyphenation halves are handled as
  qr0039/qr0014-adjacent `md_only` concerns; they need a whole document to judge
  consistency, and a single edited file is not one.

### qr0017_nonambiguity_avoidandor
- **bucket** `vale`.
- **original** "Avoid the use of 'X and/or Y'."
- **adapted** Unchanged. "and/or" is ambiguous in any register.
- **changed** Nothing. This is the cleanest transfer in the catalogue.

### qr0020_singularity_avoidcombinators
- **bucket** `vale` -- fourteen combinators named explicitly.
- **original** In a requirement a combinator signals that two requirements were
  fused into one.
- **adapted** In a comment it signals two thoughts in one sentence -- weaker, but
  the same defect.
- **changed** Nothing in the token list, including `and`, `or`, and `/`, which
  the catalogue names. Ordinary comment prose uses all three constantly, and `/`
  appears in every path and URL. **Expected to be default-disabled after the
  eval**; the faithful token list is committed so it can be enabled and pruned
  by hand rather than reconstructed.

### qr0026_completeness_avoidpronouns
- **bucket** `vale` -- seven pronouns named explicitly.
- **original** A requirement is a standalone atom, so a pronoun is a dangling
  cross-reference into another requirement.
- **adapted** **Partial inversion.** A contiguous comment block *does* supply
  local antecedents, so "it" is usually resolvable and fine. The residual defect
  is a pronoun whose antecedent is the code rather than the comment.
- **changed** Nothing in the token list, but the rule's justification is much
  weaker here than in the source register. Implemented so the eval can measure
  it against the labelled exemplars rather than deciding by assertion; likely
  default-disabled.

### qr0028_realism_avoidabsolutes
- **bucket** `vale`.
- **original** "Avoid unachievable absolutes", citing "100% reliability"; the
  nonconforming exemplar is "100% availability".
- **adapted** A comment claiming an absolute is a claim no reader can check.
- **changed** The token list is just `100%`, because that is the only absolute
  the catalogue names. Extending it to "always", "never", "all" would be adding
  tokens the catalogue did not name, so it is not done. The rule is thin on
  purpose.

### qr0034_quantifiers_universals
- **bucket** `vale` -- three words named explicitly, with the replacement given.
- **original** "Use 'each' instead of 'all', 'any', or 'both'."
- **adapted** Expressed as a `substitution`, since the catalogue supplies the
  replacement rather than just a prohibition.
- **changed** Nothing. In code "frees all handles" is unambiguous, so precision
  in this register is expected to be poor; measured, not assumed.

### qr0036_quantification_measurable
- **bucket** `vale` -- thirteen terms named explicitly.
- **original** "Some words signal unmeasured quantification."
- **adapted** A comment saying "closes quickly" or "the fast path" asserts a
  performance property with no number behind it.
- **changed** Nothing, including `maximum` and `minimum`, which are precise and
  ordinary in code ("the maximum retry count"). Measured, not assumed.

### qr0037_quantification_temporalindefinite
- **bucket** `vale` -- two terms named explicitly.
- **original** "Words that signal non-specific timing, such as 'eventually' and 'at last'."
- **adapted** Unchanged; "the lock is eventually released" gives a reader no
  bound to check.
- **changed** Nothing. Note that "eventually consistent" is a term of art and
  will produce a false positive wherever it appears.

---

## `judgement` -- 9 rules

Each of these applies to code comments and none is expressible as a Vale
extension point. The interface for evaluating them is sketched in `REPORT.md`.

- **qr0002_precision_useactivevoice** -- passive voice hides who acts, which
  matters in a comment as much as a requirement. Detecting it needs
  part-of-speech tagging, and `sequence` is the only Vale check that reads POS
  data; it does not fire on `.rs` in 3.9.1. A bare `\b(is|are|was|were)\b` +
  participle regex cannot reach 0.95 precision.
- **qr0012_concision_separateclauses** -- one clause per condition. Requires
  parsing clause boundaries, not counting punctuation.
- **qr0013_nonambiguity_correctgrammar** -- grammar checking; same `sequence`
  limitation as qr0002.
- **qr0015_nonambiguity_correctpunctuation** -- "correct punctuation" is not
  "count the commas". Counting commas is expressible and is not this rule.
- **qr0019_singularity_singlesentence** -- singularity of thought. Named in the
  task as the archetypal judgement rule, and the description spends four
  paragraphs on the "The <subject> shall" sentence form that comments do not use.
- **qr0024_singularity_enumeration** -- deciding whether a set was generalised
  requires knowing the set.
- **qr0025_singularity_context** -- deciding that behaviour is complex enough to
  warrant a pointer to `docs/architecture.md` is exactly a judgement call.
- **qr0029_conditions_explicit** -- whether a condition was left to context is
  not visible in the text that is present.
- **qr0030_conditions_explicitlists** -- whether a list is conjunctive or
  disjunctive requires reading the code it describes.

---

## `md_only` -- 6 rules

For `docs/` and `README.md`, not for comments. Implemented only where the
catalogue supplies something concrete enough to lift.

- **qr0004_precision_usedefinedterms** -- glossary terms. Implementable as a
  vocabulary once a glossary exists; this repo has none, so **not implemented**.
- **qr0027_completeness_useofheadings** -- a statement must not lean on its
  heading for meaning. Markdown-shaped, but needs judgement to evaluate.
  **Not implemented.**
- **qr0032_uniqueness_expressonce** -- uniqueness across a set. Vale's
  `repetition` works within a scope, not across a document set.
  **Not implemented.**
- **qr0038_uniformlanguage_defineterms** -- one term per concept. Expressible as
  `consistency` once the synonym pairs are known; the catalogue names none.
  **Not implemented.**
- **qr0039_uniformlanguage_defineacronyms** -- acronym consistency and
  define-on-first-use. `conditional` implements exactly this pattern and it works
  on `.md`. **Implemented**, `.md` only.
- **qr0040_uniformlanguage_avoidabbreviations** -- the only abbreviations the
  catalogue names are `op` -> operation and `op` -> operator, from one exemplar.
  A two-entry list built from a single exemplar is not a rule.
  **Not implemented.**

---

## `n/a` -- 15 rules

Requirements-specific: each presupposes a named system subject, a requirement
layer, a tolerance, a typographic convention, or a requirements document.

- **qr0001_precision_usedefinitearticles** -- presupposes a glossary in which
  "the User" is a defined entity. Indefinite articles are correct English in a
  comment.
- **qr0003_precision_subject** -- presupposes requirement layers (system,
  subsystem). No analogue.
- **qr0006_precision_units** -- tolerances and limits on stated quantities.
- **qr0016_nonambiguity_conjunction** -- prescribes the `[X AND Y]` typographic
  convention for requirement documents. The convention does not exist in code
  comments, so there is nothing to conform to.
- **qr0018_nonambiguity_oblique** -- **inverts by register.** The oblique is
  ambiguous in requirement prose; in a code comment it is the path separator,
  the URL separator, and the comment marker itself. Enforcing it against
  `/etc/squid/squid.conf` would be actively wrong.
- **qr0021_singularity_avoidcombinators_exceptinconditions** -- same
  typographic convention as qr0016.
- **qr0022_singularity_avoidpurpose** -- **inverts.** The catalogue bans "in
  order to", "so that", "thus allowing" because purpose belongs in a separate
  rationale attribute. A code comment has no rationale attribute; stating the
  purpose *is* its job. `CLAUDE.md` in this repo says comments "explain why a
  line is the way it is, at the line." Implementing this rule would flag the
  comments this repo most wants. Not implemented in either direction.
- **qr0023_singularity_avoidparentheses** -- parentheses in a comment carry
  signatures (`foo()`), types, and references, not subordinate rationale.
- **qr0031_uniqueness_classify** -- requirements-management metadata.
- **qr0033_abstraction_solutionfree** -- **inverts, as flagged in the task.**
  The catalogue wants the problem ("what") and not the solution ("how"). A
  comment sits beside code that already states the how, so a good comment states
  the why -- the opposite of the rule's own "avoid stating a solution" when read
  literally, and closer to its "ask for what purpose" spirit. Because the
  intent inverts, it is not implemented backwards. The one residual defect it
  points at -- a comment that restates the mechanism the code already shows -- is
  covered instead by `Vocab.Narration`, which is not derived from this rule and
  is not claimed to be.
- **qr0035_tolerance_valuerange** -- acceptable value ranges for performance
  quantities.
- **qr0041_uniformlanguage_styleguide** -- a process rule about having a style
  guide, not a check on text.
- **qr0042_modularity_dependents** -- grouping mutually dependent requirements.
- **qr0043_modularity_relatedrequirements** -- grouping related requirements.
- **qr0044_modularity_structured** -- conformance to a requirements-document
  template.
