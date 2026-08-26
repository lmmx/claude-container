# 2026-08-25: Git Gateway

## Current State

- `--github[=push]` expands to three mechanisms in one flag — `main.rs:71-72` derives the
  gitconfig mount from `args.git || args.github.is_some()` and the host groups from
  `allow::with_github_implied`, and `main.rs:76` starts the sidecar
- `allow::with_github_implied` appends the `github` group when `--github` is given and
  skips the append when the group is already selected (allow.rs:66-72)
- `--git-key PATH` and `--git-repo REPO` carry `requires("--github")` and take no parser
  default, since a default value counts as present for `requires` (cli.rs:105-130)
- `--github` conflicts with `--no-gateway`, which drops the compose layer declaring the
  `caged` network the sidecar attaches to (cli.rs:95-101)
- `assets/compose.gitgateway.yml` declares a `git-gateway` service on `caged` and `egress`,
  mounting the host SSH key at `/run/secrets/git-key` and the generated `authorized_keys`
  at `/etc/ssh/authorized/authorized_keys`, both read-only
- `assets/compose.gitgateway.yml` declares no networks and adds `claude-auth-workspace` to
  none: `compose.locked.yml:1-4` declares `caged` and `compose.locked.yml:21-22` puts the
  workspace on it, and `--github` conflicts with `--no-gateway`, so that layer is present
  whenever this one is
- `main.rs:186-191` checks each sidecar named to `up -d` is still running 300ms later and
  exits with that container's log when it is not — `podman compose up -d` reports on
  starting a container rather than on what it did next
- A `--github=push --git-repo lmmx/scratch-repo-pub` run against `~/lab/scratch-repo-pub`
  built both images, started `claude-container_proxy_1` and
  `claude-container_git-gateway_1`, and stopped at `git-gateway is not serving` carrying
  that container's log: `Bind to port 22 on 0.0.0.0 failed: Permission denied.` and
  `Cannot bind any address.`
- An earlier run of the same command reached the workspace and failed its first push with
  `ssh: Could not resolve hostname git-gateway`, which reports that no running container
  held that name on `caged` rather than anything about the credential
- The run that could not resolve `git-gateway` reached `api.anthropic.com` through squid at
  `proxy:3128`, so name resolution on `caged` served it
- sshd reached its listening socket before exiting, so it parsed
  `assets/sshd_gitgateway.conf` in full, including the
  `ChallengeResponseAuthentication` on line 21
- `assets/sshd_gitgateway.conf:11` sets `Port 2222`, `assets/Dockerfile.gitgateway:50`
  exposes 2222, and `gitgateway::ssh_client_config` emits `Port 2222` from
  `gitgateway::PORT` — the sidecar holds no `CAP_NET_BIND_SERVICE` under
  `compose.gitgateway.yml`'s `cap_drop: [ALL]`, which is what refused the bind to 22
- `gitgateway::tests::the_client_dials_the_port_the_sidecar_listens_on` reads
  `assets/sshd_gitgateway.conf` and asserts its `Port` line matches `gitgateway::PORT`
- A run of the same command after `Port 2222` was written reported the same
  `Bind to port 22` log, since `start_gateways` passes `--build` only when `--build` is
  given and `podman compose up -d` reuses a cached image — `assets/sshd_gitgateway.conf`
  reaches the sidecar through `COPY` in `assets/Dockerfile.gitgateway:46` rather than
  through a mount
- `egress::remove_stale_service` removes the container an earlier session left and does not
  reach the image that container was built from (egress.rs:162-168)
- `main.rs:433` prints that a log disagreeing with the assets means a cached image and
  names `--build`
- A `--build --github=push` run started both sidecars and failed its push with
  `gitgw@git-gateway: Permission denied (publickey)`, which reports that the name resolved
  on `caged`, that sshd answered on 2222, and that the workspace read the generated
  ssh_config the `User gitgw` in that message comes from
- `gitgateway::Session::prepare` writes `authorized_keys` through `write_readable` at 0644
  and the client key and ssh_config through `write_private` at 0600 (gitgateway.rs:101-108)
- sshd lowers itself to `gitgw` before opening `AuthorizedKeysFile`, and rootless podman
  maps the invoking user to root inside the sidecar — a 0600 `authorized_keys` arrives owned
  by root and unreadable by the account that opens it
- `gitgateway::tests::the_generated_halves_carry_the_modes_their_readers_need` asserts 0644
  on the generated `authorized_keys` and 0600 on the generated client key and ssh_config
