//! What the argument line means, and what it turns into.
//!
//! These assert the parts of the runner that decide what podman is told: how the
//! positional tail splits, which flags are forwarded and in what order, which
//! directories become mounts, and what the generated compose layer says. Nothing here
//! needs podman, because none of it runs a container.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use claude_container::allow;
use claude_container::cli::Args;
use claude_container::compose::{self, PlanInput};
use claude_container::egress::Session;
use claude_container::mounts::{self, Mode};

fn parse(words: &[&str]) -> Args {
    let owned: Vec<&OsStr> = words.iter().map(OsStr::new).collect();
    Args::parse_from(&owned).expect("should parse")
}

/// The failure text a user would actually read, rendered by the same function `parse()`
/// prints -- a harness that formats its own approximation proves nothing.
fn parse_err(words: &[&str]) -> String {
    let owned: Vec<&OsStr> = words.iter().map(OsStr::new).collect();
    match Args::parse_from(&owned) {
        Ok(_) => panic!("expected a parse failure for {words:?}"),
        Err(e) => usage::render_failure(Args::spec(), &owned, &e),
    }
}

/// A directory tree under a unique temp root, so tests do not collide.
fn scratch(name: &str, children: &[&str]) -> PathBuf {
    let root =
        std::env::temp_dir().join(format!("cc-test-{}-{}-{name}", std::process::id(), line!()));
    let _ = fs::remove_dir_all(&root);
    for c in children {
        fs::create_dir_all(root.join(c)).unwrap();
    }
    fs::create_dir_all(&root).unwrap();
    root
}

// ---- the positional tail ----

#[test]
fn extra_directories_and_passthrough_split_on_the_double_dash() {
    let a = parse(&["/ws", "/one", "/two", "--", "--max-turns", "3"]);

    assert_eq!(a.dir, Some(PathBuf::from("/ws")));
    assert_eq!(a.extra, vec![PathBuf::from("/one"), PathBuf::from("/two")]);
    assert_eq!(a.passthrough, vec!["--max-turns", "3"]);
}

#[test]
fn a_tail_without_a_double_dash_is_all_directories() {
    let a = parse(&["/ws", "/one"]);
    assert_eq!(a.extra, vec![PathBuf::from("/one")]);
    assert!(a.passthrough.is_empty());
}

#[test]
fn a_flag_we_also_define_survives_the_double_dash() {
    // `--ro` after `--` is claude's problem, not ours: it must not become a mount.
    let a = parse(&["/ws", "--", "--ro", "/etc"]);
    assert!(a.ro.is_empty());
    assert!(a.extra.is_empty());
    assert_eq!(a.passthrough, vec!["--ro", "/etc"]);
}

#[test]
fn flags_may_follow_the_extra_directories() {
    // The shell version parsed flags in any position; this keeps that.
    let a = parse(&["/ws", "/one", "--ro", "/ref"]);
    assert_eq!(a.ro, vec![PathBuf::from("/ref")]);
    assert_eq!(a.extra, vec![PathBuf::from("/one")]);
}

// ---- resume, and the ambiguity that made it take `=` ----

#[test]
fn a_bare_resume_leaves_the_following_directory_alone() {
    let a = parse(&["-r", "/ws"]);
    assert_eq!(a.resume, Some(None));
    assert_eq!(a.dir, Some(PathBuf::from("/ws")));
}

#[test]
fn resume_with_an_id_takes_it_with_an_equals() {
    for words in [
        ["-r=abc123", "/ws"].as_slice(),
        ["--resume=abc123", "/ws"].as_slice(),
    ] {
        let a = parse(words);
        assert_eq!(a.resume, Some(Some("abc123".into())));
        assert_eq!(a.dir, Some(PathBuf::from("/ws")));
    }
}

#[test]
fn no_resume_flag_is_none() {
    assert_eq!(parse(&["/ws"]).resume, None);
}

// ---- forwarding ----

#[test]
fn recognised_flags_are_rebuilt_for_claude() {
    let a = parse(&[
        "--model",
        "opus",
        "--effort",
        "high",
        "-c",
        "--fork-session",
        "/ws",
    ]);
    assert_eq!(
        a.claude_args(),
        vec![
            "--continue",
            "--fork-session",
            "--model",
            "opus",
            "--effort",
            "high"
        ]
    );
}

