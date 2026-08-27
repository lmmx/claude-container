# What the lint actually changed, rule by rule

Run over `src/`, `tests/` and `examples/` with every rule enabled, including the
six disabled in `.vale.ini`, so each rule could be judged on its own output
rather than on the eval score. 773 alerts before, 750 after; **24 comment edits**.

Every alert was read and given a verdict. "Acted on" means the comment changed;
"rejected" means the alert was read and the comment left alone, with the reason
recorded below.

| rule | alerts | acted on | rejected | hit rate |
| ---- | -----: | -------: | -------: | -------: |
| `Vocab.LLMRegister` | 22 | 21 | 1 | **95%** |
| `Incose.qr0007_precision_avoidadverbs` | 1 | 1 | 0 | **100%** |
| `Incose.qr0005_precision_quantify` | 18 | 2 | 16 | 11% |
| `Incose.qr0036_quantification_measurable` | 7 | 0 | 7 | 0% |
| `Incose.qr0034_quantifiers_universals` | 40 | 0 | 40 | 0% |
| `Incose.qr0020_singularity_avoidcombinators` | 295 | 0 | 295 | 0% |
| `Incose.qr0026_completeness_avoidpronouns` | 390 | 0 | 390 | 0% |
| **total** | **773** | **24** | **749** | **3%** |

`Vocab.Narration` fired zero times. No comment in this codebase opens by
narrating the line below it.

---

## `Vocab.LLMRegister` -- 21 of 22, the only rule that earns its place

The one rule where nearly every alert pointed at a real weakness. Sample of what
changed:

| file | before | after |
| ---- | ------ | ----- |
| `src/mounts.rs:3` | the kernel boundary and **holds** against anything the agent spawns | ...and **is enforced** against... |
| `src/mounts.rs:5` | a mount outside `/workspace` **carries no agent-reachable path** | ...**is not reachable by the agent** |
| `src/host.rs:147` | Content the mount does not **carry**, or **carries** too much of | ...**fails to bring in**, or **brings in** too much of |
| `src/cli.rs:122` | the gateway **carries** any repository the key reaches | the gateway **serves** any repository... |
| `src/cli.rs:236` | json **carries** cost, duration, turn count | json **reports** cost, duration, turn count |
| `src/probe.rs:464` | The claim only **holds** when there is something above to read | The claim **is only true** when... |
| `src/gitgateway.rs:190` | is **simply** never consulted on port 2222 | is never consulted on port 2222 |

### The finding that matters: the swap word is right about half the time

Of the 21 alerts acted on, the suggested replacement was used verbatim **11
times**; the other **10** needed a different word entirely.

| suggested swap | used as-is | needed something else |
| -------------- | ---------: | --------------------: |
| `carries: contains` | 8 | 4 (`serves`, `reports`, `brings in`, `is reachable by`) |
| `holds: stores` | 1 | 5 (`is enforced`, `is configured with`, `has` ×2, `is only true`) |
| `just: only` | 2 | 0 |
| `simply: only` | 0 | 1 (deleted, which is what the file comment predicted) |

`holds` is the problem case: 1 of 6 was a storage sense. The other five were
*holds* meaning "remains in force", "is true", or plain "has". Substituting
`stores` into any of them would have produced nonsense.

**So the rule's value is the flag, not the fix.** As a detector of "this
sentence is doing something vague with a vivid verb" it hit 21 of 22. As a
source of the replacement word it was right 52% of the time. That is fine for a
human reading a diff and wrong for anything that auto-applies.

### The one rejection

`src/gitgateway.rs:154` -- "What the run should say about the boundary it **just**
widened." Here `just` is temporal, not filler. The swap list cannot tell the two
senses apart, so this alert stays in `.vale/baseline.tsv` rather than being
written around. It is the entire remaining baseline.

### Two concrete fixes to the swap list

1. **No lemmatisation.** `src/host.rs:150` still reads "a `url.*.insteadOf`
   rewrite can **carry** a token inline" -- untouched, because the swap key is
   `carries` and Vale word-bounds it. Singular/plural and tense variants each
   need their own key, or a regex key like `'carr(?:y|ies|ied)'`.
