//! The per-run material the git sidecar needs, and the workspace's half of it.
//!
//! The credential never appears here. What this module generates is the *other* key: a
//! throwaway ed25519 pair, made fresh for each run, whose private half goes to the
//! workspace and whose public half goes to the sidecar's `authorized_keys`. It authenticates
//! one hop on an internal network and is worth nothing anywhere else, which is what lets the
//! real key stay in a container the workspace cannot read.
//!
//! Everything written here lands in a private per-run directory that is removed when the
//! run ends, so a session leaves no key behind even though it needed one.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::host::fail;

/// Where the sidecar's forced command lives inside its image. The `authorized_keys` entry
/// names it as well as `sshd_config`, so a replaced key file still cannot yield a session
/// that runs anything else.
const FORCED_COMMAND: &str = "/usr/local/bin/git-policy";

/// What the workspace calls the sidecar. A compose service name, resolved on `caged`.
pub const SERVICE: &str = "git-gateway";

/// Where the sidecar's host key is mounted, and the only `HostKey` its sshd is configured
/// with. Named in `assets/sshd_gitgateway.conf` too, which this program mounts rather than
/// reads; a test asserts the two agree.
pub const HOST_KEY: &str = "/etc/ssh/ssh_host_ed25519_key";

/// Where the workspace finds the one host key it will accept.
const KNOWN_HOSTS: &str = "/home/node/.ssh/known_hosts_gitgateway";

/// The port the sidecar's sshd listens on, and the one the generated client config dials.
///
/// Above 1024 because the sidecar drops every capability, CAP_NET_BIND_SERVICE included, so
/// a privileged port is one it cannot bind. Declared in `assets/sshd_gitgateway.conf` too,
/// which is a file this program only mounts and cannot read a value out of.
pub const PORT: u16 = 2222;

/// Where the upstream's `known_hosts` is mounted when the run names an upstream that is not
/// GitHub, and the value the policy file carries so `git-policy` reads that file instead of
/// the image's.
///
/// GitHub's key is baked by `assets/Dockerfile.gitgateway` from a build-time keyscan, so a
/// `--github` run mounts nothing here and the gate falls back to the baked file. Every other
/// upstream is verified against the host's own `known_hosts`, narrowed to the entries for the
/// one host, which is why this is a per-run mount rather than a second baked file.
pub const UPSTREAM_KNOWN_HOSTS: &str = "/etc/ssh/upstream_known_hosts";

/// The upstream a `--github` run carries, and the one `git-policy` falls back to.
const GITHUB_USER: &str = "git";
const GITHUB_HOST: &str = "github.com";

/// A git host the sidecar carries requests to.
///
/// Held as three fields rather than as the one string `ssh` is handed, because three
/// consumers want different spellings: `ssh` takes `user@host` with the port as a separate
/// flag, the workspace's url rewrite takes every prefix a remote could be written with, and
/// the generated compose layer takes the host on its own to pin an address to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upstream {
    pub user: String,
    pub host: String,
    /// `None` means 22, which `ssh` reaches without being told and which `known_hosts`
    /// spells unbracketed.
    pub port: Option<u16>,
}

impl Upstream {
    /// The destination `--github` names, and the default `git-policy` applies when the
    /// policy file carries no upstream.
    pub fn github() -> Self {
        Upstream {
            user: GITHUB_USER.into(),
            host: GITHUB_HOST.into(),
            port: None,
        }
    }

    /// Parse `--git-upstream user@host[:port]`.
    ///
    /// The user is required rather than defaulted. Omitting it would make the sidecar
    /// connect as its own account name, `gitgw`, which is an account that exists only
    /// inside this project and names nothing on the far side.
    pub fn parse(s: &str) -> Result<Self, String> {
        let Some((user, rest)) = s.split_once('@') else {
            return Err(format!(
                "--git-upstream takes user@host, and {s:?} names no user"
            ));
        };
        let (host, port) = match rest.rsplit_once(':') {
            Some((h, p)) => {
                let n: u16 = p
                    .parse()
                    .map_err(|_| format!("--git-upstream: {p:?} is not a port"))?;
                (h, Some(n))
            }
            None => (rest, None),
        };
        if user.is_empty() || host.is_empty() {
            return Err(format!("--git-upstream: {s:?} names an empty user or host"));
        }
        // The host reaches an `ssh` argument, a compose `extra_hosts` entry and a git
        // configuration key, and is rejected here rather than escaped three times. A name
        // outside this set is a typo long before it is anything else.
        if let Some(c) = host
            .chars()
            .find(|c| !c.is_ascii_alphanumeric() && !"-._".contains(*c))
        {
            return Err(format!(
                "--git-upstream: {c:?} in the host {host:?} is not a name character\n\
                 \x20      (an IPv6 literal has no spelling here; name it in ~/.ssh/config\n\
                 \x20      on the host and give the address instead)"
            ));
        }
        if user.contains(|c: char| c.is_whitespace() || c == '/') {
            return Err(format!("--git-upstream: {user:?} is not a user name"));
        }
        Ok(Upstream {
            user: user.into(),
            host: host.into(),
            port,
        })
    }

