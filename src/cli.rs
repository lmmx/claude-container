//! The command-line surface.
//!
//! Two families of flag share one line here. The container flags are this program's
//! own; the Claude Code flags are recognised only so they can be forwarded, and are
//! reproduced rather than proxied so that `--help` documents what actually works and
//! a typo is refused here instead of inside the container.
//!
//! Anything not listed reaches `claude` verbatim after `--`.

use std::path::PathBuf;
use usage::Cli;

/// Launch a containerized Claude workspace.
///
/// The first directory is the workspace and is writable; any further ones are mounted
/// writable at /mnt/<name>. The network is restricted by default: egress permits
/// Anthropic only.
// `unknown_flags = "error"` is the point of recognising Claude Code's flags here at all.
// Usage's default is to treat an unrecognised flag-like word as a value, which is what
// the shell version did by accident: `claude-container --typo ~/repo` silently took
// `--typo` as the workspace directory. An unknown flag is a mistake, and `--` is the way
// to mean one literally.
#[derive(Cli, Debug)]
#[usage(bin = "claude-container", version, unknown_flags = "error")]
pub struct Args {
    // ---- container ----
    /// Force a rebuild of the container image
    #[usage(short = 'b', long, help_heading = "Container options")]
    pub build: bool,

    /// Permit all HTTP(S) egress, still via the gateway (logged; non-HTTP still blocked)
    #[usage(short = 'n', long, help_heading = "Container options")]
    pub unrestricted_network: bool,

    /// Bypass the gateway entirely. Nothing is logged
    #[usage(long, help_heading = "Container options")]
    pub no_gateway: bool,

