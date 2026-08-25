//! The egress log, and tearing the gateway down.
//!
//! Every gateway session is appended to one file with a header recording what the run
//! was allowed to do, so that the Squid access lines underneath can be read back in
//! context. The header keeps the timestamp in field 2, which is what the `awk` recipe in
//! the README indexes.

use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::PathBuf;

use crate::host;
use crate::mounts::Mount;
use crate::podman::{self, Env, PROJECT};

pub fn log_path() -> PathBuf {
    host::env_path("CLAUDE_EGRESS_LOG").unwrap_or_else(|| host::state_dir().join("egress.log"))
}

/// What the header records about a run.
pub struct Session {
    pub egress_mode: &'static str,
    pub run_mode: &'static str,
    pub workspace: String,
    pub workspace_mode: &'static str,
    pub mounts: String,
    pub claude_args: String,
}

impl Session {
    pub fn new(
        egress_mode: &'static str,
        run_mode: &'static str,
        workspace: &std::path::Path,
        workspace_mode: &'static str,
        mounts: &[Mount],
        claude_args: &[String],
    ) -> Self {
        let mounts = if mounts.is_empty() {
            "none".to_string()
        } else {
            mounts
                .iter()
                .map(Mount::describe)
                .collect::<Vec<_>>()
                .join(",")
        };
        let claude_args = if claude_args.is_empty() {
            "none".to_string()
        } else {
            claude_args.join(" ")
        };
        Session {
            egress_mode,
            run_mode,
            workspace: workspace.display().to_string(),
            workspace_mode,
            mounts,
            claude_args,
        }
    }

    pub fn header(&self) -> String {
        let mut s = String::new();
        let _ = write!(
            s,
            "=== {} egress={} mode={} dir={} workspace={} mounts={} claude_args={}",
            now_utc(),
            self.egress_mode,
            self.run_mode,
            self.workspace,
            self.workspace_mode,
            self.mounts,
            self.claude_args
        );
        s
    }
}

/// Capture the proxy's logs under a header, then bring the stack down.
pub fn teardown(env: &Env, files: &[PathBuf], session: &Session) {
    let path = log_path();
    match proxy_container(env, Scope::Any) {
        Some(cid) => {
            let logs = podman::quiet_combined(env, &["logs", &cid]).unwrap_or_default();
            match append(&path, &session.header(), &logs) {
                Ok(()) => eprintln!("egress log appended to {}", path.display()),
                Err(e) => eprintln!("WARNING: could not write {}: {e}", path.display()),
            }
        }
        None => eprintln!("WARNING: no proxy container found to log"),
    }

    let _ = podman::compose(env, files, &["down"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

/// The proxy's log so far, for a caller that wants to read it rather than file it.
pub fn proxy_logs(env: &Env) -> String {
    match proxy_container(env, Scope::Any) {
        Some(cid) => podman::quiet_combined(env, &["logs", &cid]).unwrap_or_default(),
        None => String::new(),
    }
}

/// Whether the gateway is serving, rather than merely having been created.
///
/// A squid that exits while parsing its configuration leaves a container behind, so
/// `Scope::Any` still resolves it and its log still reads back -- which is why an empty
/// tally alone cannot tell a client that ignored the proxy from a proxy that was never
/// there to ignore.
pub fn proxy_running(env: &Env) -> bool {
    proxy_container(env, Scope::Running).is_some()
}

/// Which containers a lookup matches.
///
/// Teardown wants the exited case, because that is where the log of a failed startup
/// lives. The probe wants the running case, because that is the question it is asking.
enum Scope {
    Running,
    Any,
}

fn proxy_container(env: &Env, scope: Scope) -> Option<String> {
    let out = podman::quiet(
        env,
        &[
            "ps",
            match scope {
                Scope::Running => "-q",
                Scope::Any => "-aq",
            },
            "--filter",
            &format!("label=io.podman.compose.project={PROJECT}"),
            "--filter",
            "label=com.docker.compose.service=proxy",
        ],
    )?;
    out.lines()
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn append(path: &PathBuf, header: &str, logs: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut f = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(f, "{header}")?;
    f.write_all(logs.as_bytes())?;
    if !logs.ends_with('\n') {
        writeln!(f)?;
    }
    Ok(())
}

/// `2026-08-24T08:10:00Z`, without a date library.
///
/// UTC rather than the shell version's local time: a log that outlives the session that
/// wrote it is better off without an ambiguous offset.
fn now_utc() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Howard Hinnant's civil-from-days, for days since the Unix epoch.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::civil_from_days;

    #[test]
    fn epoch_and_known_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_000), (2022, 1, 8));
        // 2024 was a leap year: day 60 of that year is 29 February.
        assert_eq!(civil_from_days(19_782), (2024, 2, 29));
    }
}