#[test]
fn print_forwards_the_flag_but_not_the_prompt() {
    // The prompt goes last on the command line, after the passthrough args, so it is
    // not part of the flag list.
    let a = parse(&["-p", "summarise this", "/ws"]);
    assert_eq!(a.claude_args(), vec!["--print"]);
    assert_eq!(a.print.as_deref(), Some("summarise this"));
}

#[test]
fn prompt_is_an_alias_for_print() {
    assert_eq!(
        parse(&["--prompt", "hi", "/ws"]).print.as_deref(),
        Some("hi")
    );
}

#[test]
fn remote_surface_flags_are_reported_for_the_allowlist_warning() {
    let a = parse(&["--cloud", "--rc", "/ws"]);
    assert_eq!(a.remote_flags(), vec!["--cloud", "--rc"]);
    assert_eq!(parse(&["/ws"]).remote_flags(), Vec::<&str>::new());
}

#[test]
fn remote_control_is_an_alias_for_rc() {
    assert!(parse(&["--remote-control", "/ws"]).remote_control);
}

// ---- refusals ----

#[test]
fn an_unknown_flag_is_refused_rather_than_read_as_a_directory() {
    let e = parse_err(&["--nonsense", "/ws"]);
    assert!(e.contains("nonsense"), "{e}");
}

#[test]
fn output_format_requires_a_prompt() {
    let e = parse_err(&["--output-format", "json", "/ws"]);
    assert!(e.contains("--print"), "{e}");
}

#[test]
fn effort_rejects_a_level_that_does_not_exist() {
    let e = parse_err(&["--effort", "extreme", "/ws"]);
    assert!(e.contains("extreme"), "{e}");
}

#[test]
fn a_missing_workspace_is_refused() {
    let e = parse_err(&[]);
    assert!(e.to_lowercase().contains("required"), "{e}");
}

#[test]
fn the_precondition_check_needs_no_workspace() {
    let a = parse(&["--precondition"]);
    assert!(a.precondition);
    assert!(a.dir.is_none());
}

#[test]
fn the_precondition_check_must_be_given_alone() {
    let e = parse_err(&["--precondition", "/ws"]);
    assert!(e.contains("precondition"), "{e}");
}

// ---- mounts ----

#[test]
fn writable_and_read_only_directories_become_mounts_under_mnt() {
    let root = scratch("mounts", &["notes", "reference"]);
    let m = mounts::collect(&[root.join("notes")], &[root.join("reference")]).unwrap();

    assert_eq!(m.len(), 2);
    assert_eq!(m[0].target(), "/mnt/notes");
    assert_eq!(m[0].mode, Mode::Rw);
    assert_eq!(m[1].target(), "/mnt/reference");
    assert_eq!(m[1].mode, Mode::Ro);

    assert_eq!(
        mounts::add_dir_args(&m),
        vec!["--add-dir", "/mnt/notes", "--add-dir", "/mnt/reference"]
    );
    assert_eq!(m[1].describe(), "/mnt/reference:ro");
}

#[test]
fn two_directories_with_one_basename_are_refused() {
    let root = scratch("collide", &["a/src", "b/src"]);
    let err = mounts::collect(&[root.join("a/src"), root.join("b/src")], &[]).unwrap_err();

    assert!(err.contains("basename 'src'"), "{err}");
    assert!(err.contains("/mnt/src"), "{err}");
}

#[test]
fn a_directory_that_does_not_exist_is_refused() {
    let err = mounts::collect(&[PathBuf::from("/definitely/not/here")], &[]).unwrap_err();
    assert!(err.contains("not a directory"), "{err}");
}

#[test]
fn the_selinux_option_is_appended_to_the_volume_line() {
    let root = scratch("selinux", &["notes"]);
    let m = mounts::collect(&[root.join("notes")], &[]).unwrap();

    assert!(m[0].volume_line("").ends_with(":/mnt/notes:rw"));
    assert!(m[0].volume_line(",z").ends_with(":/mnt/notes:rw,z"));
}

