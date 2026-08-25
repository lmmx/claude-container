# claude-container

A Rust runner that starts an agent in a podman container with a controlled route out: an
internal network, a squid proxy holding the allowlist, and optionally a git sidecar holding a
GitHub credential the container cannot read.

## Reading order

Read the smallest thing that answers the question. These are listed in that order.

1. **The code's own comments.** They explain why a line is the way it is, at the line. This
   codebase carries that weight deliberately; a change that invalidates a comment must edit it
   in the same diff.
2. **`docs/architecture.md`** when a change touches a trust boundary -- what the workspace may
   reach, what holds a credential, what a sidecar is permitted to be. It records assumptions
   only, and names no line numbers.
3. **`docs/journal/`** for what was observed on a specific date, including failures and their
   causes. Entries are snapshots and are not edited to stay current; a later entry supersedes
   an earlier one. `docs/JOURNAL.md` is the format they follow, and it is strict.
4. **`docs/plans/`** for intent that predates the implementation. Where a plan and the code
   disagree, the code is what runs and the disagreement belongs in a journal entry.

## Working here

- Assets under `assets/` are baked into images, not mounted, with the proxy's `squid.conf` as
  the exception. Editing one and rerunning without `--build` runs the previous version.
- `assets/git-policy-test.sh` runs under plain `sh` with no container and no network. Run it
  after any change to the gate.
- The development container carries no cargo; Rust changes are compiled on the host.
- An invariant spanning two files belongs in a test that reads both, rather than in prose in
  either.
