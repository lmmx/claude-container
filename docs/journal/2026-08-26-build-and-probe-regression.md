# 2026-08-26: Building the Binary and Two Regressions Found Verifying It

The first session to build and install this repository's binary and run it against real
Podman since `2026-08-25-probe-verification.md`. It found one bug in the change it set out
to make and two more, unrelated, while confirming CI against the resulting PR.

## Current State

- `cargo install --path .` builds and installs `claude-container` on the host; the
  development container carries no cargo, so this and every fix below ran on the host, per
  `CLAUDE.md`
- `claude-container --precondition` passes against rootless Podman 4.9.3 and podman-compose
  1.0.6, installed via `apt` for this session: `internal: true` is honoured, `caged` has no
  route out, and no external DNS resolves from inside it
- `assets/compose.yml:23-24` mount `${CLAUDE_HOST_JSON}` and `${CLAUDE_HOST_DIR}` directly,
  with no `${VAR:-default}` fallback — `podman::base` (podman.rs:77-92) always sets both
  env vars from `host::HostConfig::resolve` (host.rs:99-121), which never returns an unset
  value, so the fallback text was dead code from the runner's own invocations
- podman-compose 1.0.6's interpolator does not support a `${HOME}` reference nested inside
  another `${VAR:-default}`: against the previous
  `${CLAUDE_HOST_JSON:-${HOME}/.claude-container.json}`, it stopped at the first `}`,
  substituted `CLAUDE_HOST_JSON`, and appended the remaining default text as a literal
  suffix, producing the volume source
  `/root/.claude-container.json/.claude-container.json}:/home/node/.claude.json` in the
  merged compose config — reproduced against podman-compose 1.0.6 before the fix and
  confirmed clean after it
- `src/gitgateway.rs:393-398,411-417,426-433` wrap three `assert!`/`assert_eq!` calls that
  the CI toolchain's rustfmt (rustc 1.98.0, `dtolnay/rust-toolchain@stable`) reformats and
  the repository's checked-in formatting did not — reformatted with
  `cargo fmt -- src/gitgateway.rs`; this was already failing `cargo fmt --check` on
  `master` at `94428bf`, the commit that introduced the file, independent of any change
  this session made
- `main.rs:188-196` skips `require_serving` (main.rs:423-450) for the `"proxy"` service
  specifically when `args.probe` is set, so a proxy that dies at startup under `--probe`
  reaches `probe::report`'s own dead-gateway path (`probe.rs:220`) instead of
  `require_serving`'s hard exit; `git-gateway` still goes through `require_serving` in
  every mode, `--probe` included, since `probe::report` carries no report of its own for
  that sidecar (`2026-08-25-git-gateway.md`'s Missing section)
- Before that change, `require_serving` ran unconditionally over every entry of `services`
  (main.rs:186-191 before this session), which includes `"proxy"` whenever the gateway is
  on — `require_serving`'s own doc comment is written entirely in terms of the SSH sidecar
  and DNS resolution and never mentions the proxy, consistent with it having been written
  for `git-gateway` alone and swept the proxy in by sharing the loop
- `tests/end_to_end.rs::a_gateway_that_exited_is_named_rather_than_the_client` passes
  against the `require_serving` change; it failed identically, with the same panic on
  `tests/end_to_end.rs:189`, against a fresh clone of `origin/master` at `94428bf` before
  this session made any change of its own, confirming the regression predates this
  session's diff
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test
  --all-targets` (57 tests: 48 in the binary and `tests/cli.rs`, 9 in
  `tests/end_to_end.rs`), and `sh assets/git-policy-test.sh` (31 cases) all pass against
  the merged state (`6058937`)
- CI on the merged PR (lmmx/claude-container#5) reports green on `test, clippy, fmt`,
  `generated allow.conf loads`, and `the sidecar's forced command refuses what it should`;
  a separate, non-workflow commit status `pre-commit.ci - pr` reports
  `error: private repos require a paid plan` on both this merge and the one immediately
  before it (`94428bf`, lmmx/claude-container#4) — a Marketplace-app billing restriction on
  private repositories, unconnected to any change in either PR

## Missing

- No `claude-auth-workspace` or `proxy` image has been built to completion in this
  session: the proxy image's `apk add squid` step could not reach
  `dl-cdn.alpinelinux.org` from inside this session's own sandboxed remote-execution
  environment, which proxies only the host process's own HTTPS calls and not arbitrary
  containers Podman builds — a property of this session's environment rather than of the
  code, and unresolved here
- No interactive Claude Code login, no completed `--probe` run against a live gateway, and
  no git-gateway sidecar traffic have been exercised against real Podman in this session;
  verification stopped at `--precondition`, at the merged podman-compose config for the
  mount fix, and at the unit and end-to-end suites (which stub `podman` as a shell script,
  per `tests/end_to_end.rs:1-12`) for the other two

## Divergence

- None recorded against `README.md` or `docs/plans/` in this session; the `fmt` and
  `require_serving` fixes correct code against its own prior tests rather than against
  documented claims