// ---- the generated compose layer ----

fn plan_input<'a>(
    workspace: &'a Path,
    mounts: &'a [mounts::Mount],
    ro_workspace: bool,
    mem: Option<&'a str>,
) -> PlanInput<'a> {
    PlanInput {
        gateway: true,
        git_gateway: false,
        git_upstream: None,
        headless: false,
        ro_workspace,
        workspace,
        mounts,
        selinux: "",
        mem_limit: mem,
        gitconfig: None,
    }
}

#[test]
fn nothing_to_override_generates_no_file() {
    let ws = PathBuf::from("/ws");
    let input = plan_input(&ws, &[], false, None);
    assert!(compose::override_yaml(&input).is_none());
}

#[test]
fn the_override_carries_mounts_and_memory_limits() {
    let root = scratch("override", &["notes"]);
    let m = mounts::collect(&[root.join("notes")], &[]).unwrap();
    let ws = PathBuf::from("/ws");

    let yaml = compose::override_yaml(&plan_input(&ws, &m, true, Some("4g"))).unwrap();

    assert!(
        yaml.starts_with("services:\n  claude-auth-workspace:\n"),
        "{yaml}"
    );
    assert!(yaml.contains("    volumes:\n"), "{yaml}");
    assert!(yaml.contains("      - /ws:/workspace:ro\n"), "{yaml}");
    assert!(yaml.contains(":/mnt/notes:rw\n"), "{yaml}");
    assert!(yaml.contains("    mem_limit: 4g\n"), "{yaml}");
    assert!(yaml.contains("    memswap_limit: 4g\n"), "{yaml}");
}

#[test]
fn a_read_only_workspace_precedes_the_extra_mounts() {
    let root = scratch("order", &["notes"]);
    let m = mounts::collect(&[root.join("notes")], &[]).unwrap();
    let ws = PathBuf::from("/ws");

    let yaml = compose::override_yaml(&plan_input(&ws, &m, true, None)).unwrap();
    let ws_at = yaml.find("/workspace:ro").unwrap();
    let mnt_at = yaml.find("/mnt/notes").unwrap();
    assert!(ws_at < mnt_at, "{yaml}");
}

// ---- the egress log header ----

#[test]
fn the_header_keeps_the_timestamp_in_field_two() {
    // README documents `awk '/^=== /{m=$2} ...'` against this file.
    let session = Session::new(
        "restricted",
        "headless",
        Path::new("/ws"),
        "rw",
        &[],
        &["--print".to_string()],
    );
    let header = session.header();
    let fields: Vec<&str> = header.split_whitespace().collect();

    assert_eq!(fields[0], "===");
    assert!(
        fields[1].starts_with("20") && fields[1].ends_with('Z'),
        "{header}"
    );
    assert_eq!(fields[2], "egress=restricted");
    assert!(header.contains("mounts=none"), "{header}");
    assert!(header.contains("claude_args=--print"), "{header}");
}

#[test]
fn the_header_lists_every_mount_with_its_mode() {
    let root = scratch("header", &["notes", "reference"]);
    let m = mounts::collect(&[root.join("notes")], &[root.join("reference")]).unwrap();
    let session = Session::new("permissive", "interactive", Path::new("/ws"), "ro", &m, &[]);

    let header = session.header();
    assert!(
        header.contains("mounts=/mnt/notes:rw,/mnt/reference:ro"),
        "{header}"
    );
    assert!(header.contains("workspace=ro"), "{header}");
    assert!(header.contains("claude_args=none"), "{header}");
}

// ---- teleport: the id has to be reachable ----

#[test]
fn teleport_forwards_its_session_id() {
    let a = parse(&["--teleport=abc123", "/ws"]);
    assert_eq!(a.teleport, Some(Some("abc123".into())));
    assert_eq!(a.claude_args(), vec!["--teleport", "abc123"]);
}

#[test]
fn a_bare_teleport_still_forwards_the_flag_alone() {
    let a = parse(&["--teleport", "/ws"]);
    assert_eq!(a.teleport, Some(None));
    assert_eq!(a.claude_args(), vec!["--teleport"]);
    assert_eq!(a.dir, Some(PathBuf::from("/ws")));
}

