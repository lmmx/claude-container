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
    /// json carries cost, duration, turn count and the session id.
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

    /// Resume a web session in this terminal
    #[usage(long, help_heading = "Claude Code options (passed through)")]
    pub teleport: bool,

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
        if self.teleport {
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
        for (flag, on) in [
            ("--cloud", self.cloud),
            ("--teleport", self.teleport),
            ("--rc", self.remote_control),
        ] {
            if on {
                a.push(flag.into());
            }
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
