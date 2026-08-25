//! Run Claude Code in a rootless Podman container with a default-deny egress boundary.
//!
//! The workspace container sits alone on an internal network that by construction cannot
//! leave the host; a sibling Squid container is attached to both that network and the
//! outside, so it is the only path out. Because the filtering happens in a separate
//! container, nothing Claude Code runs can modify its own network rules.
//!
//! This binary decides which compose layers apply, generates the one layer that cannot
//! be written ahead of time, starts the gateway, runs Claude, and records what the
//! gateway saw.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use claude_container::{assets, cli, compose, egress, host, mounts, podman, precondition, probe};

use assets::Assets;
use host::fail;

/// Memory cap for the workspace container. "none" disables it. Only applied when the
/// host can actually enforce it -- see `host::cgroup_limits_available`.
fn mem_limit() -> Option<String> {
    let v = std::env::var("CLAUDE_CONTAINER_MEM").unwrap_or_else(|_| "4g".into());
    if v == "none" || v.is_empty() {
        None
    } else {
        Some(v)
    }
}

fn main() -> ExitCode {
    let args = cli::Args::parse();

    // From here on this process must outlive its children, so that the gateway is torn
    // down and logged even when the session ends with Ctrl-C.
    podman::ignore_interrupt();

    if args.precondition {
        return ExitCode::from(precondition::run());
    }

    let hostcfg = host::HostConfig::resolve();
    let assets = Assets::prepare();
    if assets.external {
        eprintln!("NOTE: compose stack from {}", assets.dir.display());
    }

    // `required_unless("--precondition")` guarantees this.
    let dir = args.dir.clone().expect("a workspace directory");
    let workspace = host::resolve_dir(&dir).unwrap_or_else(|e| {
        // `-r abc123 ~/repo` parses the id as the workspace, because `--resume` takes
        // its value with `=`. Say so rather than only reporting a missing directory.
        if args.resume == Some(None) {
            eprintln!(
                "ERROR: {e}\n       --resume takes its value with '=': try -r={} instead.",
                dir.display()
            );
            std::process::exit(1);
        }
        fail(e)
    });

    let mounts = mounts::collect(&args.extra, &args.ro).unwrap_or_else(|e| fail(e));
    let selinux = host::selinux_opt();
    let gitconfig = resolve_gitconfig(args.git);

    // A probe answers "what did this reach", which is only meaningful when nothing is
    // filtered and the run cannot block on a terminal.
    let gateway = !args.no_gateway;
    let allowlist = !args.unrestricted_network && !args.probe;
    let headless = args.print.is_some() || args.probe;

    let egress_mode = if !gateway {
        "none"
    } else if allowlist {
        println!("EGRESS: RESTRICTED (allowlist, logged)");
        "restricted"
    } else {
        println!("EGRESS: PERMISSIVE (all HTTP(S) permitted, logged)");
        "permissive"
    };
    if !gateway {
        println!("WARNING: EGRESS: UNOBSERVED (no gateway, nothing logged)");
    }
    if args.probe {
        println!(
            "MODE: PROBE (permissive egress, {}s deadline)",
            args.probe_timeout
        );
    }

    assets.warn_if_fragment_unreachable(&args.allow);
    let allow_fragment = assets.write_allow_fragment(&args.allow);
    if !args.allow.is_empty() {
        println!(
            "ALLOW: {} (in addition to api.anthropic.com)",
            args.allow.join(", ")
        );
    }

    let remote = args.remote_flags();
    if !remote.is_empty() && gateway && allowlist {
        eprintln!(
            "WARNING: {}: needs claude.ai, which the restricted allowlist",
            remote.join(" ")
        );
        eprintln!("         may not permit. Run with -n, or uncomment the anthropic_auth lines");
        eprintln!("         in {}.", assets.squid_conf.display());
    }

    let plan = compose::plan(
        &assets,
        compose::PlanInput {
            gateway,
            headless,
            ro_workspace: args.ro_workspace,
            workspace: &workspace,
            mounts: &mounts,
            selinux,
            mem_limit: compose::enforceable_mem_limit(mem_limit().as_deref()),
            gitconfig: gitconfig.as_deref(),
        },
    );

    let env = podman::Env {
        context: workspace.display().to_string(),
        container_dir: assets.dir.display().to_string(),
        host_json: hostcfg.json.display().to_string(),
        host_dir: hostcfg.dir.display().to_string(),
        squid_conf: assets.squid_conf_for(allowlist).display().to_string(),
        squid_allow: allow_fragment.display().to_string(),
    };

    // --self-test replaces the entrypoint rather than appending to it: the service's
    // entrypoint is `claude --dangerously-skip-permissions`, and the mode exists to take
    // the client out of the question by making the requests itself.
    let (entrypoint, run_args) = if args.self_test {
        (Some("/bin/sh"), probe::self_test_argv())
    } else {
        (None, claude_command_line(&args, &mounts))
    };

    let session = egress::Session::new(
        egress_mode,
        if args.self_test {
            "self-test"
        } else if headless {
            "headless"
        } else {
            "interactive"
        },
        &workspace,
        if args.ro_workspace { "ro" } else { "rw" },
        &mounts,
        &run_args,
    );

    if gateway {
        start_gateway(&env, &plan.files, args.build);
    }
    if headless {
        println!("MODE: HEADLESS");
    }

    // How the run ended is carried rather than reduced to an exit status here: the
    // probe's report is qualified by it, because a command that failed on its own
    // produced no proxy traffic for a reason the proxy cannot report.
    let (end, elapsed) = if args.probe {
        run_probe(
            &env,
            &plan.files,
            args.build,
            entrypoint,
            &run_args,
            args.probe_timeout,
        )
    } else {
        (
            run_claude(&env, &plan.files, args.build, entrypoint, &run_args),
            Duration::ZERO,
        )
    };

    // Liveness is read before teardown, so the verdict describes the gateway's state at
    // report time rather than the emptiness of a tally.
    if args.probe {
        let outcome = probe::Outcome {
            gateway_running: egress::proxy_running(&env),
            end,
            elapsed,
            self_test: args.self_test,
        };
        print!("{}", probe::report(&egress::proxy_logs(&env), &outcome));
    }

    if gateway {
        egress::teardown(&env, &plan.files, &session);
    }

    match end {
        probe::RunEnd::Exited(0) => ExitCode::SUCCESS,
        probe::RunEnd::Exited(c) => ExitCode::from(c.clamp(0, 255) as u8),
        probe::RunEnd::Deadline | probe::RunEnd::NotRun => ExitCode::FAILURE,
    }
}

