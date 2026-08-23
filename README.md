# claude-container

Run Claude Code in a rootless Podman container with a default-deny egress boundary.

Fork of [sethjensen1/claude-container](https://github.com/sethjensen1/claude-container),
itself derived from Anthropic's reference devcontainer. This fork adds the network half:
the workspace has no route to the internet, and reaches Anthropic through a sibling
Squid container that filters on hostname.

Written up in [Containing Claude](https://cog.spin.systems/claude-code-podman).

## Design

```
                   Internet
                       ▲
                       │
                  ┌────┴────┐
                  │  proxy  │   egress network
                  └────▲────┘
                       │
              ┌────────┴────────┐
              │      caged      │   internal: true
              │   Claude Code   │   no default route
              └─────────────────┘
```

The workspace container sits alone on `caged`, an internal network that by construction
cannot leave the host. The proxy container is attached to both `caged` and `egress`, so
it is the only path out, and a single TCP port is all the workspace can reach.

Because the filtering happens in a separate container, nothing Claude Code runs can
modify its own network rules. No `NET_ADMIN`, no `NET_RAW`, no host-side kernel modules.
The setup stays rootless.

## Requirements

- Podman 5.x
- `podman-compose` (`pip install podman-compose`) — the Docker Compose provider does not
  support `--in-pod`
- Python 3 on the host, for the verification step only

## First run

Prove that Podman honours `internal: true` before anything else. If this fails, every
control downstream is decoration:

```shell
./precondition.sh
```

Then:

```shell
./claude-container ~/some/project
```

Log in with the code-paste flow — there is no browser in the container. Once logged in,
comment out the two `anthropic_auth` lines in `squid.conf` so the allowlist is one
hostname.

## Modes

| Command | Network | ACL | Logged |
| --- | --- | --- | --- |
| `claude-container DIR` | caged | Anthropic only | yes |
| `claude-container -n DIR` | caged | all HTTP(S) | yes |
| `claude-container --no-gateway DIR` | host default | none | **no** |
| `claude-container -p 'TEXT' DIR` | as above | as above | as above |

`-n` still routes through the gateway, so non-HTTP traffic (SSH, arbitrary TCP, direct
DNS) remains blocked and every request is recorded. Use it to measure what a task
actually needs before narrowing the allowlist.

`--no-gateway` removes the boundary entirely. Nothing is observed. A bypass mode is an
unobservable mode — that is the trade, and it is why it is not the default.

`-p` runs headless: no TTY, prompt as an argument, exits when done. Combines with any
network mode.

```shell
claude-container -p 'Count the files in this directory, excluding .git. Reply with only the number.' ~/repo
```

## Verifying

The setup starting is not evidence that it works. Start a listener on the host:

```shell
python3 -m http.server 8765
```

Then inside the container:

```shell
verify-egress
```

Two layers are tested separately. `curl` goes through the gateway and tests the
**allowlist**; `/dev/tcp` ignores the gateway and tests the **route**. A correct
allowlist with a route to the internet is not a boundary.

In `-n` mode the "gateway denies X" rows are expected to fail. That is the point — the
same script, opposite expectations, confirms it measures the gateway rather than
assuming it.

## Egress log

Every gateway session is appended to
`${XDG_STATE_HOME:-~/.local/state}/claude-container/egress.log`, with a header recording
the egress mode, whether the run was headless, and the working directory. Override with
`CLAUDE_EGRESS_LOG`.

Hosts reached, across all sessions:

```shell
awk '/^=== /{m=$2} $6=="CONNECT"{split($7,a,":"); print a[1]}' \
  ~/.local/state/claude-container/egress.log | sort | uniq -c | sort -rn
```

Squid logs denied requests too, so check the status field to separate *reached for* from
*got through*. A host that was tried and refused is the more interesting of the two.

## Files

| File | Purpose |
| --- | --- |
| `claude-container` | Runner. Assembles the compose stack per mode. |
| `compose.yml` | Base: build, mounts, workspace. |
| `compose.locked.yml` | Adds the internal network, the gateway, proxy env vars. |
| `compose.permissive.yml` | Swaps the gateway's allowlist for permit-all. |
| `compose.headless.yml` | Drops the TTY, swaps the entrypoint for `claude -p`. |
| `Dockerfile.claude` | Workspace image. Node 20, non-root, pinned Claude Code. |
| `Dockerfile.proxy` | Gateway image. Alpine, pinned Squid. |
| `squid.conf` | Allowlist. |
| `squid.permissive.conf` | Permit-all, for measurement. |
| `precondition.sh` | Proves `internal: true` is honoured. Run first. |
| `verify-egress.sh` | Tests the allowlist and the route separately. |

Config is kept out of your host Claude install: `~/.claude-container.json` and
`~/.claude-container/` are mounted where the container expects `~/.claude.json` and
`~/.claude/`.

## Known limits

- **A permitted destination is not a permitted operation.** Squid matches the hostname in
  the CONNECT line and relays opaque bytes. Anything reachable at `api.anthropic.com`
  remains reachable.
- **The config mount is writable and survives `--rm`.** `settings.json` can hold hooks,
  which are shell commands. The container is not disposable while that mount is writable.
- **`keep-id`** means a container escape lands as your own user rather than a subuid.
- No capability drops, no `no-new-privileges`, no pids or memory limits.

## Versions

Pinned deliberately, since unpinned installs are the thing a container is meant to
contain:

- `CLAUDE_CODE_VERSION` in `Dockerfile.claude`
- `squid=6.9-r0` in `Dockerfile.proxy` (verify against your Alpine tag with
  `apk policy squid`)
