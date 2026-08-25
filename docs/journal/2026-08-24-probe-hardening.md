# 2026-08-24: Making `--probe` Trustworthy

Implementing P1 through P8 of `docs/plans/2026-08-24-probe-trustworthiness.md`. P9 is
deferred by that document and is not implemented here.

This is the first session on this repository with a working crates.io registry, so it is
the first in which `cargo test`, `cargo clippy` and `cargo fmt` have run against the
dependency graph `Cargo.toml` declares rather than against a git-clone overlay. It is also
the first in which a generated `allow.conf` has been handed to a real squid.

## The defect

- `probe::verdict` returned `Verdict::NoTraffic` for any log that produced an empty tally,
  and the accompanying text named a client ignoring `HTTPS_PROXY` as the cause — four
  conditions produce an empty tally and three of them are not the client.
- `egress::proxy_container` filtered with `podman ps -aq`, which matches an exited
  container, so a squid that died during configuration parsing still resolved to a
  container id whose `podman logs` output the probe then read as an access log.
- `tally` discarded every line whose field 0 does not parse as `f64`, and squid writes its
  diagnostics with a `2026/08/24 23:33:42|` prefix — the `FATAL:` line naming the cause
  was dropped by the same parser that then reported no traffic.
- `tally` extracted the host as `f[6].rsplit_once(':')`, which holds for a CONNECT target
  and splits `http://example.com/` at the scheme — a denied `GET` was tallied under the
  host `http`.
- `probe::report` took the log alone, so a container that exited in under a second and a
  client that occupied the full 60-second deadline reached the verdict as the same input.
- No `.github/workflows` directory existed, so nothing ran `cargo test` or validated the
  squid fragment this program generates and mounts on every run.

## What was built

### The gateway's own state (P1)

- `egress::proxy_container` takes a `Scope` (src/egress.rs:123-128), where
  `Scope::Running` spells `podman ps -q` and `Scope::Any` spells `podman ps -aq` —
  teardown reads the log of an exited proxy through `Scope::Any` and the probe asks
  liveness through `Scope::Running`.
- `egress::proxy_running` reports whether the gateway is serving (src/egress.rs:115).
- `probe::Verdict::GatewayDown` carries the proxy's log verbatim (src/probe.rs:90) and
  outranks the tally, so a proxy that served traffic and then exited is reported as down
  rather than as a successful run (src/probe.rs:171-174).
- `probe::report` prints that log unparsed under a `GATEWAY DID NOT START` heading
  (src/probe.rs:193-201) — parsing it as an access log is what discarded the cause.
- `main` reads liveness before teardown and after the run, so the verdict describes the
  gateway at report time (src/main.rs:187-194).

### The run's own outcome (P2)

- `podman::wait_with_timeout` returns the exit code together with the elapsed duration
  (src/podman.rs:125-143), which the deadline test at src/podman.rs:136 already measured.
- `probe::RunEnd` distinguishes `Exited(code)`, `Deadline` and `NotRun` (src/probe.rs:38),
  because a command that occupied the deadline had the opportunity to make a request and
  one that never started did not.
- `probe::Outcome` carries liveness, the `RunEnd` and the elapsed duration into
  `probe::report` (src/probe.rs:48-57).
- A `NoTraffic` verdict under `RunEnd::Exited(c)` with a non-zero `c` prints the code and
  the duration and states that the run's own failure accounts for the silence
  (src/probe.rs:246-251).
- The unqualified client-side explanation is printed only under `RunEnd::Exited(0)` and
  `RunEnd::Deadline` (src/probe.rs:240-245) — the conditions under which the client is the
  remaining explanation.

### Both target forms (P3)

- `probe::target_host` takes a squid target and returns `Option<&str>`
  (src/probe.rs:110-123), so the cases are enumerable in tests without assembling log
  lines.
- A target containing `://` has its scheme stripped, its authority taken up to the first
  `/`, and a trailing `:port` removed, in that order — removing the port first would
  strike the scheme's colon.
- A target of `-`, a target beginning `error:`, and a target with an empty authority yield
  `None` and are excluded from the tally rather than entered under a fabricated host.

### Continuous integration (P4)

- `.github/workflows/ci.yml` runs `cargo fmt --check`, `cargo clippy -- -D warnings` and
  `cargo test` on push and pull request.
- A second job builds `assets/Dockerfile.proxy` and runs `squid -k parse` against the
  baseline plus a generated `allow.conf` for each group, for all four groups together, and
  for the empty selection — the empty case is included because
  `Assets::write_allow_fragment` emits the file on every run (src/assets.rs:116) and squid
  refuses to start on a missing include.
- The same job parses `assets/squid.permissive.conf` on its own, which is the file every
  `--probe` and every `-n` run mounts and which carries no include line.
- `examples/allow-fragment.rs` prints the fragment a selection compiles to, so CI validates
  the output of `allow::fragment` rather than a fixture pasted into the workflow.