/// Everything after the service name, in the order claude expects it.
///
/// The prompt goes last so claude reads it as the positional query.
fn claude_command_line(args: &cli::Args, mounts: &[mounts::Mount]) -> Vec<String> {
    let mut v = mounts::add_dir_args(mounts);
    v.extend(args.claude_args());
    v.extend(args.passthrough.iter().cloned());
    if let Some(prompt) = &args.print {
        v.push(prompt.clone());
    }
    v
}

/// The gitconfig to mount, with a word about anything in it that is not just an identity.
fn resolve_gitconfig(want: bool) -> Option<PathBuf> {
    if !want {
        return None;
    }
    let Some(path) = host::gitconfig() else {
        eprintln!("WARNING: --git was given but no ~/.gitconfig exists; commits in the");
        eprintln!("         container will still fail for want of an identity");
        return None;
    };
    if let Ok(conf) = std::fs::read_to_string(&path) {
        let warnings = host::gitconfig_credential_warnings(&conf);
        if !warnings.is_empty() {
            eprintln!("WARNING: {} is more than an identity:", path.display());
            for w in &warnings {
                eprintln!("           {w}");
            }
            eprintln!("         It is mounted read-only, but the agent can read it.");
        }
    }
    println!("GIT: mounting {} read-only", path.display());
    Some(path)
}

/// Run under a deadline, so a command that blocks still yields a report.
fn run_probe(
    env: &podman::Env,
    files: &[PathBuf],
    build: bool,
    entrypoint: Option<&str>,
    run_args: &[String],
    timeout_secs: u64,
) -> (probe::RunEnd, Duration) {
    let mut cmd = podman::compose(env, files, &compose_run_args(build, entrypoint, run_args));
    match cmd.spawn() {
        Ok(mut child) => {
            let (code, elapsed) =
                podman::wait_with_timeout(&mut child, Duration::from_secs(timeout_secs));
            match code {
                Some(c) => (probe::RunEnd::Exited(c), elapsed),
                None => {
                    eprintln!("\nprobe: stopped after {timeout_secs}s");
                    (probe::RunEnd::Deadline, elapsed)
                }
            }
        }
        Err(e) => {
            eprintln!("ERROR: could not run podman: {e}");
            (probe::RunEnd::NotRun, Duration::ZERO)
        }
    }
}

/// The `podman compose ... run` argument list shared by both run paths.
///
/// An entrypoint override goes before the service name, where compose's own flags live;
/// everything after it is the command, which compose appends to whichever entrypoint is
/// in force.
fn compose_run_args(build: bool, entrypoint: Option<&str>, run_args: &[String]) -> Vec<String> {
    let mut a: Vec<String> = ["--in-pod", "false", "run", "--rm"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    if build {
        a.push("--build".into());
    }
    if let Some(e) = entrypoint {
        a.push("--entrypoint".into());
        a.push(e.into());
    }
    a.push("claude-auth-workspace".into());
    a.extend(run_args.iter().cloned());
    a
}

/// Start the gateway first; `run` does not reliably honour `depends_on`.
fn start_gateway(env: &podman::Env, files: &[PathBuf], build: bool) {
    let mut a: Vec<&str> = vec!["--in-pod", "false", "up", "-d"];
    if build {
        a.push("--build");
    }
    a.push("proxy");
    let status = podman::compose(env, files, &a).status();
    match status {
        Ok(s) if s.success() => {}
        Ok(s) => fail(format!("could not start the gateway (podman exited {s})")),
        Err(e) => fail(format!("could not run podman: {e}")),
    }
}

fn run_claude(
    env: &podman::Env,
    files: &[PathBuf],
    build: bool,
    entrypoint: Option<&str>,
    run_args: &[String],
) -> probe::RunEnd {
    match podman::compose(env, files, &compose_run_args(build, entrypoint, run_args)).status() {
        Ok(s) => probe::RunEnd::Exited(s.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("ERROR: could not run podman: {e}");
            probe::RunEnd::NotRun
        }
    }
}
