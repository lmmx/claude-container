# 2026-08-31: Git Upstream

## Current State

- `--git-upstream DEST` starts the git sidecar against a host other than GitHub, taking
  `user@host` with an optional `:port`, and carries `conflicts("--no-gateway")` and
  `group = "git-upstream"` (cli.rs)
- `--github` carries the same `group = "git-upstream"`, and the struct-level
  `group("git-upstream")` declares neither `required` nor `multiple`, so naming both flags
  fails at parse time (cli.rs)
- `--git-push` and `--git-known-hosts PATH` carry `requires("--git-upstream")`, and
  `--git-push` is what raises a `--git-upstream` run from `Access::Read` to `Access::Push`
  (cli.rs, main.rs `resolve_git_gateway`)
- `--git-key` and `--git-repo` carry no `requires`, and `Args::sidecar_flag_without_sidecar`
  returns the first of the two named by a run that started no sidecar — `usage-rs`'s
  `requires` is a conjunction over flag selectors with no spelling for "one of this group",
  and `GroupMeta` is not addressable from a `requires` list (cli.rs)
- `main` calls `Args::sidecar_flag_without_sidecar` before resolving the workspace and exits
  naming both flags that start a sidecar (main.rs)
- `gitgateway::Upstream` holds a user, a host and an optional port; `Upstream::parse`
  rejects a destination with no `@`, an empty user or host, a non-numeric port, a host
  outside `[A-Za-z0-9._-]`, and a user containing whitespace or `/` (gitgateway.rs)
- `Upstream::is_github` requires the port to be absent as well as the user and host to match,
  since `assets/Dockerfile.gitgateway` keyscans an entry spelled unbracketed and ssh consults
  the bracketed `[host]:port` form on every port but 22 (gitgateway.rs)
- `gitgateway::url_rewrite` takes an `&Upstream` and emits the three GitHub spellings
  unchanged for a GitHub upstream (gitgateway.rs)
- `gitgateway::url_rewrite` emits two `[url]` sections for a non-GitHub upstream:
  `git-gateway:` for the scp-like spellings and `git-gateway:/` for the `ssh://` ones — git
  rewrites a url prefix and leaves the remainder, so `ssh://u@h/srv/git/x.git` reaching the
  gate as `/srv/git/x.git` depends on the target keeping the slash
- `gitgateway::url_rewrite` emits the userless spellings (`umbrel.local:`,
  `ssh://umbrel.local/`) alongside the `user@host` ones, and both the ported and unported
  `ssh://` spellings when the upstream names a port
- `gitgateway::url_rewrite` emits no `https://` line for a non-GitHub upstream
- Four remote spellings run through `git ls-remote` against a stub `GIT_SSH_COMMAND` with the
  generated rewrite as `GIT_CONFIG_SYSTEM` produce `git-gateway git-upload-pack
  '/home/umbrel/git/chez.git'`, `'git/chez.git'`, `'/srv/git/x.git'` and `'x.git'`
- `gitgateway::upstream_known_hosts` runs `ssh-keygen -F <name> -f <source>`, keeps the
  non-comment lines of its stdout, and returns an error naming `ssh-keyscan` when the result
  is empty — `ssh-keygen -F` prints `# Host ... found: line N` above each match and exits 1
  for no match on some versions and 0 on others, so the lines are read rather than the status
- `gitgateway::upstream_known_hosts` has no `ssh-keyscan` fallback (gitgateway.rs)
- `gitgateway::Session::prepare` takes one `gitgateway::Request` rather than three arguments,
  and writes the upstream's `known_hosts` into the run directory at 0644 through
  `write_readable` when the request carries one (gitgateway.rs)
- `gitgateway::Session::compose_env` replaces `main::git_gateway_env` and emits twelve
  variables, three of them new: `CLAUDE_GIT_UPSTREAM`, `CLAUDE_GIT_UPSTREAM_PORT` and
  `CLAUDE_GIT_UPSTREAM_KNOWN_HOSTS` (gitgateway.rs)
- `CLAUDE_GIT_UPSTREAM_KNOWN_HOSTS` carries the in-container path
  `gitgateway::UPSTREAM_KNOWN_HOSTS` when the run mounts a file and the empty string for
  `--github`, and `assets/git-policy` reads an empty value as the baked
  `/etc/ssh/github_known_hosts`
- `gitgateway::tests::every_compose_variable_the_sidecar_sets_is_read_by_its_layer` reads
  `assets/compose.gitgateway.yml` and asserts each name `compose_env` emits appears as a
  `${NAME` substitution in it
- `gitgateway::tests::the_gate_falls_back_to_the_key_the_image_scanned` reads
  `assets/git-policy` and `assets/Dockerfile.gitgateway` and asserts the `DEFAULT_KNOWN_HOSTS`
  the gate compiles in is the path the Dockerfile keyscans into
- `host::resolve_host` resolves a name through `ToSocketAddrs`, which reaches getaddrinfo and
  therefore `nsswitch.conf` and `nss-mdns`, returns an IPv4 address in preference to an IPv6
  one, and returns a literal address unchanged (host.rs)
- `resolve_git_gateway` calls `host::resolve_host` and `gitgateway::upstream_known_hosts`
  before `Session::prepare` for a non-GitHub upstream, and exits naming `getent hosts` when
  resolution fails (main.rs)
- `resolve_git_gateway` records no address when the resolved address equals the host as
  written, so an upstream named by address pins nothing (main.rs)
- `resolve_git_gateway` exits on a missing key for any `--git-upstream` run, at either access
  level, rather than continuing without the sidecar as a bare `--github` run does — a
  `--git-upstream` run grants no allowlist group and no second transport, so a session
  without the sidecar carries nothing (main.rs)