    /// Mount DIR read-only at /mnt/<name>. Repeatable
    ///
    /// Read-only is a property of the mount, not of your files: the host copy is
    /// untouched and stays writable.
    #[usage(
        long,
        value_name = "DIR",
        value_hint = ValueHint::DirPath,
        help_heading = "Container options"
    )]
    pub ro: Vec<PathBuf>,

    /// Mount the workspace itself read-only
    #[usage(long, help_heading = "Container options")]
    pub ro_workspace: bool,

    /// Prove podman honours `internal: true`, then exit
    ///
    /// Run this before trusting anything else: if a container on an internal network
    /// can reach the internet, every control downstream is decoration.
    #[usage(long, exclusive, help_heading = "Container options")]
    pub precondition: bool,

    /// Open a named group of hosts in the allowlist. Repeatable
    ///
    /// api.anthropic.com is always permitted; everything else is opt-in. Opening a group
    /// permits the destination, not an operation: squid relays a CONNECT tunnel opaquely,
    /// so `--allow github` permits pushes and gists as much as it permits clones.
    #[usage(
        long,
        value_name = "GROUP",
        choices("anthropic-auth", "github", "npm", "telemetry"),
        help_heading = "Container options"
    )]
    pub allow: Vec<String>,

    /// Mount ~/.gitconfig read-only so commits inside the container have an identity
    ///
    /// Local git needs no network and this grants none. For a session that talks to
    /// GitHub, use --github, which implies this.
    #[usage(long, help_heading = "Container options")]
    pub git: bool,

    /// This session works with GitHub: identity, network and credential, in one flag
    ///
    /// Implies --git and --allow github, and starts the git sidecar that stores your SSH
    /// key. Bare, the session can clone and fetch, including private repositories.
    /// `--github=push` also lets it push.
    ///
    /// The key is mounted into the sidecar and never into the workspace, so nothing the
    /// agent runs can read it. The sidecar decides which git operations it will forward,
    /// which is why push is a word here rather than something the workspace can choose.
    ///
    /// Conflicts with --no-gateway, which drops the compose layer declaring the internal
    /// network the sidecar joins -- and which removes the boundary this exists to keep a
    /// credential behind.
    #[usage(
        long,
        require_equals,
        value_name = "MODE",
        choices("push"),
        conflicts("--no-gateway"),
        help_heading = "Container options"
    )]
    pub github: Option<Option<String>>,

    /// The SSH key the sidecar authenticates to GitHub with
    ///
    /// Mounted read-only into the sidecar and nowhere else. Must be unencrypted: a
    /// container running non-interactively has nothing to answer a passphrase with.
    /// Defaults to ~/.ssh/id_ed25519. Not declared as a parser default: a default value
    /// counts as present for `requires`, which would demand --github on every run.
    #[usage(
        long,
        value_name = "PATH",
        value_hint = ValueHint::FilePath,
        requires("--github"),
        help_heading = "Container options"
    )]
    pub git_key: Option<PathBuf>,

    /// Restrict the sidecar to a repository, as owner/name. Repeatable
    ///
    /// Without one, the gateway serves any repository the key reaches, which is the
    /// weaker default and is reported as such at startup.
    #[usage(
        long,
        value_name = "REPO",
        requires("--github"),
        help_heading = "Container options"
    )]
    pub git_repo: Vec<String>,

    /// Run once with permissive egress and report what the gateway saw, then exit
    ///
    /// Forces headless and permit-all, runs the command under a deadline, and digests
    /// the proxy log. Distinguishes a denied host from one that was allowed and still
    /// failed, from a client that never used the proxy at all.
    ///
    /// Conflicts with --allow: the permissive configuration a probe mounts contains no
    /// include line, so a group selected alongside it takes no effect and reporting it
    /// as active would describe a file that is not the file mounted.
    #[usage(
        long,
        conflicts("--no-gateway", "--allow"),
        help_heading = "Container options"
    )]
    pub probe: bool,

    /// With --probe, ask for two known hosts instead of running Claude Code
    ///
    /// Replaces the entrypoint with curl and requests api.anthropic.com and
    /// example.com, both permitted under the permissive egress a probe mounts. A
    /// verdict other than ALL REQUESTS PERMITTED here is the harness, not a client,
    /// which is what makes a subsequent probe of a real command readable.
    #[usage(long, requires("--probe"), help_heading = "Container options")]
    pub self_test: bool,

    /// Seconds a --probe run may take before it is stopped
    #[usage(
        long,
        value_name = "SECS",
        default = "60",
        requires("--probe"),
        help_heading = "Container options"
    )]
    pub probe_timeout: u64,

    // ---- claude: session ----
    /// Run headless with TEXT as the prompt, then exit
    #[usage(
        short = 'p',
        long,
        alias = "prompt",
        value_name = "TEXT",
        help_heading = "Claude Code options (passed through)"
    )]
    pub print: Option<String>,

    /// Continue the most recent session in this directory
    #[usage(
        short = 'c',
        long = "continue",
        help_heading = "Claude Code options (passed through)"
    )]
    pub continue_session: bool,

    /// Resume a session by id; omit =ID for the picker
    ///
    /// Takes its value with `=` so that a bare `-r` followed by a directory stays a
    /// directory: `-r=abc123 ~/repo` resumes, `-r ~/repo` opens the picker.
    #[usage(
        short = 'r',
        long,
        require_equals,
        value_name = "ID",
        help_heading = "Claude Code options (passed through)"
    )]
    pub resume: Option<Option<String>>,

    /// With -c/-r, branch into a new session rather than continuing the existing one
    #[usage(long, help_heading = "Claude Code options (passed through)")]
    pub fork_session: bool,

    // ---- claude: model ----
    /// opus | sonnet | haiku | fable, or a full model id
    ///
    /// Prefer a full id for anything scripted: the aliases move between releases.
    #[usage(
        long,
        value_name = "NAME",
        choices("opus", "sonnet", "haiku", "fable"),
        choices_strict = false,
        help_heading = "Claude Code options (passed through)"
    )]
    pub model: Option<String>,

    /// Reasoning effort level
    #[usage(
        long,
        value_name = "LEVEL",
        choices("low", "medium", "high", "xhigh", "max", "ultracode"),
        help_heading = "Claude Code options (passed through)"
    )]
    pub effort: Option<String>,

    // ---- claude: prompt and output ----
    /// Append TEXT to the default system prompt
    #[usage(
        long,
        value_name = "TEXT",
        help_heading = "Claude Code options (passed through)"
    )]
    pub append_system_prompt: Option<String>,

    /// text | json | stream-json. Needs -p
    ///
    /// json reports cost, duration, turn count and the session id.
    #[usage(
        long,
        value_name = "FORMAT",
        choices("text", "json", "stream-json"),
        requires("--print"),
        help_heading = "Claude Code options (passed through)"
    )]
    pub output_format: Option<String>,

    /// Constrain -p output to a JSON schema
    #[usage(
        long,
        value_name = "SCHEMA",
        requires("--print"),
        help_heading = "Claude Code options (passed through)"
    )]
    pub json_schema: Option<String>,

    // ---- claude: remote surfaces ----
    /// Create/target a web session on claude.ai
    #[usage(long, help_heading = "Claude Code options (passed through)")]
    pub cloud: bool,

    /// Resume a web session in this terminal; --teleport=ID for a specific one
    ///
    /// Claude Code documents this as `claude --teleport <session id>`, and reports
    /// preconditions -- a dirty git tree, a session that does not exist, a checkout
    /// pointing at a different repo -- before it does anything. Passing it as a bare
    /// switch, as this runner used to, made the id unreachable.
    #[usage(
        long,
        require_equals,
        value_name = "ID",
        help_heading = "Claude Code options (passed through)"
    )]
    pub teleport: Option<Option<String>>,

    /// Interactive session via Remote Control
    #[usage(
        long = "rc",
        alias = "remote-control",
        help_heading = "Claude Code options (passed through)"
    )]
    pub remote_control: bool,

    // ---- claude: diagnostics ----
    /// Debug output, optionally filtered (use --debug=FILTER)
    #[usage(
        long,
        require_equals,
        value_name = "FILTER",
        help_heading = "Claude Code options (passed through)"
    )]
    pub debug: Option<Option<String>>,

    // ---- positionals ----
    /// The workspace directory, mounted writable at /workspace
    #[usage(value_hint = ValueHint::DirPath, required_unless("--precondition"))]
    pub dir: Option<PathBuf>,

    /// Further directories to mount writable at /mnt/<name>
    #[usage(value_name = "DIR", value_hint = ValueHint::DirPath)]
    pub extra: Vec<PathBuf>,

    /// Arguments after `--`, passed to claude verbatim
    ///
    /// Gated behind `--` rather than merely permitted after it, so that a flag this
    /// program also defines -- `--ro`, say -- reaches claude untouched instead of being
    /// claimed here.
    #[usage(value_name = "CLAUDE_ARGS", double_dash = "required")]
    pub passthrough: Vec<String>,
}