    /// The one argument `ssh` is given. The port is not in it: `git-policy` passes that
    /// as `-p`, since a `user@host:port` destination is not a spelling `ssh` accepts.
    pub fn destination(&self) -> String {
        format!("{}@{}", self.user, self.host)
    }

    /// The port as `git-policy` reads it from the policy file: a decimal string, or empty
    /// for the default, which the gate turns into no `-p` argument at all.
    pub fn port_env(&self) -> String {
        self.port.map(|p| p.to_string()).unwrap_or_default()
    }

    /// Whether the sidecar's baked GitHub host key is the right thing to verify against.
    ///
    /// The port is part of the question: `git@github.com:443` is GitHub over the SSH
    /// service on 443, and the baked entry is keyed unbracketed, so ssh never consults it.
    pub fn is_github(&self) -> bool {
        self.user == GITHUB_USER && self.host == GITHUB_HOST && self.port.is_none()
    }

    /// How ssh looks this host up in a `known_hosts` file.
    ///
    /// The bracketed `[host]:port` form is the only one consulted when the port is not 22,
    /// which is the same rule that governs the workspace's entry for the sidecar itself.
    pub fn known_hosts_name(&self) -> String {
        match self.port {
            Some(p) => format!("[{}]:{p}", self.host),
            None => self.host.clone(),
        }
    }
}

/// What a run may do through the gateway.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// `git-upload-pack` only: clone, fetch, private read.
    Read,
    /// Also `git-receive-pack`.
    Push,
}

impl Access {
    /// The value `git-policy` reads from the environment.
    pub fn push_env(self) -> &'static str {
        match self {
            Access::Read => "0",
            Access::Push => "1",
        }
    }

    /// Parsed from `--github[=push]`.
    pub fn parse(value: Option<&str>) -> Result<Self, String> {
        match value {
            None | Some("") | Some("read") | Some("fetch") => Ok(Access::Read),
            Some("push") | Some("write") => Ok(Access::Push),
            Some(other) => Err(format!("--github takes 'push' or nothing, not {other:?}")),
        }
    }
}

/// Everything one run's sidecar needs that this module does not decide for itself.
///
/// A struct rather than five arguments, for the same reason `compose::PlanInput` is one:
/// two of the fields are `Option`s of the same shape, and a positional call site is where
/// they get swapped.
pub struct Request<'a> {
    /// The host credential. Its path is taken and its contents are never read.
    pub key: &'a Path,
    pub access: Access,
    pub repos: &'a [String],
    pub upstream: Upstream,
    /// The upstream's host key, already read from the host's own `known_hosts`. `None` for
    /// GitHub, whose key the sidecar's image carries from a build-time keyscan.
    pub known_hosts: Option<String>,
    /// The address the upstream's name resolved to on the host, pinned into the sidecar so
    /// that the name means the same thing on both sides. `None` when the upstream is named
    /// by address already, and for GitHub, which public DNS resolves from the sidecar.
    pub address: Option<String>,
}