- `Cargo.lock` is removed from `.gitignore` and committed, resolving `usage-rs` to 6.4.0
  for CI and for a developer alike.

### `--probe` and `--allow` (P5)

- `--probe` declares `conflicts("--no-gateway", "--allow")` (src/cli.rs:93) — the probe
  mounts the permissive configuration through `Assets::squid_conf_for`
  (src/assets.rs:104), which carries no include line, so a selected group could not take
  effect and naming it in the output stated something untrue.

### `--self-test` (P6)

- `--self-test` requires `--probe` (src/cli.rs:104) and replaces the entrypoint with
  `/bin/sh` running two `curl` requests, to `api.anthropic.com` and to `example.com`
  (src/probe.rs:65-84).
- The entrypoint override is passed as `podman compose run --entrypoint` before the
  service name (src/main.rs:279-294), because the workspace service's entrypoint is
  `claude --dangerously-skip-permissions` (assets/compose.yml:13) and arguments after the
  service name would reach that rather than replace it.
- A `NoTraffic` verdict under `--self-test` names the harness and the gateway wherever the
  client would otherwise be accused (src/probe.rs:231-239) — `curl` reads `HTTPS_PROXY`, so
  the client is not among the available explanations, while a self-test that exited
  non-zero still reads as explained by that exit.
- The egress log header records `mode=self-test` (src/main.rs:146-152), so the two hosts
  the mode contacts are distinguishable in the log from a session's own traffic.

### `include` and `includeIf` in `--git` (P7)

- `host::gitconfig_credential_warnings` names an `[include]` or `[includeIf ...]` section
  with its line number (src/host.rs:159-171) — `--git` mounts one file and git resolves
  those directives against paths that are not mounted, so a configuration holding its
  identity behind `[includeIf "gitdir:~/work/"]` reaches the container without the
  `user.email` that `git commit` needs.
- Section headers are matched case-insensitively and a commented header is skipped, and
  the `path` key is not matched, because git permits a section's keys on the header's own
  line.
- Resolving the directives is out of scope: matching git's `gitdir` patterns against the
  workspace path is a larger piece of work than stating that the mounted file is partial.

### `allow::BASE` (P8)

- `allow::BASE` is deleted, and the doc comment above `allow::GROUPS` (src/allow.rs:22-26)
  states that `api.anthropic.com` is permitted by the `anthropic_api` acl in
  `assets/squid.conf:6` and has no second copy in Rust.

## What the plan got wrong

Corrections applied to `docs/plans/2026-08-24-probe-trustworthiness.md`:

- D1 cites `assets/squid.conf:8` for `cache_log stdio:/dev/stderr`, which is at
  assets/squid.conf:30; line 8 is the commented-out `anthropic_tel` acl.
- D4 cites `allow::warn_if_fragment_unreachable` at src/allow.rs:95-104, which is
  `Assets::warn_if_fragment_unreachable` at src/assets.rs:126-143; src/allow.rs:95-104 is
  `INCLUDE_LINE` and `baseline_includes_fragment`.
- D8 cites assets/verify-egress.sh:52 for the `GW` assignment, :53-55 for the skipped
  section, :57-60 for the host-services loop and :31-38 for the five denied hosts; those
  are at :50, :51-52, :55-58 and :29-36.

## What the code got wrong

- `src/allow.rs` asserted in a test comment that squid ACL names cannot contain hyphens —
  squid 6.9 parses `acl cc-bad dstdomain .example.com` and starts with it, so the
  underscore substitution is this project's naming convention and the comment now says so.
- `docs/journal/2026-08-24-teleport-git-allowlist.md` records the same claim as the reason
  for the substitution, and is left unedited as a record of what was believed at the time.

## Testing

- 77 tests pass under `cargo test`: 25 unit, 43 in `tests/cli.rs`, 9 in
  `tests/end_to_end.rs`.
- `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check` are clean.
- `tests/end_to_end.rs` runs the compiled binary against a stub `podman` shell script on
  `PATH`, with `HOME` and the XDG directories pointed at a temporary tree, and asserts the
  compose command lines it issues, the report it prints, the fragment it writes and the
  egress log it appends.
- The stub answers `ps -q` and `ps -aq` separately, so a proxy that exited is expressible:
  the run that reads `GATEWAY DID NOT START` from a `FATAL:` log is the same code path D1
  described (tests/end_to_end.rs:159-179).
- `probe::target_host` is pinned against `http://example.com/`, `http://example.com:8080/x`,
  `api.anthropic.com:443`, `-`, `error:invalid-request` and `http:///path`
  (src/probe.rs:356-407).
- `squid -k parse` was run against the baseline plus the generated fragment for each of
  the six selections CI checks, inside an image built from `assets/Dockerfile.proxy`, and
  each exited 0 — the first validation of a generated `allow.conf` in this repository.
- The image built for that run adds this session's TLS CA to alpine's trust store so `apk`
  can fetch, and is otherwise `assets/Dockerfile.proxy` verbatim; `apk add squid=6.9-r0`
  resolves on `alpine:3.20` as pinned.
