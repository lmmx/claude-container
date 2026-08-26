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
    pub fn prepare(key: &Path, access: Access, repos: &[String]) -> Result<Self, String> {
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
        write_private(&insteadof, &url_rewrite())?;

        Ok(Session {
            dir,
            client_key,
            authorized,
            ssh_config,
            host_key,
            known_hosts,
            insteadof,
            key: key.to_path_buf(),
            access,
            repos: repos.to_vec(),
        })
    }

    /// The repository allowlist as `git-policy` reads it: space separated, possibly empty.
    pub fn repos_env(&self) -> String {
        self.repos.join(" ")
    }

    /// What the run should say about the boundary it just widened.
    pub fn describe(&self) -> Vec<String> {
        let mut v = vec![format!(
            "GIT GATEWAY: {} mounted into the sidecar only; the workspace cannot read it",
            self.key.display()
        )];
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
/// started, so there is no first connection to trust and nothing to carry between runs.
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

/// Point every spelling of a GitHub remote at the sidecar.
///
/// The user's own remotes are left alone: rewriting `origin` would edit a repository this
/// program only borrows, and would survive the run. A url rewrite is per-process
/// configuration and disappears with the container.
///
/// HTTPS is rewritten as well as SSH so that a repository cloned either way works without
/// the user having to know which transport the gateway speaks.
fn url_rewrite() -> String {
    format!(
        "# Generated by claude-container for this run. Do not edit; it is rewritten.\n\
         [url \"{SERVICE}:\"]\n\
         \tinsteadOf = git@github.com:\n\
         \tinsteadOf = ssh://git@github.com/\n\
         \tinsteadOf = https://github.com/\n"
    )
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

/// For the one generated file that is read by an account other than the one writing it.
///
/// sshd lowers itself to `gitgw` before opening `AuthorizedKeysFile`, which is what makes a
/// root-squashed home directory fail to authenticate and what happens here for the same
/// reason: rootless podman maps the invoking user to root inside the container, so a 0600
/// file arrives owned by root and the account sshd drops to cannot read it. The contents are
/// a public key and a forced command, neither of which is a secret.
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
        let c = url_rewrite();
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
        let s = Session::prepare(&fake_key, Access::Read, &[]).unwrap();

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
        // The port lives in two files that nothing at run time reconciles: the sidecar's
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
        let Err(e) = Session::prepare(Path::new("/definitely/not/here"), Access::Read, &[]) else {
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

        let s = Session::prepare(&fake_key, Access::Push, &["lmmx/repo".into()]).unwrap();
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
