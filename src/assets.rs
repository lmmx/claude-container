//! The compose stack, baked into the binary.
//!
//! The shell version found its compose files next to itself via `$0`. Since the compiled binary
//! has no siblings (it lives in `~/.cargo/bin` or `/usr/local/bin`) the files it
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
        // executable there.
        make_executable(&dir.join("verify-egress.sh"));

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

    /// Warn when the user's own baseline predates the include and would silently ignore
    /// the groups they just asked for.
    pub fn warn_if_fragment_unreachable(&self, selected: &[String]) {
        if selected.is_empty() {
            return;
        }
        let Ok(conf) = fs::read_to_string(&self.squid_conf) else {
            return;
        };
        if crate::allow::baseline_includes_fragment(&conf) {
            return;
        }
        eprintln!(
            "WARNING: --allow was given, but {} does not include the generated",
            self.squid_conf.display()
        );
        eprintln!("         fragment, so the groups would have no effect. Add this line above");
        eprintln!("         the `http_access deny` rules:");
        eprintln!("             {}", crate::allow::INCLUDE_LINE);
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
