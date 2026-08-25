//! Run Claude Code in a rootless Podman container with a default-deny egress boundary.
//!
//! The workspace container sits alone on an internal network that by construction cannot
//! leave the host; a sibling Squid container is attached to both that network and the
//! outside, so it is the only path out. Because the filtering happens in a separate
//! container, nothing Claude Code runs can modify its own network rules.
//!
//! The binary decides which compose layers apply, generates the one layer that cannot be
//! written ahead of time, starts the gateway, runs Claude, and records what the gateway
//! saw. The modules here are public so that the parts worth asserting on -- argument
//! splitting, mount resolution, the generated YAML, the log header -- can be tested
//! without podman.

pub mod allow;
pub mod assets;
pub mod cli;
pub mod compose;
pub mod egress;
pub mod gitgateway;
pub mod host;
pub mod mounts;
pub mod podman;
pub mod precondition;
pub mod probe;