impl Args {
    /// The flags that need claude.ai, which the restricted allowlist may not permit.
    pub fn remote_flags(&self) -> Vec<&'static str> {
        let mut v = Vec::new();
        if self.cloud {
            v.push("--cloud");
        }
        if self.teleport.is_some() {
            v.push("--teleport");
        }
        if self.remote_control {
            v.push("--rc");
        }
        v
    }

    /// Reassemble the recognised Claude Code flags, in a stable order, for forwarding.
    ///
    /// The prompt is not here: it goes last on the command line as claude's positional
    /// query, after the passthrough arguments.
    pub fn claude_args(&self) -> Vec<String> {
        let mut a = Vec::new();
        if self.print.is_some() {
            a.push("--print".into());
        }
        if self.continue_session {
            a.push("--continue".into());
        }
        match &self.resume {
            Some(Some(id)) => {
                a.push("--resume".into());
                a.push(id.clone());
            }
            Some(None) => a.push("--resume".into()),
            None => {}
        }
        if self.fork_session {
            a.push("--fork-session".into());
        }
        for (flag, val) in [
            ("--model", &self.model),
            ("--effort", &self.effort),
            ("--append-system-prompt", &self.append_system_prompt),
            ("--output-format", &self.output_format),
            ("--json-schema", &self.json_schema),
        ] {
            if let Some(v) = val {
                a.push(flag.into());
                a.push(v.clone());
            }
        }
        for (flag, on) in [("--cloud", self.cloud), ("--rc", self.remote_control)] {
            if on {
                a.push(flag.into());
            }
        }
        // The session id, when there is one, has to reach claude as its value.
        match &self.teleport {
            Some(Some(id)) => {
                a.push("--teleport".into());
                a.push(id.clone());
            }
            Some(None) => a.push("--teleport".into()),
            None => {}
        }
        match &self.debug {
            Some(Some(f)) => {
                a.push("--debug".into());
                a.push(f.clone());
            }
            Some(None) => a.push("--debug".into()),
            None => {}
        }
        a
    }
}
