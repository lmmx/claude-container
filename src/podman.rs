//! Running podman, and getting Ctrl-C right while doing it.
//!
//! The shell version relied on a property of shells: while `podman compose run` is in
//! the foreground, bash defers its `INT` trap until that command returns, so Ctrl-C
//! reaches Claude Code and teardown still happens afterwards. A Rust process has no such
//! behaviour -- the default disposition kills it on the spot and the gateway is left
//! running.
//!
//! So the parent ignores `SIGINT` and the child restores the default before `exec`. The
//! terminal sends the signal to the whole foreground process group either way: Claude
//! Code sees its interrupt, this process survives to tear the gateway down. That is what
//! a shell does, for the same reason.
//!
//! Two symbols' worth of libc is declared here rather than taken as a dependency.
//! `SIGINT`, `SIG_DFL` and `SIG_IGN` have these values on every Unix this runs on.

use std::ffi::OsStr;
use std::path::Path;
use std::process::{Command, Stdio};

#[cfg(unix)]
mod sig {
    extern "C" {
        fn signal(signum: i32, handler: usize) -> usize;
    }

    const SIGINT: i32 = 2;
    const SIG_DFL: usize = 0;
    const SIG_IGN: usize = 1;

    pub fn ignore_interrupt() {
        unsafe {
            signal(SIGINT, SIG_IGN);
        }
    }

    /// Runs in the child between fork and exec. `signal` is async-signal-safe, which is
    /// the entire requirement on code in that window.
    pub fn restore_interrupt() {
        unsafe {
            signal(SIGINT, SIG_DFL);
        }
    }
}

#[cfg(not(unix))]
mod sig {
    pub fn ignore_interrupt() {}
    pub fn restore_interrupt() {}
}

pub use sig::ignore_interrupt;

/// The compose project name.
///
/// Fixed rather than derived: podman-compose would otherwise name the project after the
/// directory holding the compose files, which is now a cache directory. The teardown
/// filter matches on this label, so the two have to agree.
pub const PROJECT: &str = "claude-container";

/// Environment every podman invocation needs.
#[derive(Clone)]
pub struct Env {
    pub context: String,
    pub container_dir: String,
    pub host_json: String,
    pub host_dir: String,
    pub squid_conf: String,
    pub squid_allow: String,
    /// Variables only some runs need, so that a component that is off contributes no
    /// names at all. The git sidecar's mounts and policy arrive this way: compose
    /// substitutes them only in the layer that declares the service, and that layer is
    /// only in the file list when the sidecar was asked for.
    pub extra: Vec<(String, String)>,
}

fn base(env: &Env) -> Command {
    let mut c = Command::new("podman");
    c.env("PODMAN_COMPOSE_PROVIDER", "podman-compose")
        .env("COMPOSE_PROJECT_NAME", PROJECT)
        .env("CONTEXT", &env.context)
        .env("CLAUDE_CONTAINER_DIR", &env.container_dir)
        .env("CLAUDE_HOST_JSON", &env.host_json)
        .env("CLAUDE_HOST_DIR", &env.host_dir)
        .env("CLAUDE_SQUID_CONF", &env.squid_conf)
        .env("CLAUDE_SQUID_ALLOW", &env.squid_allow);
    for (k, v) in &env.extra {
        c.env(k, v);
    }
    apply_child_signals(&mut c);
    c
}

fn apply_child_signals(c: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            c.pre_exec(|| {
                sig::restore_interrupt();
                Ok(())
            });
        }
    }
    let _ = c;
}

/// `podman compose -f ... -f ... <args>`
pub fn compose(env: &Env, files: &[impl AsRef<Path>], args: &[impl AsRef<OsStr>]) -> Command {
    let mut c = base(env);
    c.arg("compose");
    for f in files {
        c.arg("-f").arg(f.as_ref());
    }
    for a in args {
        c.arg(a.as_ref());
    }
    c
}

/// Wait for a child, killing it if it outstays a deadline.
///
/// `std` has no timed wait, and the probe needs one: an attempt that hangs waiting on
/// input is exactly the kind of failure it exists to characterise, and it should still
/// produce a report. Polling is fine at this granularity -- the alternative is a signal
/// handler for one bounded wait.
///
/// The elapsed duration is returned alongside the exit code because the probe's report
/// reads them together: a command that exited non-zero in under a second explains an
/// empty proxy log by itself, and the measurement the deadline test already makes is the
/// one that says so. `None` is a run that did not exit on its own -- the deadline stopped
/// it, or it could not be waited for.
pub fn wait_with_timeout(
    child: &mut std::process::Child,
    timeout: std::time::Duration,
) -> (Option<i32>, std::time::Duration) {
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return (status.code().or(Some(1)), start.elapsed()),
            Ok(None) => {}
            Err(_) => return (None, start.elapsed()),
        }
        if start.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return (None, start.elapsed());
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// A plain `podman` call whose output is captured rather than shown.
pub fn quiet(env: &Env, args: &[&str]) -> Option<String> {
    let mut c = base(env);
    c.args(args).stdin(Stdio::null());
    let out = c.output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The same, with the container's stderr appended to its stdout.
///
/// `podman logs` relays a container's two streams to its own, so a caller reading only
/// stdout loses everything the container wrote to stderr. For squid that is every
/// diagnostic it produces: `assets/squid.conf` directs `access_log` at `stdio:/dev/stdout`
/// and `cache_log` at `stdio:/dev/stderr`, so a proxy that refused its configuration says
/// so entirely on the stream `quiet` discards -- which is the log the probe reports and
/// the log a session is filed under.
///
/// The two streams are concatenated rather than interleaved, `std` having no way to
/// preserve their relative order; the access lines arrive first and the diagnostics after.
///
/// The container id lookups keep `quiet`: a warning on stderr there would be read as part
/// of the id.
pub fn quiet_combined(env: &Env, args: &[&str]) -> Option<String> {
    let mut c = base(env);
    c.args(args).stdin(Stdio::null());
    let out = c.output().ok()?;
    let mut s = String::from_utf8_lossy(&out.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&out.stderr));
    Some(s)
}