- `compose::UpstreamLayer` carries the upstream's host, its resolved address and the path to
  its `known_hosts`, and `compose::PlanInput` holds one as `git_upstream: Option<...>`
  (compose.rs)
- `compose::git_gateway_body` emits an `extra_hosts` entry only when the layer carries an
  address, and always emits the `known_hosts` volume at
  `gitgateway::UPSTREAM_KNOWN_HOSTS` read-only with the run's SELinux option appended
  (compose.rs)
- `compose::override_yaml` emits a service block per non-empty body and returns `None` when
  both are empty, so a `--github` run with no mounts and no memory limit generates no file
  (compose.rs)
- The generated override for a `--git-upstream umbrel@umbrel.local` run resolving to
  192.168.1.42 carries `extra_hosts: - "umbrel.local:192.168.1.42"` and the `known_hosts`
  volume under a `git-gateway:` key, and names `umbrel.local` nowhere under
  `claude-auth-workspace:`
- `assets/compose.gitgateway.yml` sets `GIT_GATEWAY_PORT` from `CLAUDE_GIT_UPSTREAM_PORT` and
  `GIT_GATEWAY_KNOWN_HOSTS` from `CLAUDE_GIT_UPSTREAM_KNOWN_HOSTS`, both defaulting to empty
- `assets/git-gateway-entrypoint` writes `GIT_GATEWAY_PORT` and `GIT_GATEWAY_KNOWN_HOSTS` to
  the policy file alongside the four fields it already wrote
- `assets/git-policy` reads `GIT_GATEWAY_PORT` and `GIT_GATEWAY_KNOWN_HOSTS` through
  `policy`, which prefers the file and falls back to the environment, and holds
  `DEFAULT_KNOWN_HOSTS=/etc/ssh/github_known_hosts` as a variable rather than as a parameter
  default on an environment read
- `assets/git-policy` denies `no-known-hosts` when the file it would verify against is
  absent or empty, before it builds the outbound command
- `assets/git-policy` denies `bad-port` for a port containing a non-digit, and
  `bad-upstream` for an upstream that starts with `-`, holds a character outside
  `[A-Za-z0-9._@-]`, or names an empty user or host — ssh reads a leading `-` as an option
  however the value reached its argv, and the runner validates the same field before writing
  it, so a value failing this check is a runner bug rather than anything the workspace can
  reach
- `assets/git-policy` builds the port as zero or two arguments through `set --` and expands
  `"$@"` into the `exec ssh` line, which `set -u` permits for an empty parameter list
- `assets/git-policy` logs the upstream and port on the `ALLOW` line
- `assets/git-policy`'s push refusal names `--github=push or --git-push`
- `assets/git-policy-test.sh` runs 53 cases and passes 53 of 53 under `sh`, with no container
  and no network
- `assets/git-policy-test.sh` asserts the recorded argv of the stub `ssh` for the default
  upstream, a named upstream, a port as `-p`, the `known_hosts` path, and the absence of any
  `-p` argument when no port is set
- `assets/git-policy-test.sh` asserts each of the six fields `git-policy` reads through
  `policy` appears in the file `git-gateway-entrypoint` writes
- `assets/git-policy-test.sh` covers four malformed upstreams: option-shaped, carrying a
  space, userless and hostless
- `assets/git-policy-test.sh` writes a non-empty stand-in `known_hosts`, since the
  `no-known-hosts` check would otherwise deny every case in the file
- `assets/git-policy-test.sh` covers an absolute repository path against `GIT_GATEWAY_REPOS`,
  both permitted and refused — `git-policy` normalizes a leading `/` and a trailing `.git`
  away on both sides, so `--git-repo /srv/git/x.git` scopes a run to `/srv/git/x.git`
- `cargo test` passes 119 tests across the lib, `tests/cli.rs` and `tests/end_to_end.rs`;
  `cargo clippy --all-targets -- -D warnings` and `cargo fmt` complete

## Missing

- No run of `--git-upstream` against a podman host has been made from this entry: every
  assertion above is from `cargo test`, `assets/git-policy-test.sh`, and a `git ls-remote`
  against a stub `GIT_SSH_COMMAND`
- `assets/compose.gitgateway.yml`'s four existing volumes carry no SELinux option, and
  `compose::git_gateway_body`'s mount carries `input.selinux` — a host with SELinux enforcing
  meets the difference at the four, not at the one
- `Upstream::parse` rejects `[::1]`, so an upstream reachable only by IPv6 literal has no
  spelling; a name in `~/.ssh/config` on the host does not reach the sidecar either
- One sidecar carries one upstream: `git-policy` receives `git-gateway:<path>` with the
  destination already collapsed out by the url rewrite, so a second upstream needs a second
  account on the sidecar's sshd with its own `authorized_keys` and forced-command environment
- `--git-upstream` declares no conflict with `--probe`, matching `--github`, which the
  2026-08-25 entry records as unconflicted for the same reason
- The address `host::resolve_host` returns is fixed for the life of the container, and a
  lease that moves mid-session presents as a refused connection
- `gitgateway::upstream_known_hosts` has been exercised against an unhashed `known_hosts`
  only; `ssh-keygen -F` finds a hashed entry and returns it hashed, and no case asserts that
- The development container for this entry carries cargo and rustc, and carried no
  `ssh-keygen` until `openssh-client` was installed — the four tests guarded by
  `Command::new("ssh-keygen").arg("-?").output().is_err()` skipped silently before that

## Divergence

- `README.md`'s git section documents `--git-upstream`'s startup output from
  `gitgateway::Session::describe` rather than from an observed run, as the 2026-08-25 entry
  records for `--github`