- `egress::teardown` appends the `git-gateway` container's log after the proxy's under one
  header, separated by a `--- git-gateway ---` line, before running `down` (egress.rs:81-110)
- The first sidecar log read through that path recorded `Server listening on 0.0.0.0 port
  2222`, `User gitgw not allowed because account is locked`, `Connection closed by invalid
  user gitgw`, and `cleanup_exit: kill(8): Operation not permitted`
- `assets/Dockerfile.gitgateway:40-49` rewrites the `gitgw` shadow password field to `*`
  after `adduser -D` writes `!`, and fails the build when the field is not `*` — OpenSSH
  reads a leading `!` as a locked account and refuses before consulting `authorized_keys`
- Every `Permission denied (publickey)` observed before the shadow field was rewritten was
  reported against a key sshd did not reach
- A run after that change logged `Accepted publickey for gitgw ... ED25519
  SHA256:KFEeBnTWms9LXeC38DUYHi1UZEVGOIvQL/opBs6D5IE`, so sshd opened the 0644
  `authorized_keys` as `gitgw` and applied the `command=` option it carries
- That session returned `This account is not available` rather than a git stream, which is
  `/sbin/nologin` — sshd runs `ForceCommand` through the account's login shell, so
  `git-policy` was never executed
- `assets/Dockerfile.gitgateway:40-48` gives `gitgw` `/bin/sh`, since the shell is what execs
  the forced command rather than a boundary — `ForceCommand` in `sshd_gitgateway.conf:31`
  and `restrict,command=` in the generated `authorized_keys` are what replace the request
- A run after that change reached `git-policy`, which refused the push naming the flag and
  refused `ssh git-gateway git-upload-pack lmmx/scratch-repo-pub.git` as `malformed-request`
  — a shell consumed the quotes git sends, and the request reaching the gate was two bare
  words rather than one single-quoted argument
- sshd builds a session's environment rather than passing its own, so the `GIT_GATEWAY_*`
  variables `compose.gitgateway.yml:36-38` set reached pid 1 and no further — `git-policy`
  read an unset `GIT_GATEWAY_PUSH` as `0` and refused the push of a run started with
  `--github=push`
- The same absence made `git-policy:82`'s `-n` test fail, so the repository allowlist was
  skipped rather than applied: a `--git-repo` run reached every repository its key reaches
- `assets/git-gateway-entrypoint` writes `GIT_GATEWAY_PUSH`, `GIT_GATEWAY_REPOS` and
  `GIT_GATEWAY_UPSTREAM` to `/run/git-gateway.env` at 0444 root-owned, strips newlines from
  the values, and execs sshd — `assets/Dockerfile.gitgateway:56-58` runs it as `CMD`
- `git-policy` reads the policy through `sed` from `${GIT_GATEWAY_POLICY:-/run/git-gateway.env}`
  and falls back to the environment per key, without `.` or `eval` (git-policy:19-45)
- The environment fallback is unreachable from the workspace: `restrict` in the generated
  `authorized_keys` and `PermitUserEnvironment no` in `sshd_gitgateway.conf:39` leave a
  client no way to set a variable on the session
- `assets/git-policy:76` names `--github=push` in its refusal, which is the implemented flag
- A run after the policy file was added reached `[ -r "$KEY" ]` and denied `no-key`, so the
  operation and repository checks passed on values read from the file
- The mount at `/run/secrets/git-key` arrives root-owned and 0600 — rootless podman maps the
  invoking user to root, and the host key is 0600 — and `git-policy` runs as `gitgw`
- `assets/git-gateway-entrypoint` copies `/run/secrets/git-key` to `/run/git-key` as `gitgw`
  at 0400 while pid 1 is still root, and `git-policy:20-22` defaults `KEY` to that copy —
  the host file is the user's own `~/.ssh` key and is not re-permissioned
- `assets/git-gateway-entrypoint` chmods before it chowns: `cap_drop: [ALL]` leaves root
  without `CAP_FOWNER`, and the reverse order ended the container with
  `chmod: /run/git-key: Operation not permitted`
- The chmod-then-chown order is not covered by `git-policy-test.sh`, which stubs `chown`
  and runs unprivileged, where either order succeeds
- `main.rs:433-441` prints the cached-image hint only when the run did not pass `--build`
- `assets/git-gateway-entrypoint` reads `GIT_GATEWAY_POLICY`, `GIT_GATEWAY_SSHD`,
  `GIT_GATEWAY_KEY_SRC` and `GIT_GATEWAY_KEY` as overrides, which is what lets the test suite
  run it outside a container
