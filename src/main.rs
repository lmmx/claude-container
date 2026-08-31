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

use claude_container::{
    assets, cli, compose, egress, gitgateway, host, mounts, podman, precondition, probe,
};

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

    // The two argument-shaped checks the parser cannot make, before anything with a side
    // effect: `HostConfig::resolve` seeds a default allowlist into the config directory and
    // `Assets::prepare` writes the stack out, and neither belongs to a command line that was
    // never going to run.
    //
    // `requires` is a conjunction over flag selectors and two different flags start a
    // sidecar, so "one of this group" has no spelling in the spec. The upstream is validated
    // here and parsed again in `resolve_git_gateway`, which keeps that function readable
    // without a value threaded through everything in between; `Upstream::parse` is pure.
    if let Some(flag) = args.sidecar_flag_without_sidecar() {
        fail(format!(
            "{flag} configures the git sidecar, and this run starts none.\n       \
             Add --github for GitHub, or --git-upstream user@host for anything else."
        ));
    }
    if let Some(dest) = &args.git_upstream {
        gitgateway::or_fail(gitgateway::Upstream::parse(dest));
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
    // `--github` is one intent -- "this session works with GitHub" -- that three separate
    // mechanisms serve: an identity to commit with, destinations squid will permit, and a
    // sidecar holding the credential. Expanded here rather than asked for three times.
    let git = args.git || args.github.is_some() || args.git_upstream.is_some();
    // `--allow github` is not implied by `--git-upstream`: a self-hosted git host is reached
    // over SSH through the sidecar and is not an HTTP destination the proxy has any part in.
    let allow = claude_container::allow::with_github_implied(&args.allow, args.github.is_some());

    let gitconfig = resolve_gitconfig(git);
    // Held for the whole run: dropping it removes this run's generated keys.
    let gitgw = resolve_git_gateway(&args);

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

    let migrated = assets.ensure_fragment_reachable(&allow);
    let allow_fragment = assets.write_allow_fragment(&allow);
    if !allow.is_empty() {
        println!(
            "ALLOW: {} (in addition to api.anthropic.com)",
            allow.join(", ")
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
            git_gateway: gitgw.is_some(),
            git_upstream: gitgw.as_ref().and_then(git_upstream_layer),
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
        extra: gitgw
            .as_ref()
            .map(gitgateway::Session::compose_env)
            .unwrap_or_default(),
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

    // The git sidecar contains a per-run key, so a leftover one from an earlier session is
    // authenticating a keypair this run did not generate. It is always replaced.
    let mut services: Vec<&str> = Vec::new();
    if gateway {
        // A configuration this run repaired only takes effect in a squid that starts
        // after it, so a gateway from an earlier session has to go first.
        if migrated {
            egress::replace_stale_proxy(&env, &plan.files);
        }
        services.push("proxy");
    }
    if gitgw.is_some() {
        egress::remove_stale_service(&env, gitgateway::SERVICE);
        services.push(gitgateway::SERVICE);
    }
    if !services.is_empty() {
        start_gateways(&env, &plan.files, args.build, &services);
        for s in &services {
            // A dead proxy under --probe is not this function's to report: probe::report
            // reads the same liveness and log below and describes it as GATEWAY DID NOT
            // START, distinguishing an empty log from a FATAL one. Exiting here first would
            // discard that distinction for the one mode that exists to make it -- git-gateway
            // has no such report, so it keeps failing loudly through this path in every mode.
            if *s == "proxy" && args.probe {
                continue;
            }
            require_serving(&env, s, args.build);
        }
    }
    if headless {
        println!("MODE: HEADLESS");
    }

    // How the run ended is preserved rather than reduced to an exit status here: the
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

/// The gitconfig to mount, with a word about anything in it that is not only an identity.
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

/// The git sidecar's per-run material, or nothing when it was not asked for.
///
/// A missing key does not stop a `--github` run. `--github` is a statement about the
/// session, and most of what it grants -- an identity, `gh`, public clone over HTTPS --
/// needs no credential at all. Refusing to start would deny all of that over the part the
/// user may not have needed. `--github=push` is different: it names an operation that cannot
/// happen without the key, so it fails rather than starting a session that will refuse every
/// push.
///
/// `--git-upstream` is the second case throughout. It grants nothing but the sidecar -- no
/// allowlist group, no second transport -- so a run of it without a usable key is a run of
/// nothing, and it fails for a missing key whether or not push was asked for.
fn resolve_git_gateway(args: &cli::Args) -> Option<gitgateway::Session> {
    let (upstream, access) = match (&args.github, &args.git_upstream) {
        (Some(mode), _) => (
            gitgateway::Upstream::github(),
            gitgateway::or_fail(gitgateway::Access::parse(mode.as_deref())),
        ),
        // `--git-push` rather than a value on the flag, so the two halves of "where" and
        // "how much" stay one word each.
        (_, Some(dest)) => (
            gitgateway::or_fail(gitgateway::Upstream::parse(dest)),
            if args.git_push {
                gitgateway::Access::Push
            } else {
                gitgateway::Access::Read
            },
        ),
        _ => return None,
    };
    let named = args.git_key.is_some();
    let key = match &args.git_key {
        Some(p) => host::expand_tilde(p),
        None => host::home().join(".ssh/id_ed25519"),
    };

    if !key.is_file() {
        // Naming a key that is not there is a typo; not having the default one is a
        // situation. They get different answers -- except under --git-upstream, where the
        // sidecar is the whole of what was asked for and a session without it does nothing.
        if named || access == gitgateway::Access::Push || args.git_upstream.is_some() {
            host::fail(format!("git gateway: no such key: {}", key.display()));
        }
        eprintln!(
            "NOTE: no key at {} -- running without the git",
            key.display()
        );
        eprintln!("      sidecar. Public clone and fetch over HTTPS and `gh` still work;");
        eprintln!("      private read and push do not. Name one with --git-key.");
        return None;
    }

    if gitgateway::is_encrypted(&key) {
        host::fail(format!(
            "git gateway: {} is passphrase-protected, and the sidecar runs with no way to\n\
             \x20      answer a prompt. Use an unencrypted key, or a deploy key made for this.",
            key.display()
        ));
    }

    // The two things that make an upstream verifiable, gathered before the session so that a
    // host with no recorded key stops the run rather than reaching a sidecar that then
    // refuses every connection with a host key warning.
    let (known_hosts, address) = if upstream.is_github() {
        (None, None)
    } else {
        let source = args
            .git_known_hosts
            .as_deref()
            .map(host::expand_tilde)
            .unwrap_or_else(|| host::home().join(".ssh/known_hosts"));
        let entry = gitgateway::or_fail(gitgateway::upstream_known_hosts(&upstream, &source));
        let addr = host::resolve_host(&upstream.host).unwrap_or_else(|e| {
            host::fail(format!(
                "git gateway: {e}\n\
                 \x20      The name is resolved here and pinned into the sidecar, so that was\n\
                 \x20      this machine's resolver answering. For a .local name, check that\n\
                 \x20      `getent hosts {}` returns an address before the run.",
                upstream.host
            ))
        });
        // A name that resolved to itself was already an address, and pinning it would put a
        // line mapping an address to itself in the sidecar's /etc/hosts.
        let addr = (addr != upstream.host).then_some(addr);
        (Some(entry), addr)
    };

    let session = gitgateway::or_fail(gitgateway::Session::prepare(gitgateway::Request {
        key: &key,
        access,
        repos: &args.git_repo,
        upstream,
        known_hosts,
        address,
    }));
    for line in session.describe() {
        println!("{line}");
    }
    Some(session)
}

/// The sidecar's per-run compose lines, for an upstream the image knows nothing about.
///
/// `None` for GitHub, whose host key is baked and whose name public DNS answers, so the
/// generated layer has nothing to add to the service `compose.gitgateway.yml` declares.
fn git_upstream_layer(s: &gitgateway::Session) -> Option<compose::UpstreamLayer<'_>> {
    Some(compose::UpstreamLayer {
        host: &s.upstream.host,
        address: s.address.as_deref(),
        known_hosts: s.upstream_known_hosts.as_deref()?,
    })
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

/// Start the gateways first; `run` does not reliably honour `depends_on`.
///
/// Both sidecars go up in one call so that a workspace which reaches either of them finds
/// it already listening. Naming the services explicitly rather than bringing the whole
/// project up keeps `run --rm` in charge of the workspace container's lifetime.
fn start_gateways(env: &podman::Env, files: &[PathBuf], build: bool, services: &[&str]) {
    let mut a: Vec<&str> = vec!["--in-pod", "false", "up", "-d"];
    if build {
        a.push("--build");
    }
    a.extend_from_slice(services);
    let status = podman::compose(env, files, &a).status();
    match status {
        Ok(s) if s.success() => {}
        Ok(s) => fail(format!(
            "could not start {} (podman exited {s})",
            services.join(" and ")
        )),
        Err(e) => fail(format!("could not run podman: {e}")),
    }
}

/// Refuse to hand the workspace a sidecar that is not there, and say why in the sidecar's
/// own words.
///
/// `up -d` reports on whether a container was started, not on what it did next. A sidecar
/// that exits while reading its configuration therefore leaves a successful `up` behind, and
/// the first thing to notice is the workspace, when it reaches for the sidecar -- where
/// the absence presents as a name that does not resolve, since only a running container is
/// registered with the network's DNS. `ssh: Could not resolve hostname git-gateway` is
/// what a dead sshd looks like from the other side, and it names the network rather than
/// the fault.
///
/// The settle interval is for exactly that failure: a container rejected by its own
/// configuration is gone within milliseconds of the start that reported success, but not
/// necessarily before this runs.
fn require_serving(env: &podman::Env, service: &str, build: bool) {
    std::thread::sleep(Duration::from_millis(300));
    if egress::service_running(env, service) {
        return;
    }
    eprintln!("FATAL: {service} was started and is no longer running. Its log:");
    let logs = egress::service_logs(env, service);
    if logs.trim().is_empty() {
        eprintln!("    (empty)");
    } else {
        for line in logs.lines() {
            eprintln!("    {line}");
        }
    }
    // The sidecars bake their configuration rather than mounting it the way the proxy
    // mounts squid.conf, so an edit to one of those files reaches a container only through
    // a rebuild -- and `up -d` reuses a cached image without saying that it did. Not said
    // to a run that already rebuilt, where it would misdescribe a log that does match the
    // assets and send the reader back over ground they have covered.
    if !build {
        eprintln!(
            "       (a log disagreeing with the assets means a cached image: retry with --build)"
        );
    }
    fail(format!(
        "{service} is not serving; the workspace would meet its absence as a DNS failure"
    ));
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
