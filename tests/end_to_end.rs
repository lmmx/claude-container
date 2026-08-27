//! The whole runner, against a podman that is a shell script.
//!
//! `tests/cli.rs` asserts what the argument line means; this asserts what the process
//! does with it. A stub on `PATH` answers the four podman calls a run makes -- bring the
//! gateway up, run the workspace service, look the proxy container up, read its log --
//! and records every argv it was given, so the compose command line and the probe's
//! verdict can both be asserted without a container runtime.
//!
//! The stub is what makes D1's failure reproducible: a proxy that exited leaves a
//! container `podman ps -aq` still resolves and `podman logs` still reads, and the
//! distinction between that and a client ignoring the proxy is exactly what the stub can
//! be told to simulate.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A stub `podman`, plus the HOME and XDG directories a run writes into.
struct Harness {
    root: PathBuf,
}

/// What the stub pretends the gateway is doing.
struct Gateway {
    /// Whether `podman ps -q` resolves a container, which is liveness.
    running: bool,
    /// What `podman logs` returns.
    log: &'static str,
    /// Whether the container wrote it to stderr rather than stdout.
    ///
    /// Squid splits the two: `access_log` goes to `stdio:/dev/stdout` and `cache_log`,
    /// which contains every diagnostic including the `FATAL:` line naming a configuration
    /// it refused, to `stdio:/dev/stderr`. A reader of stdout alone sees a dead proxy as
    /// silent.
    on_stderr: bool,
}

impl Harness {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("cc-e2e-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for d in ["bin", "home", "cache", "config", "state", "assets", "ws"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }

        // The compose stack is copied rather than referenced: a run writes `allow.conf`
        // into whatever `CLAUDE_CONTAINER_DIR` names, and that is not the repository.
        for entry in fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("assets")).unwrap() {
            let p = entry.unwrap().path();
            if p.is_file() {
                fs::copy(&p, root.join("assets").join(p.file_name().unwrap())).unwrap();
            }
        }

        let stub = root.join("bin/podman");
        fs::write(
            &stub,
            r#"#!/bin/sh
# Every invocation, one line per argv, for the test to read back.
printf '%s\n' "$*" >> "$STUB_ARGV"
case "$1 $2" in
  "ps -q")  [ "$STUB_RUNNING" = "1" ] && echo proxy0123 ;;
  "ps -aq") echo proxy0123 ;;
  "logs "*) if [ "$STUB_STDERR" = "1" ]; then cat "$STUB_LOG" >&2; else cat "$STUB_LOG"; fi ;;
  *)        exit "${STUB_RUN_EXIT:-0}" ;;