- A `--build --github=push --git-repo lmmx/scratch-repo-pub` run pushed a commit from the
  workspace to `github.com/lmmx/scratch-repo-pub` through the sidecar, which is the first git
  operation to cross it
- `assets/Dockerfile.gitgateway:6-8` pins `openssh-server=9.7_p1-r5` and
  `openssh-client-default=9.7_p1-r5`, which `apk add` resolved against `alpine:3.20`
- `gitgateway::Session::prepare` generates the sidecar's host key as well as the client
  keypair, and writes `known_hosts` naming it — the runner knows the key before the container
  exists, so the workspace is handed the answer rather than trusting a first connection
- `gitgateway::ssh_client_config` emits `StrictHostKeyChecking yes` and a `UserKnownHostsFile`
  under `/home/node/.ssh`, replacing the `no` and `/dev/null` it emitted before
- `assets/sshd_gitgateway.conf` names one `HostKey`, and `assets/Dockerfile.gitgateway`
  generates that one type at build so `sshd -t` has a key to validate — the runner's mount
  replaces it at start, and a mount that failed leaves a key the workspace refuses
- `gitgateway::known_hosts_line` writes `[git-gateway]:2222 ssh-ed25519 ...`; ssh consults the
  bracketed form only when the port is not 22
- `gitgateway::tests` asserts the client config carries neither `StrictHostKeyChecking no` nor
  `/dev/null`, that the `known_hosts` entry is bracketed, and that
  `assets/sshd_gitgateway.conf` names exactly one `HostKey` matching `gitgateway::HOST_KEY`
- `assets/git-gateway-entrypoint` writes `GIT_GATEWAY_POLICY_OK=1` as the first line of the
  policy file, and `git-policy` denies `no-policy` before reading any other field when that
  marker is absent — an unset push flag denies while an unset repository list permits every
  repository, so one missing file failed closed in one direction and open in the other
- `assets/git-policy-test.sh` runs 31 cases and passes 31 of 31 in the development
  container: five drive `GIT_GATEWAY_POLICY` with the environment unset, and five run
  `git-gateway-entrypoint` and then `git-policy` under `env -i`, two of them against a policy
  file that does not exist
- `assets/compose.gitgateway.yml:22-25` adds `KILL` to the sidecar's capabilities, which
  sshd needs to signal a privilege-separation child already running as another uid
- `podman logs claude-container_git-gateway_1` after a session reports no such container:
  `egress::teardown` runs `compose down`, and a removed container's log is removed with it
- The `Bind to port 22` log was readable because `require_serving` calls `host::fail`, which
  exits before the teardown that would have removed the container holding it
- `egress::service_running` and `egress::service_logs` take a service name, and
  `proxy_running` and `proxy_logs` call them with `"proxy"` (egress.rs:102-124)
- The `git-gateway` service definition carries no volume, environment variable or socket
  reaching `claude-auth-workspace` — the workspace's three mounts in that file are the
  generated client key, the generated ssh_config and the generated url rewrite
- `assets/sshd_gitgateway.conf` sets `ForceCommand /usr/local/bin/git-policy`,
  `AuthenticationMethods publickey`, and `no` for TCP, stream-local, agent and X11
  forwarding, `PermitTunnel`, `PermitTTY` and `PermitUserEnvironment`
- `assets/git-policy` reads `SSH_ORIGINAL_COMMAND`, accepts `git-upload-pack` and
  `git-upload-archive` as read and `git-receive-pack` as write, and rejects every other
  first word (git-policy:44-51)
- `assets/git-policy` requires the remainder to be one single-quoted argument and rejects
  any path outside `[A-Za-z0-9._/-]` — the character allowlist is what rejects a second
  word, since a two-argument string also begins and ends with a quote (git-policy:57-77)
- `assets/git-policy` normalizes `/lmmx/repo.git`, `lmmx/repo.git` and `lmmx/repo` to one
  form before comparing against `GIT_GATEWAY_REPOS` (git-policy:79-84)
- `assets/git-policy` execs `ssh` with the operation and path it validated rather than the
  string it received, under `StrictHostKeyChecking=yes` against
  `/etc/ssh/github_known_hosts` (git-policy:107-117)
- `assets/git-policy-test.sh` runs 21 cases against a stub `ssh` on PATH, covering both
  operations, push refusal, repository scoping, and injection via trailing commands, second
  arguments, backticks, `$(...)`, newlines, unquoted paths and traversal
