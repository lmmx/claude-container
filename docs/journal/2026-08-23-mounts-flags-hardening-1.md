# 2026-08-23: Mounts, Flags and Hardening

## Current State

### Entrypoint

- `compose.yml` sets `entrypoint: ["claude", "--dangerously-skip-permissions"]` on the `claude-auth-workspace` service (compose.yml:13) — arguments given after the service name on `podman compose run` append to that entrypoint as the command.
- `compose.headless.yml` sets `tty: false` and `stdin_open: false` and carries no `entrypoint` key, so headless and interactive runs share one claude command line (compose.headless.yml:1-4).
- `Dockerfile.claude` retains `CMD ["claude", "--dangerously-skip-permissions"]` for bare `podman run` invocations, annotated as overridden by the compose entrypoint (Dockerfile.claude:59-61).

### Hardening

- `compose.yml` applies `cap_drop: [ALL]`, `security_opt: [no-new-privileges:true]` and `pids_limit: 2048` to the workspace service (compose.yml:18-21).
- `Dockerfile.claude` clears setuid and setgid bits across the image filesystem in a `find -perm /6000` pass placed before the `USER node` directive (Dockerfile.claude:45-48).
- `cgroup_limits_available` reads `/sys/fs/cgroup/user.slice/user-$(id -u).slice/cgroup.controllers` for a delegated `memory` controller, returning success when the file cannot be read (claude-container:325-331) — rootless podman fails the run rather than ignoring `mem_limit` when the controller is absent.
- `mem_limit` and `memswap_limit` reach the container through the generated compose override rather than `compose.yml`, gated on `cgroup_limits_available`, and print a warning naming cgroups v2 delegation when the probe fails (claude-container:345-353).
- `CLAUDE_CONTAINER_MEM` sets the memory cap and defaults to `4g`, with the value `none` suppressing both limit keys (claude-container:16, claude-container:345).

### Claude Code flag passthrough

- The argument loop parses 13 Claude Code flags into the `CLAUDE_ARGS` array, which appends to the `podman compose run` command line ahead of the prompt (claude-container:118-220, claude-container:409-417).
- `-p`, `--print` and `--prompt` set `HEADLESS=1`, append `--print` to `CLAUDE_ARGS`, and store the prompt separately for placement as the final positional argument (claude-container:149-155, claude-container:412-414).
- `has_opt_val` accepts a following token as an optional flag value only when the token neither begins with `-` nor names an existing directory (claude-container:111-113) — directories arrive as positional arguments, so `-r ~/repo` reaches the session picker while `-r abc123` resumes by id.
- `-r/--resume` and `--debug` route their optional value through `has_opt_val` (claude-container:160-167, claude-container:195-203).
- `--model` and `--effort` take a required value, and `usage()` enumerates the accepted values for both (claude-container:66-72, claude-container:174-179).
- `--append-system-prompt`, `--output-format` and `--json-schema` share one case arm taking a required value (claude-container:181-186).
- `--cloud`, `--teleport`, `--remote-control` and `--rc` accumulate into `REMOTE_FLAGS`, which prints a warning naming `claude.ai` and `squid.conf` when the gateway runs with the allowlist active (claude-container:188-193, claude-container:312-316).
- `--` appends every remaining argument to `CLAUDE_ARGS` without inspection (claude-container:205-209).
- An unrecognised argument beginning with `-` terminates the run with an error naming `--` as the passthrough route (claude-container:210-214) — unrecognised arguments previously fell through to `POSITIONAL_ARGS` and were read as the workspace directory.
- `need_val` terminates the run when a value-taking flag ends the argument list (claude-container:100-106).

### Directory mounts