#[test]
fn teleport_is_still_reported_as_a_remote_surface() {
    assert_eq!(
        parse(&["--teleport=x", "/ws"]).remote_flags(),
        vec!["--teleport"]
    );
    assert!(parse(&["/ws"]).remote_flags().is_empty());
}

// ---- allow groups ----

#[test]
fn allow_groups_accumulate_and_are_validated() {
    let a = parse(&["--allow", "github", "--allow", "npm", "/ws"]);
    assert_eq!(a.allow, vec!["github", "npm"]);

    let e = parse_err(&["--allow", "everything", "/ws"]);
    assert!(e.contains("everything"), "{e}");
}

#[test]
fn every_advertised_group_actually_exists() {
    // The choices list in the CLI and the table in allow.rs must not drift apart.
    for name in ["anthropic-auth", "github", "npm", "telemetry"] {
        assert!(
            allow::find(name).is_some(),
            "{name} is offered but not defined"
        );
    }
    assert_eq!(allow::names().len(), 4);
}

// ---- git ----

#[test]
fn the_gitconfig_mount_is_read_only() {
    let ws = PathBuf::from("/ws");
    let gc = PathBuf::from("/home/me/.gitconfig");
    let mut input = plan_input(&ws, &[], false, None);
    input.gitconfig = Some(&gc);

    let yaml = compose::override_yaml(&input).unwrap();
    assert!(
        yaml.contains("      - /home/me/.gitconfig:/home/node/.gitconfig:ro\n"),
        "{yaml}"
    );
}

// ---- the git sidecar ----

#[test]
fn github_is_one_flag_and_push_is_a_word_within_it() {
    use claude_container::gitgateway::Access;

    assert!(parse(&["/ws"]).github.is_none());
    assert_eq!(parse(&["--github", "/ws"]).github, Some(None));
    assert_eq!(
        parse(&["--github=push", "/ws"]).github,
        Some(Some("push".into()))
    );

    assert_eq!(Access::parse(None).unwrap(), Access::Read);
    assert_eq!(Access::parse(Some("push")).unwrap(), Access::Push);
}

#[test]
fn a_gateway_mode_that_does_not_exist_is_refused() {
    let e = parse_err(&["--github=everything", "/ws"]);
    assert!(e.contains("everything"), "{e}");
}

#[test]
fn the_key_and_repo_flags_need_a_sidecar() {
    // Naming a key without starting the sidecar would mount it nowhere, which is a
    // request that cannot be honoured rather than one with no effect. The parser cannot
    // state it -- `requires` is a conjunction and two flags start a sidecar -- so it is
    // asserted on the check that replaced it.
    assert_eq!(
        parse(&["--git-key", "/k", "/ws"]).sidecar_flag_without_sidecar(),
        Some("--git-key")
    );
    assert_eq!(
        parse(&["--git-repo", "lmmx/repo", "/ws"]).sidecar_flag_without_sidecar(),
        Some("--git-repo")
    );

    // Either flag satisfies it, which is the whole reason the parser could not.
    for words in [
        ["--github", "--git-key", "/k", "/ws"].as_slice(),
        ["--git-upstream", "u@h", "--git-key", "/k", "/ws"].as_slice(),
        ["--github", "--git-repo", "lmmx/repo", "/ws"].as_slice(),
        ["--git-upstream", "u@h", "--git-repo", "/srv/git/x", "/ws"].as_slice(),
    ] {
        assert_eq!(
            parse(words).sidecar_flag_without_sidecar(),
            None,
            "{words:?}"
        );
    }
}

#[test]
fn one_sidecar_carries_one_upstream() {
    // The sidecar holds one credential and dials one destination; naming two is a request
    // for something it is not shaped to be, and is refused at parse time rather than by
    // one of them silently winning.
    let e = parse_err(&["--github", "--git-upstream", "umbrel@umbrel.local", "/ws"]);
    assert!(
        e.contains("--git-upstream") || e.contains("--github"),
        "{e}"
    );
}