2. **`holds` and `just` are polysemous** and should be narrowed to their filler
   senses, e.g. `just a`, `just an`, `just the` rather than bare `just`.

---

## `Incose.qr0007_precision_avoidadverbs` -- 1 of 1

One alert, one real improvement, and the best single edit in the diff:

```
- because the log worth reading is usually the one a container wrote on its way out.
+ because a container that has exited still has the log worth reading.
```

Removing the hedge forced the sentence to say the thing the hedge was standing
in for. This is the rule working exactly as the catalogue intends. One data
point is not a result, but it is the right kind of one.

---

## `Incose.qr0005_precision_quantify` -- 2 of 18

Two genuine:

```
- /// Traffic reached the proxy and some of it was refused.
+ /// Traffic reached the proxy and at least one request was refused.

- /// the first thing to notice is the workspace some minutes later
+ /// the first thing to notice is the workspace, when it reaches for the sidecar
```

The first is now checkable against `Denied(Vec<HostTally>)`. The second names
the trigger instead of a duration nobody can verify.

Sixteen rejections, all from two tokens:

- **`about` (5)** -- every one a preposition: "Facts **about** the host", "What
  the header records **about** a run", "a statement **about** the session". The
  catalogue means *approximately*. In comment prose that sense is rare and the
  preposition is constant.
- **`any` (7)** -- every one a legitimate universal: "**any** further ones are
  mounted", "permit CONNECT to **any** port on a named host", "flags in **any**
  position".
- **`Effective` (1)** -- `src/host.rs:52`, "**Effective** uid". That is the POSIX
  term. Flagging it is flagging the domain vocabulary.
- **`some` (3, of 5)** -- "Variables only **some** runs need" and similar, where
  the set genuinely varies at runtime.

Dropping `about`, `any` and `effective` from the token list would take this rule
from 11% to roughly 60% on this codebase. That means editing the catalogue's own
enumeration, which the vendoring rules forbid doing silently -- so it is a
decision to make in `.vale.ini` or in a fork of the rule, recorded, not a
regex tweak.

---

## `Incose.qr0036_quantification_measurable` -- 0 of 7

All seven are the noun **prompt**, in the Claude Code sense: `--system-prompt`,
`--append-system-prompt`, "the prompt goes last on the command line". The
catalogue means *prompt* the adjective, as in "responds promptly".

This rule scored **1.00 precision** against the catalogue's own labelled
exemplars and is **0 for 7** on real code. It is the clearest evidence that the
exemplar gate does not predict behaviour in this register. `prompt` should be
dropped from the token list or added to `exceptions`.

---

## `Incose.qr0034_quantifiers_universals` -- 0 of 40

Zero. Not one alert of forty pointed at anything. The matches fall into three
groups and none is what the rule is for:

- **Literal strings from squid and from this program's own output**:
  `http_access deny all`, `permit-all`, `catch-all`, `ALL REQUESTS PERMITTED`.
  Rewriting these to "each" would make the comments factually wrong about the
  config they describe.
- **The idiom `at all`**: "no access lines **at all**", "without binding **at
  all**", "never used the proxy **at all**". Nine occurrences.
- **`Both` naming exactly two things**: "**Both** are needed, and neither
  substitutes for the other", "**Both** sidecars go up in one call". `each` is
  no clearer and often worse.

The rule presupposes a set whose members are enumerable and whose quantification
is ambiguous. Code comments mostly name two things, or quote a literal.

---

## `Incose.qr0020_singularity_avoidcombinators` -- 0 of 295

295 alerts, dominated by `and` (184) and `/` (54).

The `/` matches are file paths and URLs -- `:ro` / `:rw`, `stdio:/dev/stdout`,
`url.*.insteadOf`. That is the qr0018 inversion showing up inside qr0020, which
the triage predicted and the numbers confirm.

The `and` matches are ordinary conjunction: "Layer order matters **and** is
fixed", "naming that key **and** no other". The rule's real target -- a comment
that has fused two separate thoughts -- may well exist in this codebase, but
flagging every `and` does not locate it. A rule that fires on 184 instances of
the commonest word in English is not a detector.

