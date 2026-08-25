# 2026-08-25: Verifying `--probe` on Real Podman

The first session to run this repository's code against rootless podman, real Claude Code
and a real squid. `2026-08-24-probe-hardening.md` records what P1 through P8 do and lists
what had not been run; this entry records what running it established, what it falsified,
and the one difference it did not resolve.

The runs were made by the repository's owner on the host machine. The failures below were
found by the acceptance procedure, not by review.

## What was run

- `--probe --self-test` reaches `api.anthropic.com` and `example.com` through the gateway
  and reports `ALL REQUESTS PERMITTED` naming exactly those two hosts — the entrypoint
  override, `curl`'s presence in the workspace image, `HTTPS_PROXY` in the gateway layer
  and the log path are all confirmed by that one verdict.
- `--probe -p 'Reply with the single word OK.' --model haiku` reports
  `api.anthropic.com` with 9 requests and `mcp-proxy.anthropic.com` with 3.
- A default restricted run of a `WebFetch` prompt records
  `TCP_DENIED/403 CONNECT example.com:443` in the egress log, and the same prompt under
  `-n` returns the page title.
- `--git --allow anthropic-auth --allow github --teleport=session_018L43gzqSmAJSLCWSsqdtAc`
  resumes a claude.ai session inside the container.
- A deliberately malformed `squid.permissive.conf` produces the verdict
  `GATEWAY DID NOT START`.

## What the verification established

- `--probe` names `mcp-proxy.anthropic.com`, which `assets/squid.conf:6` does not permit —
  the baseline acl matches the exact host `api.anthropic.com` rather than the domain
  `.anthropic.com`, so a default run denies a host every session contacts.
- Adding `mcp-proxy.anthropic.com` to `~/.config/claude-container/squid.conf` removes the
  denials on the next run without a rebuild, the gateway mounting that file rather than
  baking it into an image (assets/compose.locked.yml:17).
- Claude Code honours `HTTPS_PROXY`: a restricted run's traffic appears in the tally, so
  the `NO PROXY TRAFFIC` verdict is not reached by the client the verdict was written to
  accuse.
- `podman compose up -d proxy` returns 0 for a proxy whose squid exits 1 immediately
  afterwards — `start_gateway` (src/main.rs:297-309) has nothing to refuse on, so
  report-time detection is the only detection point available and P1 needs no pre-run
  half.
- Teleport takes its session id in the form `session_018L43gzqSmAJSLCWSsqdtAc`, printed by
  the `/teleport` hint in the web session, which settles the spelling
  `2026-08-24-teleport-git-allowlist.md` recorded as inferred from a changelog.
- podman-compose 1.6.0 sets `com.docker.compose.service` alongside
  `io.podman.compose.service`, so the service filter in `egress::proxy_container`
  (src/egress.rs:128) selects correctly.

## What the verification falsified

- `assets/squid.permissive.conf` shipped without a trailing newline, so
  `echo 'http_access allow CONNECT cc_nosuch' >> assets/squid.permissive.conf` appended to
  the `cache_log` line rather than adding a directive — squid parsed the result, started
  normally, and the first attempt at reproducing D1 tested nothing.
- `assets/squid.conf`, `assets/verify-egress.sh` and `assets/Dockerfile.proxy` shipped
  without trailing newlines for the same reason, and all four files now end with one.
- `podman::quiet` read only stdout (src/podman.rs:146), and squid writes every diagnostic
  to stderr because `assets/squid.conf:30` directs `cache_log` at `stdio:/dev/stderr` —
  the egress log has never carried squid's own diagnostics for any session.
- `podman::quiet_combined` appends stderr to stdout (src/podman.rs:167) and is used for
  `logs` in `egress::proxy_logs` and `egress::teardown` (src/egress.rs:86,104), and the
  `GATEWAY DID NOT START` block remained empty on the host after that change — the stderr
  capture is a correct fix for a real defect and is not the cause of the empty block.
- Commit `4ab8bcc`'s message states that the stderr capture restores the `FATAL:` line to
  the `GATEWAY DID NOT START` block, which the host run after it disproves.

## The difference that is not resolved

- `podman logs` returns squid's `FATAL: Bungled /etc/squid/squid.conf line 15` on stderr
  for a proxy container started with `podman run -d`, with the `journald` log driver and
  exit code 1.
- `podman logs` returns nothing on either stream for the compose-created proxy container
  in the same state, reached through `egress::proxy_container` with the same filters.
- `egress::teardown` writes the same empty capture to the egress log, so three consecutive
  broken-gateway sessions appear there as headers followed by no lines — the report and
  the log agree, and both are empty.
- `probe::report` prints `the proxy container is not running, and its log came back empty`
  and names `squid -k parse` as the command that recovers the cause
  (src/probe.rs:193-194, 230-235) — claiming squid states the cause above when nothing is
  above would repeat, one level down, the defect the verdict exists to fix.

## Not verified

- Why `podman logs` retains a `podman run` container's output and not a compose-created
  one's is unestablished: the log driver, the creation path and the exit timing are each
  untested as the cause.
- `.github/workflows/ci.yml` has still never executed; the `squid -k parse` job's check was
  run by hand under docker rather than by the workflow.
- The teleport run resumed a session whose branch had been deleted, so
  `Session resumed without branch: Failed to checkout branch` is the only branch-handling
  behaviour observed.
- `--self-test` under a gateway that starts correctly is verified; `--self-test` against a
  gateway that is slow rather than dead is unrun.
- P9 is not implemented, so `assets/verify-egress.sh:7-8` still instructs the operator to
  start a listener by hand.

## Current State

- `--probe` reports `ALL REQUESTS PERMITTED`, `SOME REQUESTS WERE DENIED`,
  `NO PROXY TRAFFIC` and `GATEWAY DID NOT START` against rootless podman, podman-compose
  1.6.0 and squid 6.9.
- `--self-test` runs two `curl` requests through the gateway in place of Claude Code and
  reports the two hosts they reach (src/probe.rs:65-84).
- `probe::report` distinguishes an empty proxy log from one carrying a diagnostic and
  prints a recovery command for the empty case (src/probe.rs:193-196, 228-241).
- `podman::quiet_combined` captures a container's stderr as well as its stdout
  (src/podman.rs:167).
- `assets/squid.conf`, `assets/squid.permissive.conf`, `assets/verify-egress.sh` and
  `assets/Dockerfile.proxy` end with a newline, so a line appended with `>>` is parsed as
  a directive.
- 78 tests pass with `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check`
  clean.

## Stubbed

- The `GATEWAY DID NOT START` verdict prints a recovery command rather than the proxy's
  diagnostic whenever `podman logs` returns nothing for the exited container
  (src/probe.rs:228-236).

## Missing

- No code path establishes why `podman logs` returns nothing for a compose-created proxy
  that exited immediately.
- No code path captures the gateway's output at start time, which is the alternative to
  reading it back after the container has died.
- `--precondition` has not been run on this host, so `internal: true` is honoured by
  assumption rather than by measurement in this session.
- P9 is not implemented: no `TcpListener` is bound by the runner for
  `assets/verify-egress.sh`'s host-services section.

## Divergence

- Commit `4ab8bcc`'s message states that capturing stderr restores the `FATAL:` line to
  the `GATEWAY DID NOT START` block; the block is still empty on the host after that
  commit.
- `docs/journal/2026-08-24-probe-hardening.md` lists `--self-test`, the entrypoint
  override and the teleport id spelling as unverified, all three of which this entry
  records as verified.
