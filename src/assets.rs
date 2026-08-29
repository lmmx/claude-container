//! The compose stack, baked into the binary.
//!
//! The shell version found its compose files next to itself via `$0`. Since the compiled binary
//! has no siblings (it is installed to `~/.cargo/bin` or `/usr/local/bin`) the files it
//! needs ship here and are written out to a cache directory at run time.
//!
//! The file `squid.conf` is the allowlist, and the user is expected to edit
//! it; hence a file overwritten on every run is inappropriate. It is seeded once
//! into the config directory instead and never touched again.
//!
//! `CLAUDE_CONTAINER_DIR` overrides the cache directory, so a checkout of this
//! repository's `assets/` can be used directly while developing them.

use std::fs;
use std::path::{Path, PathBuf};

use crate::host::{self, fail};

/// Files written fresh on every run. They are not to be edited.
const CACHED: &[(&str, &str)] = &[
    ("compose.yml", include_str!("../assets/compose.yml")),
    (
        "compose.locked.yml",
        include_str!("../assets/compose.locked.yml"),
    ),
    (
        "compose.headless.yml",
        include_str!("../assets/compose.headless.yml"),
    ),
    (
        "Dockerfile.claude",
        include_str!("../assets/Dockerfile.claude"),
    ),
    (
        "Dockerfile.proxy",
        include_str!("../assets/Dockerfile.proxy"),
    ),
    (
        "squid.permissive.conf",
        include_str!("../assets/squid.permissive.conf"),
    ),
    (
        "compose.gitgateway.yml",
        include_str!("../assets/compose.gitgateway.yml"),
    ),
    (
        "Dockerfile.gitgateway",
        include_str!("../assets/Dockerfile.gitgateway"),
    ),
    (
        "sshd_gitgateway.conf",
        include_str!("../assets/sshd_gitgateway.conf"),
    ),
    ("git-policy", include_str!("../assets/git-policy")),
    (
        "git-gateway-entrypoint",
        include_str!("../assets/git-gateway-entrypoint"),
    ),
    (
        "verify-egress.sh",
        include_str!("../assets/verify-egress.sh"),
    ),
];

/// Seeded once, then left alone.
const DEFAULT_SQUID_CONF: &str = include_str!("../assets/squid.conf");

/// Where the compose stack and the active allowlist live for this run.
pub struct Assets {
    /// Passed to compose as `CLAUDE_CONTAINER_DIR`.
    pub dir: PathBuf,
    /// The user's editable allowlist, in the config directory.
    pub squid_conf: PathBuf,
    /// Set when `dir` came from the environment rather than being materialized.
    pub external: bool,
}

impl Assets {
    pub fn prepare() -> Self {
        let squid_conf = seed_squid_conf();

        // A working tree of `assets/` beats the baked copies when explicitly named, so
        // that changes to them can be tried without reinstalling the binary.
        if let Some(dir) = host::env_path("CLAUDE_CONTAINER_DIR") {
            if !dir.is_dir() {
                fail(format!(
                    "CLAUDE_CONTAINER_DIR is not a directory: {}",
                    dir.display()
                ));
            }
            return Assets {
                dir,
                squid_conf,
                external: true,
            };
        }

        let dir = host::cache_dir().join("assets");
        if let Err(e) = fs::create_dir_all(&dir) {
            fail(format!("could not create {}: {e}", dir.display()));
        }
        for (name, body) in CACHED {
            write_if_changed(&dir.join(name), body);
        }
        // verify-egress.sh is mounted onto PATH inside the container and has to be
        // executable there. git-policy is COPYed into the sidecar image, which preserves
        // the mode it has here. git-gateway-entrypoint is COPYed too and needs no mode
        // set: Dockerfile.gitgateway chmods both to 0555 after the copy, so the mode this
        // one carries is a convenience for running it on the host, not a requirement.
        make_executable(&dir.join("verify-egress.sh"));
        make_executable(&dir.join("git-policy"));

        Assets {
            dir,
            squid_conf,
            external: false,
        }
    }