/// The generated material for one run. Removed on drop.
pub struct Session {
    dir: PathBuf,
    /// The workspace's private key.
    pub client_key: PathBuf,
    /// The sidecar's `authorized_keys`, carrying the forced command.
    pub authorized: PathBuf,
    /// The workspace's ssh client config.
    pub ssh_config: PathBuf,
    /// The sidecar's host key: its identity for this run, generated here so that the
    /// workspace can be told the answer rather than having to trust the first one it meets.
    pub host_key: PathBuf,
    /// The workspace's `known_hosts`, naming that key and no other.
    pub known_hosts: PathBuf,
    /// The url rewrite that points the workspace's remotes at the sidecar.
    pub insteadof: PathBuf,
    /// The host credential, mounted into the sidecar and nowhere else.
    pub key: PathBuf,
    pub access: Access,
    pub repos: Vec<String>,
    /// Where requests leave for. Every other field describes the hop the workspace makes to
    /// get here; this one describes the hop the sidecar makes on its behalf.
    pub upstream: Upstream,
    /// The upstream's `known_hosts`, narrowed to that host. `None` for GitHub, which the
    /// image already carries a verified key for.
    pub upstream_known_hosts: Option<PathBuf>,
    /// The address the sidecar's `/etc/hosts` is given for the upstream's name.
    pub address: Option<String>,
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl Session {
    /// Generate everything the gateway needs, or explain what is missing.
    ///
    /// The host key is not read, copied or parsed -- only its path is taken, and compose
    /// mounts it straight into the sidecar. A credential this program never opens is a
    /// credential it cannot leak into a log or an error message.
    pub fn prepare(req: Request<'_>) -> Result<Self, String> {
        let key = req.key;
        if !key.is_file() {
            return Err(format!("no such key: {}", key.display()));
        }
        let dir = run_dir()?;
        let client_key = dir.join("id_gitgateway");

        keygen(&client_key)?;
        let pubkey = fs::read_to_string(client_key.with_extension("pub"))
            .map_err(|e| format!("could not read the generated public key: {e}"))?;

        let authorized = dir.join("authorized_keys");
        write_readable(&authorized, &authorized_keys(pubkey.trim()))?;

        // The sidecar's identity, generated rather than discovered. An image builds its own
        // host key and nothing tells the workspace what it is, which is why the client used
        // to be told not to check. Generating it here means the answer is known before the
        // container exists, so the check can be turned back on.
        let host_key = dir.join("ssh_host_ed25519_key");
        keygen(&host_key)?;
        let host_pub = fs::read_to_string(host_key.with_extension("pub"))
            .map_err(|e| format!("could not read the generated host key: {e}"))?;

        let known_hosts = dir.join("known_hosts");
        write_private(&known_hosts, &known_hosts_line(host_pub.trim()))?;

        let ssh_config = dir.join("config");
        write_private(&ssh_config, &ssh_client_config())?;

        let insteadof = dir.join("gitconfig-gateway");
        write_private(&insteadof, &url_rewrite(&req.upstream))?;

        // 0644, not 0600, and for the same reason `authorized_keys` is: the account sshd
        // drops to is the one that opens this, and rootless podman delivers the mount owned
        // by root. Nothing in it is secret -- a host's public key is what `ssh-keyscan`
        // hands to anyone who asks.
        let upstream_known_hosts = match &req.known_hosts {
            None => None,
            Some(body) => {
                let path = dir.join("upstream_known_hosts");
                write_readable(&path, body)?;
                Some(path)
            }
        };

        Ok(Session {
            dir,
            client_key,
            authorized,
            ssh_config,
            host_key,
            known_hosts,
            insteadof,
            key: key.to_path_buf(),
            access: req.access,
            repos: req.repos.to_vec(),
            upstream: req.upstream,
            upstream_known_hosts,
            address: req.address,
        })
    }

    /// The repository allowlist as `git-policy` reads it: space separated, possibly empty.
    pub fn repos_env(&self) -> String {
        self.repos.join(" ")
    }

    /// The value the policy file carries for `GIT_GATEWAY_KNOWN_HOSTS`: the path the mount
    /// lands on inside the sidecar, or empty so the gate falls back to the baked GitHub file.
    pub fn known_hosts_env(&self) -> String {
        match self.upstream_known_hosts {
            Some(_) => UPSTREAM_KNOWN_HOSTS.into(),
            None => String::new(),
        }
    }

    /// The compose variables the sidecar's layer substitutes.
    ///
    /// Every name here appears in `assets/compose.gitgateway.yml`, which is the only file
    /// that reads them; a test asserts that, because a variable set with nothing
    /// substituting it is silently no configuration at all.
    pub fn compose_env(&self) -> Vec<(String, String)> {
        let p = |path: &Path| path.display().to_string();
        vec![
            ("CLAUDE_GIT_KEY".into(), p(&self.key)),
            ("CLAUDE_GIT_AUTHORIZED".into(), p(&self.authorized)),
            ("CLAUDE_GIT_CLIENT_KEY".into(), p(&self.client_key)),
            ("CLAUDE_GIT_SSH_CONFIG".into(), p(&self.ssh_config)),
            ("CLAUDE_GIT_HOST_KEY".into(), p(&self.host_key)),
            ("CLAUDE_GIT_KNOWN_HOSTS".into(), p(&self.known_hosts)),
            ("CLAUDE_GIT_INSTEADOF".into(), p(&self.insteadof)),
            ("CLAUDE_GIT_PUSH".into(), self.access.push_env().into()),
            ("CLAUDE_GIT_REPOS".into(), self.repos_env()),
            ("CLAUDE_GIT_UPSTREAM".into(), self.upstream.destination()),
            ("CLAUDE_GIT_UPSTREAM_PORT".into(), self.upstream.port_env()),
            // The path the mount lands on inside the sidecar, not the host path: this one is
            // read by `git-policy` in the sidecar, and is empty for GitHub, whose key the
            // image carries.
            (
                "CLAUDE_GIT_UPSTREAM_KNOWN_HOSTS".into(),
                self.known_hosts_env(),
            ),
        ]
    }

    /// What the run should say about the boundary it just widened.
    pub fn describe(&self) -> Vec<String> {
        let mut v = vec![format!(
            "GIT GATEWAY: {} mounted into the sidecar only; the workspace cannot read it",
            self.key.display()
        )];
        v.push(format!(
            "             upstream: {}{}",
            self.upstream.destination(),
            match self.upstream.port {
                Some(p) => format!(" port {p}"),
                None => String::new(),
            }
        ));
        // Which key the far side is checked against, said out loud because the two answers
        // are verified by different files with different provenance: one keyscanned at image
        // build, one taken from the host's own known_hosts for this run.
        match (&self.upstream_known_hosts, &self.address) {
            (None, _) => {
                v.push("             host key: the image's build-time keyscan of github.com".into())
            }
            (Some(_), None) => v.push(format!(
                "             host key: this host's known_hosts entry for {}",
                self.upstream.known_hosts_name()
            )),
            (Some(_), Some(addr)) => v.push(format!(
                "             host key: this host's known_hosts entry for {}, pinned to {addr}",
                self.upstream.known_hosts_name()
            )),
        }
        match self.access {
            Access::Read => v.push("             fetch and clone permitted; push refused".into()),
            Access::Push => v.push("             fetch, clone and PUSH permitted".into()),
        }
        if self.repos.is_empty() {
            v.push("             any repository the key reaches (no --git-repo given)".into());
        } else {
            v.push(format!(
                "             repositories: {}",
                self.repos.join(", ")
            ));
        }
        v
    }
}

/// The `authorized_keys` line.
///
/// `restrict` is the umbrella that turns off everything and then adds back nothing: agent
/// forwarding, port forwarding, pty, user rc and X11. Naming it rather than the five
/// individual options means a future OpenSSH that grows a sixth capability has it off here
/// too, without this file being revisited.
fn authorized_keys(pubkey: &str) -> String {
    format!("restrict,command=\"{FORCED_COMMAND}\" {pubkey}\n")
}

/// The one host key the workspace will accept, in the form ssh looks it up under.
///
/// The bracketed `[host]:port` spelling is not decoration: ssh writes and reads an entry that
/// way whenever the port is not 22, and an entry spelled `git-gateway ssh-ed25519 ...` is
/// never consulted on port 2222. The failure is a host key warning naming a key that
/// is sitting right there in the file, which is why a test pins the spelling.
fn known_hosts_line(host_pub: &str) -> String {
    format!("[{SERVICE}]:{PORT} {host_pub}\n")
}

/// The workspace's ssh config: one host, one key, one host key, nothing inherited.
///
/// The sidecar's identity is checked rather than assumed. That is only possible because this
/// program generates the host key instead of letting the image build one: a key the runner
/// made is a key it can write into `known_hosts` before the container it belongs to has
/// started, so there is no first connection to trust and nothing to keep between runs.
fn ssh_client_config() -> String {
    format!(
        "# Generated by claude-container for this run. Do not edit; it is rewritten.\n\
         Host {SERVICE}\n\
         \x20   HostName {SERVICE}\n\
         \x20   Port {PORT}\n\
         \x20   User gitgw\n\
         \x20   IdentityFile /home/node/.ssh/id_gitgateway\n\
         \x20   IdentitiesOnly yes\n\
         \x20   StrictHostKeyChecking yes\n\
         \x20   UserKnownHostsFile {KNOWN_HOSTS}\n\
         \x20   LogLevel ERROR\n"
    )
}

/// Point every spelling of the upstream's remotes at the sidecar.
///
/// The user's own remotes are left alone: rewriting `origin` would edit a repository this
/// program only borrows, and would survive the run. A url rewrite is per-process
/// configuration and disappears with the container.
///
/// For GitHub, HTTPS is rewritten as well as SSH so that a repository cloned either way
/// works without the user having to know which transport the gateway speaks. No other
/// upstream gets that line: a self-hosted host serving git over SSH is not thereby serving
/// the same repositories over HTTPS, and rewriting an HTTPS remote that the sidecar cannot
/// carry would turn a working clone into a refusal.
///
/// Two sections, not one, and the difference is the trailing slash. Git rewrites a prefix
/// and leaves the rest of the url alone, so `ssh://u@h/srv/git/x` must land on
/// `git-gateway:/srv/git/x` with its leading slash intact -- the path is absolute on the far
/// side. The scp-like `u@h:srv/git/x` carries no such slash and is relative to that
/// account's home, which is the other section.
fn url_rewrite(up: &Upstream) -> String {
    if up.is_github() {
        return format!(
            "# Generated by claude-container for this run. Do not edit; it is rewritten.\n\
             [url \"{SERVICE}:\"]\n\
             \tinsteadOf = git@github.com:\n\
             \tinsteadOf = ssh://git@github.com/\n\
             \tinsteadOf = https://github.com/\n"
        );
    }

    let host = &up.host;
    let dest = up.destination();
    let mut relative = vec![format!("{dest}:"), format!("{host}:")];
    let mut absolute = vec![format!("ssh://{dest}/"), format!("ssh://{host}/")];
    // A remote written against a port only the host's ~/.ssh/config knows about still names
    // that port in the url when it was cloned with one, and that spelling is not the same
    // string as the portless one. Both are rewritten; the sidecar applies the port it was
    // configured with either way.
    if let Some(p) = up.port {
        absolute.push(format!("ssh://{dest}:{p}/"));
        absolute.push(format!("ssh://{host}:{p}/"));
    }

    // The userless spellings are rewritten too. A remote that names no user takes the
    // local account's name, which inside the workspace is `node` and names nobody on the far
    // side; the sidecar connects as the user this run configured regardless.
    let section = |target: &str, spellings: &[String]| {
        let mut out = format!("[url \"{target}\"]\n");
        for s in spellings {
            out.push_str(&format!("\tinsteadOf = {s}\n"));
        }
        out
    };
    relative.dedup();
    absolute.dedup();
    format!(
        "# Generated by claude-container for this run. Do not edit; it is rewritten.\n{}{}",
        section(&format!("{SERVICE}:"), &relative),
        section(&format!("{SERVICE}:/"), &absolute),
    )
}

/// The upstream's host key, taken from the host's own `known_hosts` rather than learned.
///
/// The sidecar verifies the far side or it does not connect, and the material for that check
/// has to come from somewhere the workspace never touched. The host's `known_hosts` is that
/// somewhere: it records keys the user accepted themselves, on connections this program had
/// no part in. Nothing here falls back to `ssh-keyscan`, which would accept whatever answers
/// on the network at the moment the run starts and call the result verification.
///
/// `ssh-keygen -F` does the reading, so a hashed file is searched the way ssh searches it and
/// the entry stays hashed on the way through. Only the matched lines are carried: the rest of
/// the file names hosts this run has no business reaching.
pub fn upstream_known_hosts(up: &Upstream, source: &Path) -> Result<String, String> {
    let name = up.known_hosts_name();
    let out = Command::new("ssh-keygen")
        .arg("-F")
        .arg(&name)
        .arg("-f")
        .arg(source)
        .output()
        .map_err(|e| format!("could not run ssh-keygen: {e}"))?;

    // `ssh-keygen -F` prints `# Host ... found: line N` above each match, and exits 1 for no
    // match on some versions and 0 on others. The lines are what is read, not the status.
    let found: String = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.trim_start().starts_with('#') && !l.trim().is_empty())
        .fold(String::new(), |mut acc, l| {
            acc.push_str(l);
            acc.push('\n');
            acc
        });