---

## `Incose.qr0026_completeness_avoidpronouns` -- 0 of 390

The largest and least useful. Breakdown by token: `that` 152, `it` 150, `this`
66, `them` 14, `they` 8.

The `that` matches are mostly not pronouns at all in the rule's sense -- they are
relative pronouns and complementisers: "the podman calls **that** read it", "a
log **that** outlives the session". The rule is aimed at a demonstrative with no
antecedent, and cannot distinguish that from a relative clause.

The `it` and `this` matches nearly all have a resolvable local antecedent inside
the same comment block, which is the inversion the triage flagged: a requirement
is a standalone atom, a comment block is not.

**One honest wrinkle:** this count went *up* by one during the rewrite. Fixing
qr0005's "some minutes later" produced "when **it** reaches for the sidecar",
which qr0026 now flags. Two rules in the same style package pulling in opposite
directions on the same sentence.

---

## Does the approach have legs

**The vocabulary tier does. The rules-from-requirements tier mostly does not.**

- `Vocab.LLMRegister` produced 21 of the 24 edits at a 95% hit rate. It is a
  hand-maintained list of register tells, and it works because someone who knows
  the codebase chose the words.
- Of 751 alerts from the seven INCOSE-derived rules, **3 were worth acting on**.
  Two of those three came from the two smallest rules.
- The rules that survived the eval gate at 1.00 precision are not the rules that
  produced value here. qr0036 passed the gate and scored 0 for 7. qr0007 fired
  once and was right. Sample sizes of 1 and 2 exemplars per rule cannot tell
  these apart, so the gate is not measuring what it needs to.

Three things that would change the answer:

1. **Score the rules on this codebase, not on the catalogue.** 60-100 hand-labelled
   comment alerts from `src/` would be worth more than all 91 requirement
   exemplars. The harness in `.vale/eval/run.sh` already does the scoring; only
   the corpus needs replacing.
2. **Treat the catalogue's token lists as a starting point to prune, not a
   specification.** `about`, `any`, `and`, `/`, `prompt`, `all` and the pronouns
   are noise in this register. Pruning them is the difference between 3% and
   something usable -- but it is a decision to record, since it means departing
   from the vendored source.
3. **Grow `LLMRegister` from what the rewrites taught.** Done -- see the next
   section. The polysemy and lemmatisation fixes were the first two entries.

## What this exercise cost, honestly

Two of the 24 rewrites damaged meaning and were caught in review, not by the
tooling: dropping "the client" turned a claim about what the client pins into a
claim about what sshd pins, and a reflow orphaned "the absence" from its verb.
Both come from the same hazard -- **a comment that wraps across lines does not
survive a single-line substitution**. Any future automation of this must
operate on whole comment blocks, not on matched lines.

`cargo test` passes 103 tests and `cargo fmt --check` is clean.

---

# Follow-up: expanding the vocabulary

The two defects this rundown identified were fixed, and the swap list grew from
10 entries to 63, plus a new `Vocab/Constructions.yml` for the tells that are
sentence shapes rather than words.

## Where the terms came from

Three published sources, filtered to what can appear in a Rust comment or in
this repo's docs. Roughly four fifths of each list is essay or marketing
register ("what I'd leave you with", "in my chest", "dispatches from") and was
left out.