#[test]
fn a_generic_upstream_needs_the_caged_network_too() {
    // Same conflict as --github, and for the same reason: --no-gateway drops the layer
    // that declares the network the sidecar attaches to.
    let e = parse_err(&["--no-gateway", "--git-upstream", "u@h", "/ws"]);
    assert!(e.contains("no-gateway"), "{e}");
}

#[test]
fn push_and_known_hosts_belong_to_the_generic_upstream() {
    // Both describe a --git-upstream run. Under --github the access is a value on the flag
    // and the host key is baked, so either one alone names a run that cannot use it.
    for words in [
        ["--git-push", "/ws"].as_slice(),
        ["--git-known-hosts", "/k", "/ws"].as_slice(),
    ] {
        let e = parse_err(words);
        assert!(e.contains("--git-upstream"), "{e}");
    }
    let a = parse(&["--git-upstream", "umbrel@umbrel.local", "--git-push", "/ws"]);
    assert!(a.git_push);
    assert_eq!(a.git_upstream.as_deref(), Some("umbrel@umbrel.local"));
}

#[test]
fn a_generic_upstream_pins_its_address_and_its_host_key_into_the_sidecar() {
    // The two per-run facts about an upstream the image was not built against. The address
    // is here because a container resolves through a stub no mDNS responder answers, and
    // the host key is here because it comes from this machine's known_hosts.
    let ws = PathBuf::from("/ws");
    let kh = PathBuf::from("/run/gitgw/upstream_known_hosts");
    let mut input = plan_input(&ws, &[], false, None);
    input.git_gateway = true;
    input.git_upstream = Some(compose::UpstreamLayer {
        host: "umbrel.local",
        address: Some("192.168.1.42"),
        known_hosts: &kh,
    });

    let yaml = compose::override_yaml(&input).unwrap();
    assert!(yaml.contains("  git-gateway:\n"), "{yaml}");
    assert!(yaml.contains("- \"umbrel.local:192.168.1.42\""), "{yaml}");
    assert!(
        yaml.contains("- /run/gitgw/upstream_known_hosts:/etc/ssh/upstream_known_hosts:ro"),
        "{yaml}"
    );
    // Read-only, like every other credential-shaped mount the sidecar takes: the gate does
    // not rewrite the list it is checking the far side against.
    assert!(!yaml.contains("upstream_known_hosts:rw"), "{yaml}");
    // The workspace is not given the name at all. Its remotes are rewritten to the sidecar,
    // so a workspace that could resolve the upstream could also try to reach it directly.
    let workspace_half = yaml.split("  git-gateway:").next().unwrap();
    assert!(!workspace_half.contains("umbrel.local"), "{yaml}");
}

#[test]
fn an_upstream_named_by_address_pins_nothing() {
    let ws = PathBuf::from("/ws");
    let kh = PathBuf::from("/run/gitgw/upstream_known_hosts");
    let mut input = plan_input(&ws, &[], false, None);
    input.git_gateway = true;
    input.git_upstream = Some(compose::UpstreamLayer {
        host: "192.168.1.42",
        address: None,
        known_hosts: &kh,
    });

    let yaml = compose::override_yaml(&input).unwrap();
    // An /etc/hosts line mapping an address to itself is not a thing to write.
    assert!(!yaml.contains("extra_hosts"), "{yaml}");
    assert!(yaml.contains("/etc/ssh/upstream_known_hosts:ro"), "{yaml}");
}

#[test]
fn a_github_sidecar_generates_no_layer_of_its_own() {
    // GitHub's key is baked and its name is answered by public DNS, so the generated layer
    // has nothing to say about the service `compose.gitgateway.yml` already declares.
    let ws = PathBuf::from("/ws");
    let mut input = plan_input(&ws, &[], false, None);
    input.git_gateway = true;
    assert!(compose::override_yaml(&input).is_none());
}

#[test]
fn the_workspace_override_never_names_the_credential() {
    // The whole claim of the sidecar is that the key has no path into the workspace. The
    // generated layer is where a mount would have to appear, so its absence is testable.
    let ws = PathBuf::from("/ws");
    let gc = PathBuf::from("/home/me/.gitconfig");
    let mut input = plan_input(&ws, &[], false, None);
    input.gitconfig = Some(&gc);
    input.git_gateway = true;

    let yaml = compose::override_yaml(&input).unwrap();
    assert!(!yaml.contains(".ssh/id_ed25519"), "{yaml}");
    assert!(!yaml.contains("/run/secrets/git-key"), "{yaml}");
}