- `assets/git-policy-test.sh` passes 21 of 21 in the development container
- `cargo check --all-targets`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt` and
  `cargo test` complete on the crate
- `gitgateway::Session` derives no `Debug`, and the test for a missing key destructures the
  result rather than calling `unwrap_err`, which would require one (gitgateway.rs:330-337)
- `.github/workflows/ci.yml:26-38` runs `git-policy-test.sh` and `sshd -t` against the
  built sidecar image as a job separate from the Rust one
- `assets/Dockerfile.gitgateway` obtains GitHub's host key with `ssh-keyscan` at build time
  and compares it against `GITHUB_SSH_FINGERPRINT` when that build arg is supplied,
  printing the fingerprint and continuing when it is not
- `gitgateway::Session::prepare` generates an ed25519 pair per run via `ssh-keygen`, writes
  `authorized_keys`, an ssh client config and a url rewrite into a 0700 directory, and
  removes that directory on drop (gitgateway.rs:85-115, gitgateway.rs:73-77)
- `gitgateway::Session` stores the host key's path and never reads its contents
  (gitgateway.rs:80-88)
- `gitgateway::url_rewrite` maps `git@github.com:`, `ssh://git@github.com/` and
  `https://github.com/` to `git-gateway:` (gitgateway.rs:181-189)
- The url rewrite reaches git through `GIT_CONFIG_SYSTEM` rather than a mount at
  `/etc/gitconfig`, which would require the workspace image rebuilt to create the file
  (compose.gitgateway.yml:41-46)
- `resolve_git_gateway` exits non-zero when `--git-key` names a missing file or when
  `--github=push` finds no key, and continues without the sidecar when only the default key
  is absent (main.rs:299-312)
- `gitgateway::is_encrypted` matches `ENCRYPTED` in the key file, and `resolve_git_gateway`
  exits rather than mounting a key the sidecar cannot use unattended (main.rs:314-320)
- `egress::remove_stale_service` removes a `git-gateway` container from an earlier session
  before `up -d`, since that container holds an `authorized_keys` for a keypair the current
  run did not generate (egress.rs:157-166, main.rs:182-185)
- `podman::Env` carries an `extra: Vec<(String, String)>` applied in `base()`, which is how
  the sidecar's seven compose variables reach podman without appearing in runs that declare
  no sidecar (podman.rs:68-73, podman.rs:82-84)
- `allow::migrate` inserts `include /etc/squid/conf.d/allow.conf` above the first
  `http_access deny all` in a `squid.conf` predating `--allow`, writes the previous version
  to `squid.conf.bak`, and reports both paths (allow.rs:110-145, assets.rs:136-191)
- `egress::replace_stale_proxy` brings the stack down before `up -d` when a run migrated the
  configuration, since squid parses its configuration only at startup and `up -d` does not
  recreate a container whose service definition is unchanged (egress.rs:109-130)

## Stubbed

- No component in this entry returns a placeholder error.

## Missing

- The development container carries no cargo, rustc or rustup — every cargo invocation in
  this entry ran on the host
- `--probe` declares `conflicts("--allow")` and declares no conflict with `--github`,
  which implies the `github` group at run time rather than at parse time (cli.rs:141-146,
  main.rs:72) — a `--probe --github` run writes a fragment the mounted
  `squid.permissive.conf` carries no `include` line to reach
- `--git-key` has been exercised with one unencrypted ed25519 key and no other key type
- The sidecar reads a key file and has no path for an `SSH_AUTH_SOCK` forwarded from the
  host, so a passphrase-protected key has no mode that works
- `gh` and the GitHub API reach `api.github.com` through squid with no credential, so
  private API calls fail under `--github`
- `--git-repo` compares whole repository paths and matches no pattern, so an owner's
  repositories cannot be named as a set
- `probe::report` digests the squid log only, and a `--probe` run reports nothing about
  what the `git-gateway` container carried

## Divergence

- `README.md:185-215` documents the sidecar's startup output verbatim, and that text is
  reproduced from `gitgateway::Session::describe` rather than from an observed run
- `docs/plans/2026-08-25-git-sidecar.md:118-121` records `--git-gateway[=push]` as the flag
  name, and the implemented flag is `--github[=push]`
- `docs/plans/2026-08-25-git-sidecar.md:123-125` records that the sidecar implies neither
  `--git` nor `--allow github`, and `--github` implies both (main.rs:71-72)