    if found.is_empty() {
        let port = match up.port {
            Some(p) => format!("-p {p} "),
            None => String::new(),
        };
        return Err(format!(
            "no host key for {name} in {}.\n\
             \x20      The sidecar verifies the upstream rather than accepting the first key it\n\
             \x20      meets, so a run with nothing to check against does not start. Connect to\n\
             \x20      the host once from here, or add the entry deliberately:\n\
             \x20        ssh-keyscan {port}{} >> {}",
            source.display(),
            up.host,
            source.display()
        ));
    }
    Ok(found)
}

/// A private directory for this run's generated keys.
fn run_dir() -> Result<PathBuf, String> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "claude-container-gitgw.{}.{stamp}",
        std::process::id()
    ));
    fs::create_dir(&dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    restrict(&dir, 0o700)?;
    Ok(dir)
}

/// Generate the throwaway pair with `ssh-keygen`.
///
/// Shelling out rather than implementing ed25519: this binary's one dependency is its
/// argument parser, and a key format is not a thing to hand-roll for the sake of that.
fn keygen(path: &Path) -> Result<(), String> {
    let out = Command::new("ssh-keygen")
        .args([
            "-q",
            "-t",
            "ed25519",
            "-N",
            "",
            "-C",
            "claude-container-run",
        ])
        .arg("-f")
        .arg(path)
        .output()
        .map_err(|e| format!("could not run ssh-keygen: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "ssh-keygen failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

fn write_private(path: &Path, body: &str) -> Result<(), String> {
    fs::write(path, body).map_err(|e| format!("could not write {}: {e}", path.display()))?;
    restrict(path, 0o600)
}

/// For a generated file that is read by an account other than the one writing it.
///
/// Two files: the sidecar's `authorized_keys`, and the upstream's `known_hosts` on a run that
/// mounts one. Both are read by `gitgw` inside the sidecar, and neither is a secret -- a
/// public key and a forced command in the first, and host keys `ssh-keyscan` hands to anyone
/// who asks in the second.
///
/// sshd lowers itself to `gitgw` before opening `AuthorizedKeysFile`, which is what makes a
/// root-squashed home directory fail to authenticate and what happens here for the same
/// reason: rootless podman maps the invoking user to root inside the container, so a 0600
/// file arrives owned by root and the account sshd drops to cannot read it.
///
/// 0644 rather than 0640: the group inside the sidecar is whatever the host uid maps onto,
/// which is not a thing this program can name. Not writable by anyone but the owner, which
/// is what `StrictModes` checks.
fn write_readable(path: &Path, body: &str) -> Result<(), String> {
    fs::write(path, body).map_err(|e| format!("could not write {}: {e}", path.display()))?;
    restrict(path, 0o644)
}

#[cfg(unix)]
fn restrict(path: &Path, mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(|e| format!("could not restrict {}: {e}", path.display()))
}

#[cfg(not(unix))]
fn restrict(_path: &Path, _mode: u32) -> Result<(), String> {
    Ok(())
}

/// Refuse to start rather than mount a key that cannot work.
///
/// An encrypted key in the sidecar has nothing to answer its passphrase prompt with, so the
/// first push would fail with an error pointing at the network. Detected here, where the
/// message can name the cause.
pub fn is_encrypted(key: &Path) -> bool {
    fs::read_to_string(key)
        .is_ok_and(|s| s.contains("ENCRYPTED") || s.contains("Proc-Type: 4,ENCRYPTED"))
}

/// Fail with a message rather than a panic, matching the rest of the runner.
pub fn or_fail<T>(r: Result<T, String>) -> T {
    r.unwrap_or_else(|e| fail(format!("git gateway: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A GitHub request, which is what every case predating `--git-upstream` describes.
    fn github_req<'a>(key: &'a Path, access: Access, repos: &'a [String]) -> Request<'a> {
        Request {
            key,
            access,
            repos,
            upstream: Upstream::github(),
            known_hosts: None,
            address: None,
        }
    }

    #[test]
    fn push_is_opt_in_and_spelled_one_way() {
        assert_eq!(Access::parse(None).unwrap(), Access::Read);
        assert_eq!(Access::parse(Some("")).unwrap(), Access::Read);
        assert_eq!(Access::parse(Some("push")).unwrap(), Access::Push);
        assert!(Access::parse(Some("yes")).is_err());
        assert_eq!(Access::Read.push_env(), "0");
        assert_eq!(Access::Push.push_env(), "1");
    }

    #[test]
    fn the_authorized_key_forces_the_policy_and_restricts_everything() {
        let line = authorized_keys("ssh-ed25519 AAAAC3Nz test");
        assert!(line.starts_with("restrict,"), "{line}");
        assert!(
            line.contains(&format!("command=\"{FORCED_COMMAND}\"")),
            "{line}"
        );
        assert!(line.ends_with("ssh-ed25519 AAAAC3Nz test\n"), "{line}");
        // one line, or sshd reads the remainder as a second unrestricted key
        assert_eq!(line.lines().count(), 1);
    }

    #[test]
    fn every_github_spelling_is_rewritten_to_the_sidecar() {
        let c = url_rewrite(&Upstream::github());
        for spelling in [
            "git@github.com:",
            "ssh://git@github.com/",
            "https://github.com/",
        ] {
            assert!(c.contains(&format!("insteadOf = {spelling}")), "{c}");
        }
        assert!(c.contains(&format!("[url \"{SERVICE}:\"]")), "{c}");
    }

    #[test]
    fn an_upstream_is_a_user_a_host_and_maybe_a_port() {
        assert_eq!(
            Upstream::parse("umbrel@umbrel.local").unwrap(),
            Upstream {
                user: "umbrel".into(),
                host: "umbrel.local".into(),
                port: None
            }
        );
        assert_eq!(Upstream::parse("git@h:2222").unwrap().port, Some(2222));
        // The user is not defaulted: the sidecar's own account name is `gitgw`, which names
        // nothing on the far side, and a silent default would connect as it.
        assert!(Upstream::parse("umbrel.local").is_err());
        assert!(Upstream::parse("@umbrel.local").is_err());
        assert!(Upstream::parse("umbrel@").is_err());
        assert!(Upstream::parse("umbrel@h:not-a-port").is_err());
        // The host reaches an ssh argument, a compose entry and a git configuration key.
        // Rejected here rather than escaped in three places.
        for bad in ["u@h ost", "u@h;id", "u@h$(id)", "u@h/x", "u@[::1]"] {
            assert!(Upstream::parse(bad).is_err(), "{bad} should not parse");
        }
    }

    #[test]
    fn only_the_default_port_reads_github_off_the_baked_key() {
        assert!(Upstream::github().is_github());
        assert!(Upstream::parse("git@github.com").unwrap().is_github());
        // The baked entry is spelled unbracketed, which is the only form ssh consults on
        // port 22 -- and never the form it consults on any other.
        assert!(!Upstream::parse("git@github.com:443").unwrap().is_github());
        assert!(!Upstream::parse("umbrel@umbrel.local").unwrap().is_github());
    }

    #[test]
    fn the_upstream_is_looked_up_the_way_ssh_looks_it_up() {
        assert_eq!(Upstream::github().known_hosts_name(), "github.com");
        assert_eq!(
            Upstream::parse("u@h:2222").unwrap().known_hosts_name(),
            "[h]:2222"
        );
        // The port is not in the destination: `user@host:port` is not a spelling ssh takes.
        assert_eq!(Upstream::parse("u@h:2222").unwrap().destination(), "u@h");
        assert_eq!(Upstream::parse("u@h:2222").unwrap().port_env(), "2222");
        assert_eq!(Upstream::github().port_env(), "");
    }

    #[test]
    fn a_generic_upstream_keeps_the_leading_slash_of_an_absolute_path() {
        let c = url_rewrite(&Upstream::parse("umbrel@umbrel.local").unwrap());
        // `ssh://u@h/srv/git/x` must land on `git-gateway:/srv/git/x`: the path is absolute
        // on the far side, and a rewrite that ate the slash would ask for `srv/git/x`
        // relative to that account's home instead.
        assert!(c.contains("[url \"git-gateway:/\"]"), "{c}");
        assert!(c.contains("insteadOf = ssh://umbrel@umbrel.local/"), "{c}");
        // The scp-like spelling is already relative, and keeps no slash.
        assert!(c.contains("[url \"git-gateway:\"]"), "{c}");
        assert!(c.contains("insteadOf = umbrel@umbrel.local:"), "{c}");
        // HTTPS belongs to GitHub alone: a host serving git over SSH is not thereby serving
        // the same repositories over HTTPS, and the sidecar carries no HTTP at all.
        assert!(!c.contains("https://"), "{c}");
    }

    #[test]
    fn a_ported_upstream_is_rewritten_with_and_without_its_port() {
        let c = url_rewrite(&Upstream::parse("umbrel@umbrel.local:2222").unwrap());
        assert!(
            c.contains("insteadOf = ssh://umbrel@umbrel.local:2222/"),
            "{c}"
        );
        assert!(c.contains("insteadOf = ssh://umbrel@umbrel.local/"), "{c}");
        // A remote naming no user takes the local account's, which inside the workspace is
        // `node`. The sidecar connects as the configured user either way.
        assert!(c.contains("insteadOf = umbrel.local:"), "{c}");
    }

    #[test]
    fn the_upstream_host_key_comes_from_the_host_rather_than_the_wire() {
        if Command::new("ssh-keygen").arg("-?").output().is_err() {
            return;
        }
        let dir = run_dir().unwrap();
        let kh = dir.join("known_hosts");
        fs::write(
            &kh,
            "umbrel.local ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGnotreal
             other.example ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGalsonot
",
        )
        .unwrap();

        let up = Upstream::parse("umbrel@umbrel.local").unwrap();
        let got = upstream_known_hosts(&up, &kh).unwrap();
        assert!(got.contains("AAAAC3NzaC1lZDI1NTE5AAAAIGnotreal"), "{got}");
        // Only the matched host travels. The rest of the file names hosts this run has no
        // business reaching, and a whole-file copy would carry them into the sidecar.
        assert!(!got.contains("other.example"), "{got}");
        // `ssh-keygen -F` prints `# Host ... found: line N` above each match; the sidecar
        // parses this file rather than displaying it.
        assert!(!got.contains('#'), "{got}");

        // A host with no recorded key stops the run. Trusting the first key on the wire is
        // what this whole path exists to avoid, so there is no fallback to keyscan.
        let Err(e) = upstream_known_hosts(&Upstream::parse("u@nothing.here").unwrap(), &kh) else {
            panic!("an unrecorded host must not yield a known_hosts file");
        };
        assert!(e.contains("no host key for nothing.here"), "{e}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_compose_variable_the_sidecar_sets_is_read_by_its_layer() {
        if Command::new("ssh-keygen").arg("-?").output().is_err() {
            return;
        }
        let fake_key = std::env::temp_dir().join(format!("cc-env-key-{}", std::process::id()));
        fs::write(
            &fake_key,
            "not-a-real-key
",
        )
        .unwrap();
        let s = Session::prepare(github_req(&fake_key, Access::Read, &[])).unwrap();

        // The two files are reconciled by nothing at run time: compose substitutes a name it
        // finds and leaves an unset one empty, so a variable set here and not read there is
        // configuration that silently did not arrive.
        let layer = fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/compose.gitgateway.yml"),
        )
        .expect("the sidecar's compose layer ships in the crate");
        for (name, _) in s.compose_env() {
            assert!(
                layer.contains(&format!("${{{name}")),
                "{name} is set by the runner and substituted nowhere in the layer"
            );
        }
        let _ = fs::remove_file(&fake_key);
    }

    #[test]
    fn the_gate_falls_back_to_the_key_the_image_scanned() {
        // `git-policy` compiles in the path the Dockerfile keyscans into, and neither file
        // reads the other. A rename on one side is a gate verifying against a file that is
        // not there, which presents as a host key warning rather than as a missing file.
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        let policy = fs::read_to_string(root.join("git-policy")).unwrap();
        let dockerfile = fs::read_to_string(root.join("Dockerfile.gitgateway")).unwrap();
        let default = policy
            .lines()
            .find_map(|l| l.trim().strip_prefix("DEFAULT_KNOWN_HOSTS="))
            .expect("git-policy names a default known_hosts");
        assert!(
            dockerfile.contains(&format!("> {default}")),
            "{default} is not what Dockerfile.gitgateway keyscans into"
        );
        // And the per-run mount is somewhere else, or a --git-upstream run would overwrite
        // the file a --github run depends on.
        assert_ne!(default, UPSTREAM_KNOWN_HOSTS);
    }

    #[test]
    fn the_client_config_names_only_the_generated_key() {
        let c = ssh_client_config();
        assert!(c.contains("IdentitiesOnly yes"), "{c}");
        assert!(
            c.contains("IdentityFile /home/node/.ssh/id_gitgateway"),
            "{c}"
        );
        assert!(c.contains("User gitgw"), "{c}");
    }

    /// The private half stays shut and the public half opens, or the sidecar authenticates
    /// nobody. Both halves are asserted together because the interesting failure is getting
    /// the two the wrong way round.
    #[cfg(unix)]
    #[test]
    fn the_generated_halves_carry_the_modes_their_readers_need() {
        use std::os::unix::fs::PermissionsExt;

        if Command::new("ssh-keygen").arg("-?").output().is_err() {
            return;
        }
        let fake_key = std::env::temp_dir().join(format!("cc-mode-key-{}", std::process::id()));
        fs::write(&fake_key, "not-a-real-key\n").unwrap();
        let s = Session::prepare(github_req(&fake_key, Access::Read, &[])).unwrap();

        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&s.authorized), 0o644, "sshd reads this as gitgw");
        assert_eq!(
            mode(&s.client_key),
            0o600,
            "ssh refuses a readable private key"
        );
        assert_eq!(mode(&s.ssh_config), 0o600);
        // The host key is read by sshd as root in a container without keep-id, where this
        // mount arrives root-owned; sshd also refuses a host key others can read.
        assert_eq!(mode(&s.host_key), 0o600);
        // known_hosts goes to the workspace, which runs under keep-id, so this arrives owned
        // by the node user that reads it.
        assert_eq!(mode(&s.known_hosts), 0o600);

        let _ = fs::remove_file(&fake_key);
    }

    #[test]
    fn the_workspace_checks_the_sidecar_rather_than_trusting_it() {
        let c = ssh_client_config();
        assert!(c.contains("StrictHostKeyChecking yes"), "{c}");
        assert!(
            c.contains(&format!("UserKnownHostsFile {KNOWN_HOSTS}")),
            "{c}"
        );
        // The pair that turns the check off, in either spelling. Their absence is the point
        // of this test, not a detail of it.
        assert!(!c.contains("StrictHostKeyChecking no"), "{c}");
        assert!(!c.contains("/dev/null"), "{c}");
    }

    #[test]
    fn the_known_hosts_entry_is_spelled_the_way_ssh_looks_it_up() {
        let line = known_hosts_line("ssh-ed25519 AAAAC3Nz host@example");
        // Bracketed host and explicit port, because the port is not 22. An unbracketed entry
        // parses, sits in the file, and is never consulted.
        assert_eq!(
            line,
            "[git-gateway]:2222 ssh-ed25519 AAAAC3Nz host@example\n"
        );
        assert!(line.starts_with(&format!("[{SERVICE}]:{PORT} ")), "{line}");
        assert_eq!(line.lines().count(), 1);
    }

    #[test]
    fn the_sidecar_offers_only_the_key_the_workspace_pinned() {
        let conf = fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/sshd_gitgateway.conf"),
        )
        .expect("the sidecar's sshd_config ships in the crate");
        let keys: Vec<&str> = conf
            .lines()
            .map(str::trim)
            .filter(|l| l.starts_with("HostKey "))
            .collect();
        // Exactly one: sshd offers every key it is configured with unless told otherwise,
        // and the client pins one. A second HostKey line is a host key warning waiting to
        // happen.
        let expected = format!("HostKey {HOST_KEY}");
        assert_eq!(keys, vec![expected.as_str()], "{conf}");
    }

    #[test]
    fn the_client_dials_the_port_the_sidecar_listens_on() {
        assert!(ssh_client_config().contains(&format!("Port {PORT}")));
        // The port is set in two files that nothing at run time reconciles: the sidecar's
        // sshd_config, which this program mounts without reading, and the client config it
        // generates. A sidecar listening elsewhere is a refused connection, and a sidecar
        // told to bind below 1024 exits without binding at all, since it has no
        // CAP_NET_BIND_SERVICE.
        let conf = fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/sshd_gitgateway.conf"),
        )
        .expect("the sidecar's sshd_config ships in the crate");
        assert!(
            conf.lines().any(|l| l.trim() == format!("Port {PORT}")),
            "{conf}"
        );
    }

    #[test]
    fn an_encrypted_key_is_recognised() {
        let dir = run_dir().unwrap();
        let enc = dir.join("enc");
        fs::write(&enc, "-----BEGIN OPENSSH PRIVATE KEY-----\nENCRYPTED\n").unwrap();
        let plain = dir.join("plain");
        fs::write(&plain, "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNz\n").unwrap();
        assert!(is_encrypted(&enc));
        assert!(!is_encrypted(&plain));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_key_is_refused_before_anything_is_generated() {
        // Destructured rather than `unwrap_err`, which would need `Session: Debug`.
        // Deriving that on a type holding the path to a credential is a way for the path
        // to reach a log by accident, and the test does not need it.
        let missing = Path::new("/definitely/not/here");
        let Err(e) = Session::prepare(github_req(missing, Access::Read, &[])) else {
            panic!("a missing key must not yield a session");
        };
        assert!(e.contains("no such key"), "{e}");
    }

    #[test]
    fn the_generated_material_disappears_with_the_session() {
        // ssh-keygen is present wherever this runs; skip rather than fail if not.
        if Command::new("ssh-keygen").arg("-?").output().is_err() {
            return;
        }
        let fake_key = std::env::temp_dir().join(format!("cc-fake-key-{}", std::process::id()));
        fs::write(&fake_key, "not-a-real-key\n").unwrap();

        let repos = vec!["lmmx/repo".to_string()];
        let s = Session::prepare(github_req(&fake_key, Access::Push, &repos)).unwrap();
        let dir = s.dir.clone();
        assert!(s.client_key.exists());
        assert!(s.authorized.exists());
        assert_eq!(s.repos_env(), "lmmx/repo");
        // the credential is referenced, never copied into the run directory
        assert!(!s.key.starts_with(&dir));

        drop(s);
        assert!(!dir.exists(), "the generated key must not outlive the run");
        let _ = fs::remove_file(&fake_key);
    }
}
