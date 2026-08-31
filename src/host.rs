//! Facts about the host that change what the runner may emit.
//!
//! Each probe here answers a question the compose files cannot ask: whether SELinux will
//! refuse an unlabelled bind mount, whether rootless podman will accept a memory limit,
//! and where this user's state lives.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Print `ERROR: msg` and exit 1, the way the shell version did.
pub fn fail(msg: impl std::fmt::Display) -> ! {
    eprintln!("ERROR: {msg}");
    std::process::exit(1);
}

pub fn env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub fn home() -> PathBuf {
    env_path("HOME").unwrap_or_else(|| fail("HOME is not set"))
}

/// Resolve to a physical, symlink-free directory path, as `cd "$1" && pwd -P` did.
pub fn resolve_dir(p: &Path) -> Result<PathBuf, String> {
    let abs = fs::canonicalize(p).map_err(|e| format!("not a directory: {} ({e})", p.display()))?;
    if !abs.is_dir() {
        return Err(format!("not a directory: {}", p.display()));
    }
    Ok(abs)
}

/// Under SELinux an unlabelled bind mount is unreadable from the container. `z` applies
/// the shared label; `Z` is deliberately not used, since it relabels the host directory
/// in place -- a persistent change to your filesystem, which is the exact side effect
/// the read-only mounts exist to avoid.
pub fn selinux_opt() -> &'static str {
    let enforcing = Command::new("getenforce")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "Enforcing")
        .unwrap_or(false);
    if enforcing {
        ",z"
    } else {
        ""
    }
}

/// Effective uid, without pulling in libc for one number.
fn euid() -> u32 {
    fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("Uid:"))
                .and_then(|l| l.split_whitespace().nth(1).map(str::to_owned))
        })
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| {
            Command::new("id")
                .arg("-u")
                .output()
                .ok()
                .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok())
                .unwrap_or(1000)
        })
}

/// Rootless podman errors out rather than ignoring `mem_limit` when the memory
/// controller has not been delegated, so the limits are only emitted when they will
/// work. Compose cannot express that condition, which is why they are generated rather
/// than declared.
pub fn cgroup_limits_available() -> bool {
    if !Path::new("/sys/fs/cgroup/cgroup.controllers").is_file() {
        return false; // not cgroups v2
    }
    let uid = euid();
    if uid == 0 {
        return true; // rootful: always enforceable
    }
    let f = format!("/sys/fs/cgroup/user.slice/user-{uid}.slice/cgroup.controllers");
    match fs::read_to_string(&f) {
        Err(_) => true, // unknown layout: assume it works
        Ok(s) => s.split_whitespace().any(|c| c == "memory"),
    }
}

/// Where this user's Claude Code config is kept, deliberately apart from the host
/// install so a container session cannot write the host's `~/.claude`.
pub struct HostConfig {
    pub json: PathBuf,
    pub dir: PathBuf,
}

impl HostConfig {
    pub fn resolve() -> Self {
        let home = home();
        let json =
            env_path("CLAUDE_HOST_JSON").unwrap_or_else(|| home.join(".claude-container.json"));
        let dir = env_path("CLAUDE_HOST_DIR").unwrap_or_else(|| home.join(".claude-container"));

        // podman creates a directory when a bind-mount source is missing, which turns the
        // config file into an unusable directory on the next run.
        if json.is_dir() {
            fail(format!(
                "{} is a directory (podman auto-created it). rm -rf it and rerun.",
                json.display()
            ));
        }
        if let Err(e) = fs::create_dir_all(&dir) {
            fail(format!("could not create {}: {e}", dir.display()));
        }
        if !json.exists() {
            if let Err(e) = fs::write(&json, "{}\n") {
                fail(format!("could not create {}: {e}", json.display()));
            }
        }
        HostConfig { json, dir }
    }
}

/// The host `~/.gitconfig`, if there is one to mount.
///
/// Returns `None` rather than a missing path on purpose: podman creates a *directory* at
/// a bind-mount source that does not exist, which would leave the user with a
/// `~/.gitconfig` directory that git then refuses to read.
pub fn gitconfig() -> Option<PathBuf> {
    let p = env_path("GIT_CONFIG_GLOBAL").unwrap_or_else(|| home().join(".gitconfig"));
    p.is_file().then_some(p)
}

