//! Assembling the compose stack, and the one part of it that has to be generated.
//!
//! Layer order matters and is fixed:
//!
//! | file                   | adds                                            |
//! | ---------------------- | ----------------------------------------------- |
//! | `compose.yml`          | build, mounts, workspace, entrypoint, hardening  |
//! | `compose.locked.yml`   | internal network, gateway, proxy env vars        |
//! | `compose.headless.yml` | drops the TTY                                    |
//! | generated override     | extra mounts and memory limits -- always last    |
//!
//! Compose has no syntax for a variable-length volume list, and rootless podman rejects
//! a memory limit it cannot enforce rather than ignoring it. Both of those are decided
//! per invocation, which is why the last layer is written at run time instead of
//! shipped.

use std::fs;
use std::path::{Path, PathBuf};

use crate::assets::Assets;
use crate::gitgateway::UPSTREAM_KNOWN_HOSTS;
use crate::host::{cgroup_limits_available, fail};
use crate::mounts::Mount;

/// A generated compose file that removes itself when the run ends.
pub struct Override {
    pub path: PathBuf,
}

impl Drop for Override {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub struct Plan {
    /// `-f` arguments, in layer order.
    pub files: Vec<PathBuf>,
    /// Kept alive so the generated file outlives the podman calls that read it.
    pub _override: Option<Override>,
}

/// Everything the generated layer and the layer list depend on.
///
/// `Assets` is deliberately not a field: only the file list needs it, while the
/// generated YAML is a function of these values alone and can be asserted on directly.
pub struct PlanInput<'a> {
    pub gateway: bool,
    /// Whether the git sidecar's layer joins the stack.
    pub git_gateway: bool,
    /// What the sidecar needs for an upstream its image was not built against. `None` for a
    /// run with no sidecar, and for `--github`, whose host key and name the image and public
    /// DNS already answer for.
    pub git_upstream: Option<UpstreamLayer<'a>>,
    pub headless: bool,
    pub ro_workspace: bool,
    pub workspace: &'a Path,
    pub mounts: &'a [Mount],
    pub selinux: &'a str,
    pub mem_limit: Option<&'a str>,
    /// Host `~/.gitconfig`, when `--git` asked for it and the file exists.
    pub gitconfig: Option<&'a Path>,
}

/// The two per-run facts about a non-GitHub upstream that reach the sidecar as compose.
///
/// Both are here rather than in `compose.gitgateway.yml` because both are decided by the
/// run: the file is written from this machine's `known_hosts` seconds before the container
/// starts, and the address is what this machine's resolver said just now.
pub struct UpstreamLayer<'a> {
    /// The name the workspace's remotes are written against, which is also the name the
    /// sidecar's `known_hosts` entry is keyed under.
    pub host: &'a str,
    /// The address that name resolved to here, pinned into the sidecar's `/etc/hosts`.
    /// `None` when the upstream was named by address to begin with.
    pub address: Option<&'a str>,
    /// The host key the sidecar verifies against, narrowed to `host`.
    pub known_hosts: &'a Path,
}

pub fn plan(assets: &Assets, input: PlanInput<'_>) -> Plan {
    let mut files = vec![assets.compose_file("compose.yml")];
    if input.gateway {
        files.push(assets.compose_file("compose.locked.yml"));
    }
    // After the locked layer, which is what declares `caged` for it to join, and before
    // the generated one, which stays last.
    if input.git_gateway {
        files.push(assets.compose_file("compose.gitgateway.yml"));
    }
    if input.headless {
        files.push(assets.compose_file("compose.headless.yml"));
    }

    let ovr = match override_yaml(&input) {
        None => None,
        Some(text) => {
            let path = write_override(&text);
            files.push(path.clone());
            Some(Override { path })
        }
    };

    Plan {
        files,
        _override: ovr,
    }
}