#[test]
fn a_tilde_key_path_is_expanded_before_it_is_looked_for() {
    let home = std::env::var("HOME").unwrap();
    let p = claude_container::host::expand_tilde(Path::new("~/.ssh/id_ed25519"));
    assert_eq!(p, PathBuf::from(format!("{home}/.ssh/id_ed25519")));
    // an absolute path is left alone
    assert_eq!(
        claude_container::host::expand_tilde(Path::new("/etc/key")),
        PathBuf::from("/etc/key")
    );
}

#[test]
fn a_gitconfig_carrying_only_an_identity_raises_nothing() {
    let conf = "[user]\n\tname = Someone\n\temail = someone@example.com\n";
    assert!(claude_container::host::gitconfig_credential_warnings(conf).is_empty());
}

#[test]
fn a_gitconfig_that_includes_another_file_is_called_out_as_partial() {
    // The mount contains one file, and git resolves the include against a path that is
    // not mounted, so the identity the container commits with may not be there.
    let include = "[include]\n\tpath = ~/.gitconfig-shared\n";
    let w = claude_container::host::gitconfig_credential_warnings(include);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].starts_with("line 1: an include directive"), "{w:?}");

    let conditional =
        "[user]\n\tname = Someone\n[includeIf \"gitdir:~/work/\"]\n\tpath = ~/.gitconfig-work\n";
    let w = claude_container::host::gitconfig_credential_warnings(conditional);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].starts_with("line 3: an includeIf directive"), "{w:?}");
}

#[test]
fn a_commented_out_include_raises_nothing() {
    let conf = "# [include]\n; [includeIf \"gitdir:/x\"]\n[user]\n\temail = a@b.c\n";
    assert!(claude_container::host::gitconfig_credential_warnings(conf).is_empty());
}

#[test]
fn a_gitconfig_carrying_credentials_is_called_out() {
    let helper = "[credential]\n\thelper = store\n";
    assert_eq!(
        claude_container::host::gitconfig_credential_warnings(helper).len(),
        1
    );

    let token = "[url \"https://x-access-token:ghp_secret@github.com/\"]\n\tinsteadOf = https://github.com/\n";
    assert!(!claude_container::host::gitconfig_credential_warnings(token).is_empty());
}

// ---- probe ----

#[test]
fn probe_forces_permissive_and_headless_without_a_prompt() {
    let a = parse(&["--probe", "/ws"]);
    assert!(a.probe);
    assert!(a.print.is_none());
    assert_eq!(a.probe_timeout, 60);
}

#[test]
fn probe_takes_a_deadline() {
    assert_eq!(
        parse(&["--probe", "--probe-timeout", "5", "/ws"]).probe_timeout,
        5
    );
}

#[test]
fn a_deadline_without_a_probe_is_refused() {
    let e = parse_err(&["--probe-timeout", "5", "/ws"]);
    assert!(e.contains("--probe"), "{e}");
}

#[test]
fn probing_without_a_gateway_is_refused() {
    // There would be nothing to observe.
    let e = parse_err(&["--probe", "--no-gateway", "/ws"]);
    assert!(e.contains("no-gateway") || e.contains("probe"), "{e}");
}

#[test]
fn probing_with_a_selected_group_is_refused() {
    // A probe mounts the permissive configuration, which contains no include line, so the
    // group could not take effect and naming it would state something untrue.
    let e = parse_err(&["--probe", "--allow", "github", "/ws"]);
    assert!(e.contains("allow") || e.contains("probe"), "{e}");
}

#[test]
fn the_self_test_needs_a_probe_to_report_it() {
    let a = parse(&["--probe", "--self-test", "/ws"]);
    assert!(a.self_test);
    assert!(!parse(&["--probe", "/ws"]).self_test);

    let e = parse_err(&["--self-test", "/ws"]);
    assert!(e.contains("--probe"), "{e}");
}