    pub fn compose_file(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    /// The allowlist for this run: the user's own, or the permit-all file for `-n`.
    pub fn squid_conf_for(&self, allowlist: bool) -> PathBuf {
        if allowlist {
            self.squid_conf.clone()
        } else {
            self.compose_file("squid.permissive.conf")
        }
    }

    /// Write this run's `--allow` fragment and return where it landed.
    ///
    /// Written unconditionally: the baseline includes the path whether or not any group
    /// was opted in, and squid refuses to start on a missing include.
    pub fn write_allow_fragment(&self, selected: &[String]) -> PathBuf {
        let path = self.dir.join("allow.conf");
        if let Err(e) = fs::write(&path, crate::allow::fragment(selected)) {
            fail(format!("could not write {}: {e}", path.display()));
        }
        path
    }

    /// Make sure this run's `--allow` groups can actually be reached, repairing a baseline
    /// that predates the include.
    ///
    /// Returns whether the file was changed, which the caller needs in order to know that
    /// a gateway left running by an earlier session is now serving a stale configuration.
    ///
    /// This is the one edit the program makes to a file it otherwise treats as the user's.
    /// The line it adds is plumbing rather than policy -- it opens nothing by itself, and
    /// without it every group is inert -- and a config that cannot reach the fragment is
    /// broken for a reason the user did not choose and cannot see. Warning and proceeding
    /// was the previous behaviour; it left the failure in place and put the repair on the
    /// person least placed to know where the line goes.
    pub fn ensure_fragment_reachable(&self, selected: &[String]) -> bool {
        use crate::allow::Migration;

        if selected.is_empty() {
            return false;
        }
        let Ok(conf) = fs::read_to_string(&self.squid_conf) else {
            return false;
        };

        match crate::allow::migrate(&conf) {
            Migration::AlreadyPresent => false,
            Migration::NoAnchor => {
                eprintln!(
                    "WARNING: --allow was given, but {} neither includes the generated",
                    self.squid_conf.display()
                );
                eprintln!(
                    "         fragment nor has an `http_access deny all` to place it above, so"
                );
                eprintln!("         the groups have no effect. Add this line above your denies:");
                eprintln!("             {}", crate::allow::INCLUDE_LINE);
                false
            }
            Migration::Migrated(text) => {
                // The backup comes first and a failure to write it cancels the repair: the
                // whole point is that the user's own allowlist is recoverable afterwards.
                let backup = self.squid_conf.with_extension("conf.bak");
                if let Err(e) = fs::write(&backup, &conf) {
                    eprintln!(
                        "WARNING: {} needs the include line for --allow to take effect, but",
                        self.squid_conf.display()
                    );
                    eprintln!(
                        "         {} could not be written ({e}), so it",
                        backup.display()
                    );
                    eprintln!("         was left alone. Add this line above your deny rules:");
                    eprintln!("             {}", crate::allow::INCLUDE_LINE);
                    return false;
                }
                if let Err(e) = fs::write(&self.squid_conf, text) {
                    fail(format!(
                        "could not write {}: {e}",
                        self.squid_conf.display()
                    ));
                }
                println!(
                    "MIGRATED: added `{}` to {}",
                    crate::allow::INCLUDE_LINE,
                    self.squid_conf.display()
                );
                println!(
                    "          (it predated --allow; previous version at {})",
                    backup.display()
                );
                true
            }
        }
    }
}

/// Copy the default allowlist into the config directory the first time, and never again.
fn seed_squid_conf() -> PathBuf {
    let dir = host::config_dir();
    let path = dir.join("squid.conf");
    if path.exists() {
        return path;
    }
    if let Err(e) = fs::create_dir_all(&dir) {
        fail(format!("could not create {}: {e}", dir.display()));
    }
    if let Err(e) = fs::write(&path, DEFAULT_SQUID_CONF) {
        fail(format!("could not write {}: {e}", path.display()));
    }
    eprintln!("wrote default allowlist to {}", path.display());
    path
}

/// Avoid rewriting an unchanged file, so its mtime does not invalidate a build cache.
fn write_if_changed(path: &Path, body: &str) {
    if fs::read_to_string(path).is_ok_and(|cur| cur == body) {
        return;
    }
    if let Err(e) = fs::write(path, body) {
        fail(format!("could not write {}: {e}", path.display()));
    }
}

fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(md) = fs::metadata(path) {
        let mut perms = md.permissions();
        if perms.mode() & 0o111 != 0o111 {
            perms.set_mode(perms.mode() | 0o755);
            let _ = fs::set_permissions(path, perms);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::CACHED;

    fn is_staged(name: &str) -> bool {
        CACHED.iter().any(|(staged, _)| *staged == name)
    }

    /// The compose files build with the cache directory as their context, and that
    /// directory holds `CACHED` and nothing else. A Dockerfile that copies a file absent
    /// from the list builds only from a checkout of `assets/`, where the file sits beside
    /// the Dockerfile -- which is how `.github/workflows/ci.yml` builds both images, so CI
    /// passes while an installed binary's `--build` stops at that instruction with
    /// `copier: stat: no such file or directory`.
    #[test]
    fn every_dockerfile_copy_source_is_staged() {
        for (name, body) in CACHED {
            if !name.starts_with("Dockerfile.") {
                continue;
            }
            for line in body.lines() {
                let Some(rest) = line.trim().strip_prefix("COPY ") else {
                    continue;
                };
                // `COPY [--flag] src... dest`: every field but the last names a source.
                let fields: Vec<&str> = rest.split_whitespace().collect();
                if fields.len() < 2 {
                    continue;
                }
                for &src in &fields[..fields.len() - 1] {
                    if src.starts_with("--") {
                        continue;
                    }
                    assert!(
                        is_staged(src),
                        "{name} copies `{src}`, which prepare() does not write to the \
                         build context; add it to CACHED or stop copying it"
                    );
                }
            }
        }
    }

    /// The same failure one level up: a `dockerfile:` key naming a file the cache
    /// directory does not hold fails before any instruction runs.
    #[test]
    fn every_compose_dockerfile_is_staged() {
        for (name, body) in CACHED {
            if !name.starts_with("compose.") {
                continue;
            }
            for line in body.lines() {
                let Some(rest) = line.trim().strip_prefix("dockerfile:") else {
                    continue;
                };
                let referenced = rest.trim().rsplit('/').next().unwrap_or_default();
                assert!(
                    is_staged(referenced),
                    "{name} builds from `{referenced}`, which prepare() does not write to \
                     the cache directory"
                );
            }
        }
    }
}