/// The service-level lines of the generated override, or empty when none are needed.
///
/// Pure: `mem_limit` has already been reduced to `None` by the caller when the host
/// cannot enforce it, so nothing here probes the machine it runs on.
pub fn override_body(input: &PlanInput<'_>) -> Vec<String> {
    let mut body = Vec::new();

    if !input.mounts.is_empty() || input.ro_workspace || input.gitconfig.is_some() {
        body.push("    volumes:".to_string());
        if input.ro_workspace {
            body.push(format!(
                "      - {}:/workspace:ro{}",
                input.workspace.display(),
                input.selinux
            ));
        }
        for m in input.mounts {
            body.push(m.volume_line(input.selinux));
        }
        // Read-only: the container needs an identity to commit with, not the ability to
        // rewrite the host's git configuration.
        if let Some(gc) = input.gitconfig {
            body.push(format!(
                "      - {}:/home/node/.gitconfig:ro{}",
                gc.display(),
                input.selinux
            ));
        }
    }

    if let Some(limit) = input.mem_limit {
        body.push(format!("    mem_limit: {limit}"));
        body.push(format!("    memswap_limit: {limit}"));
    }

    body
}

/// The service-level lines the sidecar needs for an upstream its image predates.
///
/// Empty for every run that does not name one, which keeps the generated layer out of the
/// `--github` path entirely -- a run whose sidecar is the one the image was built for
/// generates nothing about it.
pub fn git_gateway_body(input: &PlanInput<'_>) -> Vec<String> {
    let Some(up) = &input.git_upstream else {
        return Vec::new();
    };
    let mut body = Vec::new();

    // The host resolved the name; the sidecar is told the answer. Without this an mDNS name
    // reaches a container that has no mDNS responder to ask and no unicast server that is
    // authoritative, and the push fails naming the network rather than the resolver.
    if let Some(addr) = up.address {
        body.push("    extra_hosts:".to_string());
        body.push(format!("      - \"{}:{addr}\"", up.host));
    }

    // Read-only, like every other credential-shaped mount the sidecar takes: the gate does
    // not get to edit the list of keys it is checking the far side against.
    body.push("    volumes:".to_string());
    body.push(format!(
        "      - {}:{UPSTREAM_KNOWN_HOSTS}:ro{}",
        up.known_hosts.display(),
        input.selinux
    ));

    body
}

/// The complete generated compose file, as text.
pub fn override_yaml(input: &PlanInput<'_>) -> Option<String> {
    let services = [
        ("claude-auth-workspace", override_body(input)),
        (crate::gitgateway::SERVICE, git_gateway_body(input)),
    ];
    if services.iter().all(|(_, body)| body.is_empty()) {
        return None;
    }
    let mut text = String::from("services:\n");
    for (name, body) in &services {
        if body.is_empty() {
            continue;
        }
        text.push_str(&format!("  {name}:\n"));
        for line in body {
            text.push_str(line);
            text.push('\n');
        }
    }
    Some(text)
}

/// The memory cap to emit, or `None` with a warning when the host cannot enforce it.
///
/// Rootless podman errors out rather than ignoring `mem_limit` when the memory
/// controller has not been delegated, so an unenforceable limit has to be dropped rather
/// than passed along.
pub fn enforceable_mem_limit(requested: Option<&str>) -> Option<&str> {
    let limit = requested?;
    if cgroup_limits_available() {
        return Some(limit);
    }
    eprintln!("WARNING: host cannot enforce rootless memory limits (needs cgroups v2 with a");
    eprintln!("         delegated memory controller) -- running without one");
    None
}

fn write_override(text: &str) -> PathBuf {
    let dir = std::env::temp_dir();
    // No tempfile crate for one path: pid plus a nanosecond counter is unique enough for
    // a file this process creates, opens and deletes itself.
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let path = dir.join(format!(
        "claude-container-override.{}.{stamp}.yml",
        std::process::id()
    ));
    if let Err(e) = fs::write(&path, text) {
        fail(format!("could not write {}: {e}", path.display()));
    }
    path
}