| source | what it gave |
| ------ | ------------ |
| [claudisms.ai](https://claudisms.ai/) | the largest list, and the one that names the original seeds: `load-bearing` under "engineering metaphor", `carry` and `hold` under "pseudo-weighty motion/placement verb", `leverage` under "corporate filler" |
| [CWOnline/AIWords](https://github.com/CWOnline/AIWords) | the `formal-terms` file -- `commence`, `subsequently`, `initiate`, `optimal`, `numerous`, `meticulously` |
| [explainx.ai on Opus 5](https://explainx.ai/blog/claude-opus-5-load-bearing-claudisms-writing-tells-2026) | the antithesis construction, `worth stating plainly`, `full stop`, `carry the argument` |

Two things worth recording about the search:

- **`ai-that-works/deslop` has no word list.** The tool is two BAML prompts that
  ask Claude to identify slop patterns and rewrite them. It is the `judgement`
  tier, not the `vale` tier, and it gave nothing to lift.
- **Anthropic's Opus 5 prompting guide names behaviours, not words** --
  verbosity, narration, over-verification, "filler sections, redundant
  summaries, boilerplate". Also unliftable, but it does confirm that padding is
  a documented tendency rather than a folk belief.

## The two defects, fixed and measured

**Lemmatisation.** `carries` was a key; `carry` and `carried` were not. Adding
them found **8 alerts in code the previous pass could not see**, including the
`src/host.rs:150` case this rundown named as untouched. All eight were rewritten.

Inflections get their own line rather than a `carr(?:y|ies|ied)` group, because
the replacement is a fixed string and one group would render "Use 'contain'
instead of 'carries'".

**Polysemy.** Two entries now use a negative lookahead, and only two:

```yaml
'holds(?! against| when| true| for\b)': stores
'just an?\b': only a
```

Measured against `docs/`: 13 `holds` alerts, 12 of them the storage sense. The
two `holds for` instances the old key would have flagged are correctly skipped.
The `just` narrowing eliminated the single false positive that was the entire
committed baseline -- "the boundary it **just** widened" no longer fires, and
`.vale/baseline.tsv` is now empty.

## One false positive found and fixed before shipping

Bare `underscore` fired on `docs/journal/2026-08-24-probe-hardening.md`:
"**underscore** substitution is this project's naming convention". That is the
`_` character. The key now requires the verb's object:

```yaml
'underscores? (?=the |how |why |that )': show
```

"This **underscores the** need for a per-run key" fires; "the **underscore**
substitution" does not.

## Four terms deliberately not added

Each is a documented tell that collides with a noun this codebase uses in
earnest. They are listed in the rule file so the decision is visible rather than
looking like an oversight.

| term | collision |
| ---- | --------- |
| `harness` | the test harness, 11 occurrences |
| `key` | SSH keys, 63 occurrences in `docs/` alone |
| `surface` | the noun; only the verb is the tell |
| `real` | claudisms.ai bans "a real X"; too broad to narrow honestly |

One entry ships with a known collision and says so: `turns on`. "The whole thing
turns on trust" is the tell, "the feature turns on" is literal, and there are
zero occurrences here to measure against.

## `Vocab/Constructions.yml`

Fifteen patterns that have no swap word, because the fix is to delete the frame:

- **Negative parallelism and antithesis** -- "it's not just X, it's Y", "not only
  X but Y", "isn't about X, it's". The most-cited Claude tell.
- **Throat-clearing** -- "it's worth noting", "the point is", "at its core", "at
  the end of the day", "when it comes to", "here's where it gets".
- **Overclaim** -- "cannot be overstated", "full stop.", "the whole point", "the
  only thing that matters".

Level is `warning`, not `error`, so it does not block the hook. Raising it is a
one-line change if you want it to.

## What fires now

| corpus | before | after |
| ------ | -----: | ----: |
| Rust comments (`src`, `tests`, `examples`) | 1 | **0** |
| `README.md` + `docs/` | not previously run | 78 |
| this session's own reports | not previously run | 12 |

The code is clean and `.vale/baseline.tsv` is empty. The 78 in `docs/` are
mostly `carries` (35) and `carry` (15) -- the same verb, at a density the code
never had. Rewriting prose was not in scope here.

The 53 terms that fire zero times are not dead weight: they cost nothing to
keep and they catch drift in comments not yet written, which is the case the
hook exists for.

`cargo test` passes 103 tests and `cargo fmt --check` is clean.

---

# Follow-up: when a lint fix is the wrong move

## The measurement

Every comment edit made in this repo from lint output, classified by shape:

| shape | count | example |
| ----- | ----: | ------- |
| **A** one word, the suggested one, nothing else changed | **9** | `carries` -> `contains` |
| **B** one word, a different one | 7 | `holds` -> `has`, `carries` -> `serves` |
| **C** sentence restructured | ~16 | "the log worth reading is usually the one a container wrote on its way out" -> "a container that has exited still has the log worth reading" |

The A row is the problem. All nine are the same edit: a generic transport verb
traded for a generic containment verb. "The sidecar **carries** git" became "The
sidecar **contains** git". The alert cleared; the sentence says exactly what it
said before. Those nine are the weakest edits in the history, and they were made
by a reviewer trying to be careful, with the diff read line by line. An agent
optimising to clear a hook would produce that shape far more often.

The C row is where the value is, and none of those edits could have been reached
by taking the suggested word.

## Four cases where no word swap is the right fix

1. **The flagged word is the precise term.** `prompt` in the Claude Code sense,
   `Effective uid` as POSIX, `key` for SSH keys. The fix is an exception, not an
   edit.
2. **The metaphor is doing real work.** "Content the mount does not **carry**"
   uses the transport sense correctly -- the mount conveys content across a
   boundary. Swapping to "contain" loses the direction of travel. The rewrite
   that worked, "fails to bring in", kept the transport and dropped the vagueness.
3. **The comment should be deleted, not reworded.** If a comment narrates the
   line below it, every word swap is a hack by construction. `Vocab.Narration`
   exists for this and says "delete" in its message.
4. **The sentence is fine and the word is a coincidence.** 749 of the 773 alerts
   in the first pass. Rejecting an alert has to be as cheap as taking it, or the
   pressure is all one way.

## Three mechanisms, in order of leverage

### 1. Stop shipping the answer in the message (done)

The message read `Use '%s' instead of '%s'.` -- an instruction, and the shortest
path to clearing it is the edit that shape A describes. Since this rule flags
the right line 95% of the time and names the right word 52%, that message was
also asserting a coin flip with full confidence. It now reads:

```
'carries' is an LLM register tell. Say what actually happens;
'contains' is a suggestion that is right about half the time.
```

The swap map stays a swap map, so the file is still the flat alphabetised list
it was meant to be; `%[2]s` and `%[1]s` reorder the pair in the message. What
changed is that there is no longer a ready-made minimal edit to reach for, and
the 52% figure is in front of whoever reads the alert.

### 2. Detect the wooden swap mechanically (done)

`.vale/wooden-fixes.sh` takes a git range, pairs removed and added comment lines
within each hunk, and reports any pair that differs by exactly one token where
that token pair is a key and its value in the swap map. Run against this repo's
own rewrite commits it finds all nine shape-A edits and none of the other 23.

```
$ .vale/wooden-fixes.sh a99961c~1..df30e72
src/allow.rs
  carries -> contains
    - The sidecar carries git and nothing else, so a session told it works with GitHub still
    + The sidecar contains git and nothing else, so a session told it works with GitHub still
```

It does not judge. A one-word swap is sometimes exactly right, and the script
says so. What it does is separate the edits that need a human eye from the ones
that visibly did more than clear the alert -- which is the distinction the alert
count cannot make on its own. Exits 1 on findings, so it can gate a pre-commit
hook; it is not wired to one here.

This is a ratchet on the fixer rather than on the text, which is the only place
a ratchet can catch this. No amount of tuning the rules distinguishes a good
one-word fix from a wooden one, because the difference is not in the words.

### 3. Prefer frames over words

`Vocab.Constructions` cannot be satisfied by a substitution: "it's not just X,
it's Y" has no one-token fix, and clearing it requires rewriting the sentence.
Rules whose only available fix is deletion or restructuring are hack-resistant
by construction. That is an argument for putting new tells into
`Constructions.yml` as multi-word frames wherever the tell has a frame, and
into `LLMRegister.yml` only when it genuinely is one word.

## What is left unsolved

Nothing here detects the second-order case: a rewrite that clears the alert,
changes several words, and still says nothing more than it did. `Vocab` measures
the surface. The judgement tier sketched in `REPORT.md` is what would read the
comment against the code and ask whether it earns its place, and until that
exists the diff is the only thing that catches it.

There is also no check that a fix does not net to zero across rules -- clearing
qr0005's "some minutes later" introduced a qr0026 pronoun, and the total alert
count went up by one. Comparing counts across the whole rule set before and
after would catch it; the baseline mechanism has the numbers already.