/// The address a name resolves to *here*, for a container that cannot resolve it itself.
///
/// The reason this exists is `.local`. A name in that zone is answered by mDNS -- multicast
/// on the local segment, resolved through `nss-mdns` and Avahi -- and a container resolves
/// through its own stub, which forwards to the upstream nameservers and gets NXDOMAIN for a
/// zone no unicast server is authoritative for. The host has the resolver; the container has
/// the connection to make. So the host resolves and the answer is pinned into the container's
/// `/etc/hosts`.
///
/// `to_socket_addrs` rather than a DNS query, because getaddrinfo is what consults
/// `nsswitch.conf` and therefore what knows about mDNS at all. The port is arbitrary and
/// discarded; the call takes one.
pub fn resolve_host(host: &str) -> Result<String, String> {
    use std::net::ToSocketAddrs;
    // An address needs no resolving and has nothing to pin: returning it would put a
    // pointless `1.2.3.4:1.2.3.4` line in the sidecar's /etc/hosts.
    if host.parse::<std::net::IpAddr>().is_ok() {
        return Ok(host.to_string());
    }
    let addrs = (host, 22u16)
        .to_socket_addrs()
        .map_err(|e| format!("{host} does not resolve on this host: {e}"))?;
    // v4 first: the sidecar's /etc/hosts takes one entry here, and an mDNS responder that
    // answers with both usually reaches the same service on either.
    let mut best: Option<std::net::IpAddr> = None;
    for a in addrs {
        let ip = a.ip();
        if ip.is_ipv4() {
            return Ok(ip.to_string());
        }
        best.get_or_insert(ip);
    }
    best.map(|ip| ip.to_string())
        .ok_or_else(|| format!("{host} resolves to no address on this host"))
}

/// Expand a leading `~` against `$HOME`.
///
/// Needed because a default supplied by the argument parser is a literal string that no
/// shell has touched: `--git-key` defaults to `~/.ssh/id_ed25519`, and a path starting with
/// a tilde is a path that does not exist.
pub fn expand_tilde(p: &Path) -> PathBuf {
    match p.strip_prefix("~") {
        Ok(rest) => home().join(rest),
        Err(_) => p.to_path_buf(),
    }
}

/// Content in a gitconfig that the mount fails to bring in, or brings in too much of.
///
/// Mounting a gitconfig read-only is normally only an identity. It is not always: a
/// `url.*.insteadOf` rewrite can contain a token inline, and a credential helper names
/// where more of them live. Neither is a reason to refuse the mount -- it is the user's
/// file and their call -- but it is a reason to say so out loud.
///
/// `include` and `includeIf` point the other way: `--git` mounts one file, and git
/// resolves those directives against paths that are not mounted, so a configuration
/// keeping its identity behind `[includeIf "gitdir:~/work/"]` reaches the container
/// without the `user.email` that `git commit` needs. Resolving them here would mean
/// matching git's `gitdir` patterns against the workspace path, which is a larger piece
/// of work than saying that the mounted file is partial.
pub fn gitconfig_credential_warnings(conf: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (n, line) in conf.lines().enumerate() {
        let l = line.trim();
        if l.starts_with('#') || l.starts_with(';') {
            continue;
        }
        let lower = l.to_lowercase();
        if lower.contains("helper") && lower.contains('=') {
            out.push(format!("line {}: a credential helper is configured", n + 1));
        }
        // Section names are case-insensitive in git, and a section may declare its keys
        // on the same line, so the header is what is matched rather than the `path` key.
        if lower.starts_with("[includeif") {
            out.push(format!(
                "line {}: an includeIf directive names a file that is not mounted",
                n + 1
            ));
        } else if lower.starts_with("[include]") {
            out.push(format!(
                "line {}: an include directive names a file that is not mounted",
                n + 1
            ));
        }
        // A token embedded in a rewrite rule: https://x-access-token:ghp_...@github.com/
        if lower.contains("://") && l.contains('@') && l.contains(':') {
            if let Some(auth) = l.split("://").nth(1).and_then(|r| r.split('@').next()) {
                if auth.contains(':') && !auth.contains('/') {
                    out.push(format!(
                        "line {}: a URL appears to embed credentials",
                        n + 1
                    ));
                }
            }
        }
    }
    out
}

/// `$XDG_STATE_HOME/claude-container`, defaulting to `~/.local/state/...`.
pub fn state_dir() -> PathBuf {
    env_path("XDG_STATE_HOME")
        .unwrap_or_else(|| home().join(".local/state"))
        .join("claude-container")
}

/// `$XDG_CACHE_HOME/claude-container`, defaulting to `~/.cache/...`.
pub fn cache_dir() -> PathBuf {
    env_path("XDG_CACHE_HOME")
        .unwrap_or_else(|| home().join(".cache"))
        .join("claude-container")
}

/// `$XDG_CONFIG_HOME/claude-container`, defaulting to `~/.config/...`.
pub fn config_dir() -> PathBuf {
    env_path("XDG_CONFIG_HOME")
        .unwrap_or_else(|| home().join(".config"))
        .join("claude-container")
}