esac
exit 0
"#,
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
        }

        Harness { root }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    fn run(&self, gateway: Gateway, args: &[&str]) -> Output {
        let log = self.path("proxy.log");
        fs::write(&log, gateway.log).unwrap();

        Command::new(env!("CARGO_BIN_EXE_claude-container"))
            .args(args)
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    self.path("bin").display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            )
            .env("HOME", self.path("home"))
            .env("XDG_CACHE_HOME", self.path("cache"))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_STATE_HOME", self.path("state"))
            .env("CLAUDE_CONTAINER_DIR", self.path("assets"))
            .env("CLAUDE_CONTAINER_MEM", "none")
            .env("STUB_ARGV", self.path("argv"))
            .env("STUB_LOG", &log)
            .env("STUB_RUNNING", if gateway.running { "1" } else { "0" })
            .env("STUB_STDERR", if gateway.on_stderr { "1" } else { "0" })
            .output()
            .expect("the runner should start")
    }

    /// Every podman command line the run issued, in order.
    fn argv(&self) -> Vec<String> {
        fs::read_to_string(self.path("argv"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn workspace(&self) -> String {
        self.path("ws").display().to_string()
    }
}

const ACCESS_LOG: &str = "1755000000.000 120 172.20.0.3 TCP_TUNNEL/200 5000 CONNECT api.anthropic.com:443 - HIER_DIRECT/1.2.3.4 -\n1755000000.500 90 172.20.0.3 TCP_TUNNEL/200 4000 CONNECT example.com:443 - HIER_DIRECT/1.2.3.5 -\n";

const FATAL: &str = "FATAL: Bungled /etc/squid/conf.d/allow.conf line 4: http_access allow CONNECT cc_github\nSquid Cache (Version 6.9): Terminated abnormally.\n";

/// The gateway that served the run, which is the ordinary case.
fn serving(log: &'static str) -> Gateway {
    Gateway {
        running: true,
        log,
        on_stderr: false,
    }
}

#[test]
fn a_probe_starts_the_gateway_then_runs_the_workspace_service() {
    let h = Harness::new("order");
    let out = h.run(serving(ACCESS_LOG), &["--probe", &h.workspace()]);
    assert!(out.status.success(), "{out:?}");

    let argv = h.argv();
    let up = argv
        .iter()
        .position(|l| l.contains("up -d proxy"))
        .expect("the gateway is brought up");
    let run = argv
        .iter()
        .position(|l| l.contains("run --rm claude-auth-workspace"))
        .expect("the workspace service is run");
    let down = argv
        .iter()
        .position(|l| l.ends_with(" down"))
        .expect("the stack is torn down");
    assert!(up < run && run < down, "{argv:#?}");
}

#[test]
fn a_probe_reports_the_hosts_the_gateway_saw() {
    let h = Harness::new("hosts");
    let out = h.run(serving(ACCESS_LOG), &["--probe", &h.workspace()]);
    let stdout = String::from_utf8_lossy(&out.stdout);

    assert!(stdout.contains("ALL REQUESTS PERMITTED"), "{stdout}");
    assert!(stdout.contains("api.anthropic.com"), "{stdout}");
    assert!(stdout.contains("example.com"), "{stdout}");
}

#[test]
fn a_gateway_that_exited_is_named_rather_than_the_client() {
    // D1: `podman ps -aq` still resolves a squid that died parsing its configuration, and
    // `podman logs` returns the diagnostic rather than an access log.
    let h = Harness::new("dead");
    let out = h.run(
        // On stderr, as squid writes it: reading stdout alone reports the proxy as
        // having said nothing, which is the log that names the cause being discarded a
        // second time.
        Gateway {
            running: false,
            log: FATAL,
            on_stderr: true,
        },
        &["--probe", &h.workspace()],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);

    assert!(stdout.contains("GATEWAY DID NOT START"), "{stdout}");
    assert!(
        stdout.contains("Bungled /etc/squid/conf.d/allow.conf"),
        "{stdout}"
    );
    assert!(!stdout.contains("NO PROXY TRAFFIC"), "{stdout}");
}

#[test]
fn a_silent_log_from_a_live_gateway_still_implicates_the_client() {
    let h = Harness::new("silent");
    let out = h.run(serving(""), &["--probe", &h.workspace()]);
    let stdout = String::from_utf8_lossy(&out.stdout);

    assert!(stdout.contains("NO PROXY TRAFFIC"), "{stdout}");
    assert!(stdout.contains("ignores HTTPS_PROXY"), "{stdout}");
}

#[test]
fn the_self_test_replaces_the_entrypoint_and_asks_for_both_hosts() {
    let h = Harness::new("selftest");
    let out = h.run(
        serving(ACCESS_LOG),
        &["--probe", "--self-test", &h.workspace()],
    );
    assert!(out.status.success(), "{out:?}");

    let run = h
        .argv()
        .into_iter()
        .find(|l| l.contains("claude-auth-workspace"))
        .expect("the workspace service is run");
    assert!(run.contains("--entrypoint /bin/sh"), "{run}");
    assert!(run.contains("https://api.anthropic.com/"), "{run}");
    assert!(run.contains("https://example.com/"), "{run}");
    assert!(!run.contains("--dangerously-skip-permissions"), "{run}");
}

#[test]
fn an_ordinary_run_forwards_claude_flags_and_leaves_the_entrypoint_alone() {
    let h = Harness::new("ordinary");
    let out = h.run(
        serving(ACCESS_LOG),
        &["-p", "count the files", "--model", "opus", &h.workspace()],
    );
    assert!(out.status.success(), "{out:?}");

    let run = h
        .argv()
        .into_iter()
        .find(|l| l.contains("claude-auth-workspace"))
        .expect("the workspace service is run");
    assert!(!run.contains("--entrypoint"), "{run}");
    assert!(
        run.ends_with("--print --model opus count the files"),
        "{run}"
    );
}

#[test]
fn the_generated_fragment_is_written_where_compose_mounts_it_from() {
    let h = Harness::new("fragment");
    h.run(
        serving(ACCESS_LOG),
        &["--allow", "github", "-p", "hi", &h.workspace()],
    );

    let fragment = fs::read_to_string(h.path("assets/allow.conf")).expect("allow.conf is written");
    assert!(fragment.contains("acl cc_github dstdomain"), "{fragment}");
}

#[test]
fn the_egress_log_records_the_session_under_a_header() {
    let h = Harness::new("egress");
    h.run(serving(ACCESS_LOG), &["--probe", &h.workspace()]);

    let log = fs::read_to_string(h.path("state/claude-container/egress.log"))
        .expect("the egress log is appended");
    assert!(log.contains("=== 20"), "{log}");
    assert!(log.contains("egress=permissive"), "{log}");
    assert!(log.contains("CONNECT api.anthropic.com:443"), "{log}");
}

#[test]
fn a_self_test_run_is_recorded_as_one_in_the_egress_log() {
    let h = Harness::new("egress-selftest");
    h.run(
        serving(ACCESS_LOG),
        &["--probe", "--self-test", &h.workspace()],
    );

    let log = fs::read_to_string(h.path("state/claude-container/egress.log")).unwrap();
    assert!(log.contains("mode=self-test"), "{log}");
}
