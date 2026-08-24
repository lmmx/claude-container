//! Proof that podman gives a genuinely isolated internal network.
//!
//! This runs before anything else is worth trusting. The whole design rests on
//! `internal: true` meaning what it says: if a container on such a network can reach
//! 1.1.1.1, then the allowlist, the gateway and the egress log are all decoration on top
//! of an open route. Rather than assume the flag works, create a throwaway network and
//! try to leave it.

use std::process::{Command, Stdio};

const NET: &str = "caged-probe";
const IMG: &str = "alpine:3.20";

/// Runs the checks and returns the process exit code.
pub fn run() -> u8 {
    let mut failed = false;

    remove_network();
    if !create_network() {
        eprintln!("ERROR: could not create the probe network");
        return 1;
    }

    println!("=== network config ===");
    for line in inspect_network().lines() {
        if line.to_lowercase().contains("internal") {
            println!("{}", line.trim_end());
        }
    }

    println!("\n=== route table inside the network ===");
    print!("{}", in_network(&["ip", "route"]).0);

    println!("\n=== raw TCP to 1.1.1.1:443 (expect blocked) ===");
    if in_network(&["sh", "-c", "nc -w 4 -z 1.1.1.1 443"]).1 {
        println!("FAIL: internal network has a route out");
        failed = true;
    } else {
        println!("ok: no route out");
    }

    println!("\n=== external DNS (expect blocked) ===");
    if in_network(&["sh", "-c", "nslookup -timeout=4 example.com 1.1.1.1"]).1 {
        println!("FAIL: internal network can reach an external resolver");
        failed = true;
    } else {
        println!("ok: no external resolution");
    }

    remove_network();

    println!();
    if failed {
        println!("STOP - fix the network first.");
        println!("Fallback: podman network create --internal caged");
        println!("then mark it external in compose.locked.yml");
        1
    } else {
        println!("PASS - internal: true is honoured. Proceed.");
        0
    }
}

fn remove_network() {
    let _ = Command::new("podman")
        .args(["network", "rm", "-f", NET])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn create_network() -> bool {
    Command::new("podman")
        .args(["network", "create", "--internal", NET])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn inspect_network() -> String {
    Command::new("podman")
        .args(["network", "inspect", NET])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// Run a command in a throwaway container on the probe network.
///
/// Returns its combined output and whether it succeeded -- for these probes, success
/// means the isolation leaked.
fn in_network(cmd: &[&str]) -> (String, bool) {
    let out = Command::new("podman")
        .args(["run", "--rm", "--network", NET, IMG])
        .args(cmd)
        .output();
    match out {
        Ok(o) => {
            let mut s = String::from_utf8_lossy(&o.stdout).into_owned();
            s.push_str(&String::from_utf8_lossy(&o.stderr));
            (s, o.status.success())
        }
        Err(e) => (format!("could not run podman: {e}\n"), false),
    }
}