- D1 was reproduced against real squid rather than only in tests: a container mounting a
  fragment that references an undefined acl exits 1, writes `FATAL: Bungled
  /etc/squid/conf.d/allow.conf line 1` to its log, is absent from `ps -q` and present in
  `ps -aq`.
- `squid -k parse` exits 1 on an undefined acl reference and on an unrecognised directive,
  and exits 0 on an empty acl, a hyphenated acl name and a truncated `http_access` line —
  the CI job catches the fragment defects that stop squid starting and not every defect.
- `docker compose up -d proxy` returns 0 for a proxy whose squid exits 1 immediately
  afterwards, so under docker compose there is nothing for a pre-run refusal to read.

## Not verified

This section is superseded by `2026-08-25-probe-verification.md`, which records the first
runs against rootless podman and real Claude Code — `--self-test`, the entrypoint
override, the `--probe` verdicts and the teleport session id spelling are all verified
there, and two defects this entry does not know about were found by those runs.

Nothing here has run against podman, against a real Claude Code, or against a gateway
carrying a session's traffic. Specifically:

- The squid runs above used docker 29.3.1 rather than rootless podman, so the `ps -q`
  against `ps -aq` distinction P1 depends on is confirmed for docker's CLI and inferred
  for podman's.
- `docker compose` returning 0 for an exited proxy is not evidence about
  `podman compose up -d proxy`, which is the call `start_gateway` makes
  (src/main.rs:297-309) and the subject of the plan's first open question — no pre-run
  refusal is implemented.
- `podman compose run --entrypoint` is asserted only in the compose argv the stub records
  (tests/end_to_end.rs:191-209); whether podman-compose accepts the flag in that position
  is unobserved.
- `--self-test` has produced no verdict: whether `curl` is present in the workspace image,
  whether it reaches the proxy through the `HTTPS_PROXY` the gateway layer sets
  (assets/compose.locked.yml:24-27), and what the two requests are logged as, are all
  unrun.
- `.github/workflows/ci.yml` has never executed. Its first job's three commands were run
  locally and pass; its second job's `docker build` and `squid -k parse` steps were
  reproduced by hand rather than by the workflow, and the workflow's own YAML, the
  `dtolnay/rust-toolchain` and `Swatinem/rust-cache` steps and the `$RUNNER_TEMP` mount
  path are unexecuted.
- `probe::target_host`'s handling of real non-CONNECT log lines is pinned against fixtures
  written from squid's documented native format, not against lines squid emitted.
- The `GATEWAY DID NOT START` verdict has never been printed by a run against podman; the
  `FATAL:` text it was tested with is the text real squid produced under docker.
- P9 is not implemented, so `assets/verify-egress.sh` still instructs the operator to run
  `python3 -m http.server 8765` (assets/verify-egress.sh:7-8) and its host-services
  section is still skipped under any gateway run.

## Current State

- `probe::report` takes the log, the gateway's liveness and the run's outcome, and returns
  one of `GATEWAY DID NOT START`, `NO PROXY TRAFFIC`, `SOME REQUESTS WERE DENIED` and
  `ALL REQUESTS PERMITTED` (src/probe.rs:187).
- `egress::proxy_container` takes a `Scope`, so `podman ps -q` and `podman ps -aq`
  semantics are both reachable (src/egress.rs:123-128).
- `probe::target_host` resolves a CONNECT target and an absolute-URL target to the same
  host, and excludes `-` and `error:...` (src/probe.rs:110-123).
- `--self-test` requires `--probe` and replaces the entrypoint with two `curl` requests
  (src/cli.rs:104, src/probe.rs:65-84).
- `--probe` conflicts with `--allow` and with `--no-gateway` (src/cli.rs:93).
- `host::gitconfig_credential_warnings` names an `include` or `includeIf` section with its
  line number (src/host.rs:159-171).
- `.github/workflows/ci.yml` declares a test/clippy/fmt job and a `squid -k parse` job.
- 77 tests pass with clippy and fmt clean.

## Stubbed

- `.github/workflows/ci.yml` exists and has never executed, its two jobs' commands having
  been run by hand instead.

## Missing

- No pre-run refusal exists in `start_gateway` for a gateway whose squid exits after
  container creation (src/main.rs:297-309).
- P9 is not implemented: no `TcpListener` is bound by the runner, so
  `assets/verify-egress.sh:7-8` still instructs the operator to start a listener.
- `allow::fragment` output is validated by CI only, with no test in the crate asserting
  that squid loads it.

## Divergence

- `docs/journal/2026-08-24-teleport-git-allowlist.md` states that squid ACL names cannot
  contain hyphens; squid 6.9 parses and starts with `acl cc-bad dstdomain .example.com`.
- `docs/journal/2026-08-24-teleport-git-allowlist.md` reports 51 tests passing under a
  `.cargo` patch overlay; a normal `cargo test` on this branch runs 77.