- The first positional argument resolves through `resolve_dir` to `WORKING_DIR` and mounts at `/workspace` via the `CONTEXT` environment variable, which also serves as the compose build context (claude-container:234-235, compose.yml:5, compose.yml:16).
- Positional arguments after the first mount read-write at `/mnt/<basename>`, and each `--ro DIR` occurrence mounts read-only at `/mnt/<basename>` (claude-container:271-276).
- `add_mount` records each basename in the `MOUNT_SEEN` associative array and terminates the run when a second directory yields a basename already present, printing both absolute paths (claude-container:249, claude-container:256-262) — two such directories otherwise resolve to a single `/mnt/<basename>` target.
- `add_mount` appends `--add-dir /mnt/<basename>` to `ADD_DIRS` for every extra mount (claude-container:268) — Claude Code confines tool access to the working directory tree, so a mount outside `/workspace` carries no agent-reachable path without the flag.
- `--ro-workspace` emits a `${WORKING_DIR}:/workspace:ro` volume entry into the generated override (claude-container:339-341).
- `resolve_dir` returns non-zero for a path that is not a directory, and both call sites terminate the run naming the offending argument (claude-container:115, claude-container:234-235, claude-container:253-254).
- `SELINUX_OPT` takes the value `,z` when `getenforce` reports `Enforcing` and appends to every generated mount option string (claude-container:242-245, claude-container:264, claude-container:340) — the `Z` option carries a recursive in-place relabel of the host directory and appears nowhere in the script.
- Extra mounts and memory limits write to a `mktemp` file matching `claude-container-override.XXXXXX.yml`, appended last to `COMPOSE_ARGS` after the locked, permissive and headless layers (claude-container:335-360) — compose files carry no syntax for a variable-length volume list.

### Teardown and logging

- `cleanup` removes the generated override file and calls `teardown_gateway` when `GATEWAY` equals 1, registered as the single `EXIT` trap covering every mode (claude-container:387-392) — the prior `trap teardown EXIT` sat inside the gateway branch, leaving `--no-gateway` runs with no trap and the override file in `TMPDIR`.
- The egress log header records the egress mode, `headless` or `interactive` derived from `HEADLESS`, the workspace path, the workspace mount mode, the `/mnt` mount list and the `CLAUDE_ARGS` contents (claude-container:365-380).
- The egress log header keeps the timestamp in field 2, matching the `awk` extraction documented in README.md:179-180.

### verify-egress

- `probe_write` creates and removes `.write-probe` under `/workspace` and under each `/mnt/*` entry, printing `writable` or `not writable` per path (verify-egress.sh:72-85).
- `verify-egress.sh` runs `find` across `/workspace` and `/mnt` to depth 4, pruning `node_modules` and `.git`, matching `.env`, `.env.*`, `.npmrc`, `.netrc`, `.pypirc`, `id_rsa`, `id_ed25519`, `*.pem` and `credentials`, and printing up to 20 hits (verify-egress.sh:92-107).
- The mount-mode and secret-file sections print outside the `PASS` and `FAIL` counters, leaving the exit status of verify-egress.sh driven by the allowlist, route, host-service and filesystem checks (verify-egress.sh:70-109).

## Missing

- The auth/config split has no code — `compose.yml` mounts `${CLAUDE_HOST_DIR}` read-write at `/home/node/.claude` (compose.yml:15), no second volume holds `.credentials.json`, and the repository contains no container entrypoint script.
- The compose project name derives from the runner's own directory rather than from the invocation, so concurrent runs share one proxy container, one log capture and one `podman compose down` (claude-container:367-369, claude-container:381-383).
- `--background` and `--advisor` carry no case arm in the argument loop and reach claude only through `--` (claude-container:118-220).
- Volume-list merge behaviour across `-f` overrides carries no verification — the development container holds no podman binary (`which podman` returns nothing), and every extra mount depends on podman-compose merging the service `volumes` list rather than replacing it.
- Flag arity for `--json-schema`, `--debug`, `--cloud` and `--teleport` derives from documentation rather than from `claude --help` output inside the image (claude-container:181-203).
- `IMAGE_NAME` receives a value at claude-container:12 and no subsequent line reads the variable.
- Argument parsing, override generation and teardown were exercised against a stub `podman` placed on `PATH`; podman-compose, squid and the workspace image ran at no point.

## Divergence

- README describes the restricted allowlist as "Anthropic only" (README.md:66) and instructs commenting out the two `anthropic_auth` lines after first login (README.md:59) — `squid.conf` carries both lines uncommented, so `claude.ai`, `platform.claude.com` and `console.anthropic.com` pass the allowlist until edited by hand (squid.conf:7, squid.conf:12).
- README lists `CLAUDE_CODE_VERSION` in `Dockerfile.claude` under a heading stating versions are pinned deliberately (README.md:234-239) — `Dockerfile.claude` defaults the build argument to `latest` (Dockerfile.claude:3), and `npm install -g @anthropic-ai/claude-code@latest` resolves at build time (Dockerfile.claude:57).
- README documents `--ro DIR` and `--ro-workspace` as producing read-only mounts (README.md:94-95, README.md:105-108) — both depend on podman-compose merging the generated override's `volumes` list into the base list, which no run in this repository has confirmed.
