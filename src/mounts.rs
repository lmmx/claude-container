//! Extra directories, and the two separate things that make one visible.
//!
//! `:ro` / `:rw` is the kernel boundary and is enforced against anything the agent spawns.
//! `--add-dir` is the agent-level permission: Claude Code confines tool access to its
//! working directory, so a mount outside `/workspace` is not reachable by the agent
//! without it. Both are needed, and neither substitutes for the other.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::host::resolve_dir;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Ro,
    Rw,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Ro => "ro",
            Mode::Rw => "rw",
        }
    }
}

#[derive(Debug)]
pub struct Mount {
    pub host: PathBuf,
    pub name: String,
    pub mode: Mode,
}

impl Mount {
    pub fn target(&self) -> String {
        format!("/mnt/{}", self.name)
    }

    /// A compose volume entry, including the SELinux option when one is needed.
    pub fn volume_line(&self, selinux: &str) -> String {
        format!(
            "      - {}:{}:{}{}",
            self.host.display(),
            self.target(),
            self.mode.as_str(),
            selinux
        )
    }

    /// How the mount is described in the egress log header.
    pub fn describe(&self) -> String {
        format!("{}:{}", self.target(), self.mode.as_str())
    }
}

/// Resolve every extra directory, rejecting two that would land on the same target.
///
/// Every extra directory lands at `/mnt/<basename>`, so two arguments with the same
/// basename would silently shadow one another.
pub fn collect(rw: &[PathBuf], ro: &[PathBuf]) -> Result<Vec<Mount>, String> {
    let mut seen: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut out = Vec::new();

    let requested = rw
        .iter()
        .map(|d| (d, Mode::Rw))
        .chain(ro.iter().map(|d| (d, Mode::Ro)));

    for (dir, mode) in requested {
        let abs = resolve_dir(dir)?;
        let name = basename(&abs)?;
        if let Some(first) = seen.get(&name) {
            return Err(format!(
                "two directories share the basename '{name}':\n         {}\n         {}\n       both would mount at /mnt/{name}.",
                first.display(),
                abs.display()
            ));
        }
        seen.insert(name.clone(), abs.clone());
        out.push(Mount {
            host: abs,
            name,
            mode,
        });
    }
    Ok(out)
}

fn basename(p: &Path) -> Result<String, String> {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| format!("cannot mount a filesystem root: {}", p.display()))
}

/// `--add-dir` for each extra mount, in order.
pub fn add_dir_args(mounts: &[Mount]) -> Vec<String> {
    mounts
        .iter()
        .flat_map(|m| ["--add-dir".to_string(), m.target()])
        .collect()
}
