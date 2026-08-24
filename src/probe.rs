//! `--probe`: find out what a run actually reaches, without reading a log by hand.
//!
//! The question "why did this not work" has three answers that look identical from the
//! terminal, and the proxy's log separates them. A run that was denied names the host it
//! wanted. A run that was allowed and still failed was never a network problem. A run
//! that produced *no proxy traffic at all* was not using the proxy, and no allowlist edit
//! will ever fix it -- that last case is the one worth building a tool to notice, because
//! it is invisible from inside the container and easy to misread as a firewall.
//!
//! So the probe forces permissive egress, runs the thing under a deadline, and reports
//! which of the three happened.

use std::collections::BTreeMap;

/// One host, as the proxy saw it.
#[derive(Debug, PartialEq, Eq)]
pub struct HostTally {
    pub host: String,
    pub allowed: u32,
    pub denied: u32,
}

/// What the proxy recorded during the probe.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Nothing reached the proxy. The client is not using it.
    NoTraffic,
    /// Traffic reached the proxy and some of it was refused.
    Denied(Vec<HostTally>),
    /// Everything the client asked for was permitted.
    AllAllowed(Vec<HostTally>),
}

/// Parse a squid native access log into a per-host tally.
///
/// Native format puts the result code in field 4 (`TCP_TUNNEL/200`, `TCP_DENIED/403`) and
/// the target in field 7 (`example.com:443`). Anything that does not look like an access
/// line -- squid's own startup chatter shares the stream -- is ignored rather than
/// guessed at.
pub fn tally(log: &str) -> Vec<HostTally> {
    let mut by_host: BTreeMap<String, (u32, u32)> = BTreeMap::new();

    for line in log.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 7 {
            continue;
        }
        // Field 0 is a unix timestamp with milliseconds; use it to recognise access lines.
        if f[0].parse::<f64>().is_err() {
            continue;
        }
        let status = f[3];
        let Some((_, code)) = status.split_once('/') else {
            continue;
        };
        let host = f[6].rsplit_once(':').map(|(h, _)| h).unwrap_or(f[6]);
        if host.is_empty() {
            continue;
        }
        let entry = by_host.entry(host.to_string()).or_insert((0, 0));
        // Squid answers a refused CONNECT with 403.
        if code == "403" || status.contains("DENIED") {
            entry.1 += 1;
        } else {
            entry.0 += 1;
        }
    }

    by_host
        .into_iter()
        .map(|(host, (allowed, denied))| HostTally {
            host,
            allowed,
            denied,
        })
        .collect()
}

pub fn verdict(log: &str) -> Verdict {
    let t = tally(log);
    if t.is_empty() {
        return Verdict::NoTraffic;
    }
    if t.iter().any(|h| h.denied > 0) {
        Verdict::Denied(t)
    } else {
        Verdict::AllAllowed(t)
    }
}

/// The digest printed after a probe run.
pub fn report(log: &str) -> String {
    let mut s = String::new();
    s.push_str("\n=== probe: what the gateway saw ===\n\n");

    let v = verdict(log);
    let rows = match &v {
        Verdict::NoTraffic => &[][..],
        Verdict::Denied(t) | Verdict::AllAllowed(t) => t,
    };

    if rows.is_empty() {
        s.push_str("  no requests reached the proxy at all\n");
    } else {
        s.push_str(&format!(
            "  {:<40} {:>8} {:>8}\n",
            "HOST", "ALLOWED", "DENIED"
        ));
        for h in rows {
            s.push_str(&format!(
                "  {:<40} {:>8} {:>8}\n",
                h.host, h.allowed, h.denied
            ));
        }
    }

    s.push_str("\n  verdict: ");
    match &v {
        Verdict::NoTraffic => {
            s.push_str("NO PROXY TRAFFIC\n");
            s.push_str(
                "  The client never used the gateway. Egress was permissive, so this is\n\
                 \x20 not an allowlist problem and no --allow group will fix it. Likely a\n\
                 \x20 client that ignores HTTPS_PROXY, or a transport the proxy cannot\n\
                 \x20 carry (raw TCP, or an inbound connection the internal network forbids).\n",
            );
        }
        Verdict::Denied(t) => {
            s.push_str("SOME REQUESTS WERE DENIED\n");
            let hosts: Vec<&str> = t
                .iter()
                .filter(|h| h.denied > 0)
                .map(|h| h.host.as_str())
                .collect();
            s.push_str(&format!("  Refused: {}\n", hosts.join(", ")));
            s.push_str(
                "  Egress was permissive, so these were refused by the proxy's own rules\n\
                 \x20 (a non-443 port, or a non-CONNECT request), not by the allowlist.\n",
            );
        }
        Verdict::AllAllowed(t) => {
            s.push_str("ALL REQUESTS PERMITTED\n");
            s.push_str(&format!(
                "  {} host(s) reached with everything allowed. If the command still\n\
                 \x20 failed, the cause is not the network boundary.\n",
                t.len()
            ));
            s.push_str("  To run this restricted, opt these hosts in with --allow.\n");
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALLOWED: &str = "1755000000.000 120 172.20.0.3 TCP_TUNNEL/200 5000 CONNECT api.anthropic.com:443 - HIER_DIRECT/1.2.3.4 -";
    const DENIED: &str = "1755000001.000 0 172.20.0.3 TCP_DENIED/403 4000 CONNECT pastebin.com:443 - HIER_NONE/- text/html";

    #[test]
    fn an_empty_log_is_no_traffic() {
        assert_eq!(verdict(""), Verdict::NoTraffic);
        assert!(report("").contains("NO PROXY TRAFFIC"));
    }

    #[test]
    fn squid_startup_chatter_is_not_mistaken_for_traffic() {
        let noise = "2026/08/24 08:00:00| Starting Squid Cache version 6.9\n\
                     2026/08/24 08:00:00| Accepting HTTP Socket connections at conn1";
        assert_eq!(verdict(noise), Verdict::NoTraffic);
    }

    #[test]
    fn a_tunnel_counts_as_allowed_and_the_port_is_stripped() {
        let t = tally(ALLOWED);
        assert_eq!(
            t,
            vec![HostTally {
                host: "api.anthropic.com".into(),
                allowed: 1,
                denied: 0
            }]
        );
    }

    #[test]
    fn a_denied_request_is_counted_and_named() {
        let r = report(DENIED);
        assert!(r.contains("SOME REQUESTS WERE DENIED"), "{r}");
        assert!(r.contains("pastebin.com"), "{r}");
    }

    #[test]
    fn mixed_traffic_reports_denied_over_allowed() {
        let log = format!("{ALLOWED}\n{DENIED}\n{ALLOWED}");
        match verdict(&log) {
            Verdict::Denied(t) => {
                assert_eq!(t.len(), 2);
                let api = t.iter().find(|h| h.host == "api.anthropic.com").unwrap();
                assert_eq!(api.allowed, 2);
                assert_eq!(api.denied, 0);
            }
            other => panic!("expected Denied, got {other:?}"),
        }
    }

    #[test]
    fn all_allowed_says_the_network_is_not_the_cause() {
        let r = report(ALLOWED);
        assert!(r.contains("ALL REQUESTS PERMITTED"), "{r}");
        assert!(r.contains("not the network boundary"), "{r}");
    }
}
