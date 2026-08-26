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
//!
//! A log is silent for reasons that are not the client, though, and an empty tally on its
//! own cannot tell them apart: a squid that exited while parsing its configuration writes
//! a `FATAL:` diagnostic to the same stream and no access lines at all, and a command
//! that died before its first request writes nothing either way. The verdict is therefore
//! taken over the log *and* the run's `Outcome` -- the gateway's state at report time and
//! how the command finished -- so that the accusation against the client is only made
//! when the client is the remaining explanation.

use std::collections::BTreeMap;
use std::time::Duration;

/// One host, as the proxy saw it.
#[derive(Debug, PartialEq, Eq)]
pub struct HostTally {
    pub host: String,
    pub allowed: u32,
    pub denied: u32,
}

/// How the probed command finished.
///
/// `Deadline` and `NotRun` are separate because they qualify an empty log differently: a
/// command that occupied the whole deadline had time to make a request and did not, while
/// one that never started had no opportunity to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunEnd {
    /// The command exited on its own with this status.
    Exited(i32),
    /// The deadline stopped the command.
    Deadline,
    /// The command could not be started or could not be waited for.
    NotRun,
}

/// Everything outside the log that the verdict depends on.
pub struct Outcome {
    /// Whether the proxy container was still running when the log was read.
    pub gateway_running: bool,
    /// How the probed command finished.
    pub end: RunEnd,
    /// How long the command ran before it exited or was stopped.
    pub elapsed: Duration,
    /// Whether the requests were the probe's own rather than a client's.
    pub self_test: bool,
}

/// The hosts `--self-test` asks for.
///
/// Both are permitted by the permissive configuration a probe mounts, so a harness that
/// works yields `ALL REQUESTS PERMITTED` naming exactly these two and nothing else. One
/// is the host every session needs and the other is a host no session needs, which is
/// what makes the pair a control rather than a single reachability check.
pub const SELF_TEST_HOSTS: [&str; 2] = ["api.anthropic.com", "example.com"];

/// The argv `--self-test` runs in place of Claude Code.
///
/// curl is used rather than Claude Code because the point of the mode is to take the
/// client out of the question: curl reads `HTTPS_PROXY`, so a silent log under
/// `--self-test` is the harness and never the client.
pub fn self_test_argv() -> Vec<String> {
    let script = SELF_TEST_HOSTS
        .iter()
        .map(|h| {
            format!(
                "curl -sS -o /dev/null -w '%{{http_code}} {h}\\n' --max-time 15 https://{h}/ \
                 || echo 'no response from {h}'"
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    vec!["-c".to_string(), script]
}

/// What the proxy recorded during the probe.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The proxy was not running when the log was read; the log is its own diagnostic.
    GatewayDown(String),
    /// Nothing reached the proxy.
    NoTraffic,
    /// Traffic reached the proxy and at least one request was refused.
    Denied(Vec<HostTally>),
    /// Everything the client asked for was permitted.
    AllAllowed(Vec<HostTally>),
}

/// The host a squid target field names, or `None` when it names none.
///
/// Squid logs `host:port` for CONNECT and an absolute URL for everything else, so one
/// expression cannot serve both: `rsplit_once(':')` over `http://example.com/` splits at
/// the scheme and tallies the request under the host `http`. The scheme goes first, then
/// the authority, then the port, in that order -- removing the port first would strike
/// the scheme's colon.
///
/// `-` is what squid logs for a target it could not parse and `error:...` for a response
/// it generated itself; neither is a host, and entering them in the tally invents a
/// destination the client never named.
pub fn target_host(target: &str) -> Option<&str> {
    if target == "-" || target.starts_with("error:") {
        return None;
    }
    let authority = match target.split_once("://") {
        Some((_scheme, rest)) => rest.split('/').next().unwrap_or(""),
        None => target,
    };
    let host = authority
        .rsplit_once(':')
        .map(|(h, _)| h)
        .unwrap_or(authority);
    (!host.is_empty()).then_some(host)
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
        let Some(host) = target_host(f[6]) else {
            continue;
        };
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

/// A gateway that is not running outranks the tally: an access log is not what a dead
/// squid leaves behind, so counting hosts in it answers a question nobody asked.
pub fn verdict(log: &str, outcome: &Outcome) -> Verdict {
    if !outcome.gateway_running {
        return Verdict::GatewayDown(log.to_string());
    }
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
pub fn report(log: &str, outcome: &Outcome) -> String {
    let mut s = String::new();
    s.push_str("\n=== probe: what the gateway saw ===\n\n");

    let v = verdict(log, outcome);
    match &v {
        Verdict::GatewayDown(l) if l.trim().is_empty() => {
            s.push_str("  the proxy container is not running, and its log came back empty\n");
        }
        Verdict::GatewayDown(l) => {
            s.push_str("  the proxy container is not running; its output, verbatim:\n\n");
            for line in l.lines() {
                s.push_str(&format!("  | {line}\n"));
            }
        }
        Verdict::NoTraffic => s.push_str("  no requests reached the proxy at all\n"),
        Verdict::Denied(t) | Verdict::AllAllowed(t) => {
            s.push_str(&format!(
                "  {:<40} {:>8} {:>8}\n",
                "HOST", "ALLOWED", "DENIED"
            ));
            for h in t {
                s.push_str(&format!(
                    "  {:<40} {:>8} {:>8}\n",
                    h.host, h.allowed, h.denied
                ));
            }
        }
    }

    s.push_str("\n  verdict: ");
    match &v {
        Verdict::GatewayDown(l) => {
            s.push_str("GATEWAY DID NOT START\n");
            s.push_str(
                "  The proxy exited rather than serving, so the run had no way out and the\n\
                 \x20 client is not implicated. The files it was given are the allowlist and\n\
                 \x20 the generated --allow fragment.\n",
            );
            if l.trim().is_empty() {
                // Claiming the cause is stated above when nothing is above would repeat
                // the defect this verdict exists to fix, one level down.
                s.push_str(
                    "  `podman logs` returned nothing for the exited proxy, so squid's own\n\
                     \x20 message is not quoted here. Read it by parsing the allowlist with the\n\
                     \x20 proxy image directly:\n\
                     \x20     podman run --rm -v ~/.config/claude-container/squid.conf:\\\n\
                     \x20       /etc/squid/squid.conf:ro localhost/claude-container_proxy \\\n\
                     \x20       squid -k parse -f /etc/squid/squid.conf\n",
                );
            } else {
                s.push_str(
                    "  Squid names the cause above: a `FATAL:` line is a configuration it\n\
                     \x20 refused to load.\n",
                );
            }
        }
        Verdict::NoTraffic => {
            s.push_str("NO PROXY TRAFFIC\n");
            match outcome.end {
                // Only where the client would otherwise be accused: a self-test that
                // exited non-zero is explained by that exit, not by the proxy path.
                RunEnd::Exited(0) | RunEnd::Deadline if outcome.self_test => s.push_str(
                    "  The self-test's own curl requests never reached the proxy, so the fault\n\
                     \x20 is in the harness or the gateway and no client is implicated: check\n\
                     \x20 HTTPS_PROXY in the workspace service, the caged network, and the\n\
                     \x20 proxy's log. A --probe of a real command cannot be read until this\n\
                     \x20 verdict is ALL REQUESTS PERMITTED.\n",
                ),
                RunEnd::Exited(0) | RunEnd::Deadline => s.push_str(
                    "  The client never used the gateway. Egress was permissive, so this is\n\
                     \x20 not an allowlist problem and no --allow group will fix it. Likely a\n\
                     \x20 client that ignores HTTPS_PROXY, or a transport the proxy cannot\n\
                     \x20 carry (raw TCP, or an inbound connection the internal network forbids).\n",
                ),
                RunEnd::Exited(code) => s.push_str(&format!(
                    "  The command exited {code} after {:.1}s without reaching the proxy, so\n\
                     \x20 its own failure accounts for the silence and the client is not\n\
                     \x20 implicated. Read the command's output above before the allowlist.\n",
                    outcome.elapsed.as_secs_f64()
                )),
                RunEnd::NotRun => s.push_str(
                    "  The command never started, so nothing could have reached the proxy and\n\
                     \x20 the client is not implicated. The error printed above is the cause.\n",
                ),
            }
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

    /// A gateway that served the run, and a command that used its whole deadline: the
    /// conditions under which the log is the only thing left to explain.
    fn served() -> Outcome {
        Outcome {
            gateway_running: true,
            end: RunEnd::Deadline,
            elapsed: Duration::from_secs(60),
            self_test: false,
        }
    }

    #[test]
    fn an_empty_log_is_no_traffic() {
        assert_eq!(verdict("", &served()), Verdict::NoTraffic);
        assert!(report("", &served()).contains("NO PROXY TRAFFIC"));
    }

    #[test]
    fn squid_startup_chatter_is_not_mistaken_for_traffic() {
        let noise = "2026/08/24 08:00:00| Starting Squid Cache version 6.9\n\
                     2026/08/24 08:00:00| Accepting HTTP Socket connections at conn1";
        assert_eq!(verdict(noise, &served()), Verdict::NoTraffic);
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
        let r = report(DENIED, &served());
        assert!(r.contains("SOME REQUESTS WERE DENIED"), "{r}");
        assert!(r.contains("pastebin.com"), "{r}");
    }

    #[test]
    fn mixed_traffic_reports_denied_over_allowed() {
        let log = format!("{ALLOWED}\n{DENIED}\n{ALLOWED}");
        match verdict(&log, &served()) {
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
        let r = report(ALLOWED, &served());
        assert!(r.contains("ALL REQUESTS PERMITTED"), "{r}");
        assert!(r.contains("not the network boundary"), "{r}");
    }

    // ---- targets that are not `host:port` ----

    #[test]
    fn an_absolute_url_is_tallied_under_its_host() {
        assert_eq!(target_host("http://example.com/"), Some("example.com"));
        assert_eq!(
            target_host("http://example.com/a/b?c=d"),
            Some("example.com")
        );
    }

    #[test]
    fn an_absolute_url_with_a_port_keeps_the_host_and_drops_the_port() {
        assert_eq!(
            target_host("http://example.com:8080/x"),
            Some("example.com")
        );
    }

    #[test]
    fn a_connect_target_is_split_at_its_port() {
        assert_eq!(
            target_host("api.anthropic.com:443"),
            Some("api.anthropic.com")
        );
    }

    #[test]
    fn a_target_that_names_no_host_is_excluded() {
        assert_eq!(target_host("-"), None);
        assert_eq!(target_host("error:invalid-request"), None);
        assert_eq!(target_host(""), None);
        assert_eq!(target_host("http:///path"), None);
    }

    #[test]
    fn a_denied_get_is_tallied_under_the_host_and_not_the_scheme() {
        let get = "1755000002.000 1 172.20.0.3 TCP_DENIED/403 4000 GET http://example.com/ - HIER_NONE/- text/html";
        let t = tally(get);
        assert_eq!(
            t,
            vec![HostTally {
                host: "example.com".into(),
                allowed: 0,
                denied: 1
            }]
        );
    }

    #[test]
    fn an_unparsed_target_does_not_enter_the_tally() {
        let none = "1755000003.000 1 172.20.0.3 NONE_NONE/400 0 NONE - - HIER_NONE/- -";
        assert!(tally(none).is_empty());
    }

    // ---- the gateway's own state ----

    #[test]
    fn a_dead_gateway_is_reported_as_such_and_not_as_a_client_fault() {
        let fatal = "FATAL: Bungled /etc/squid/conf.d/allow.conf line 3: acl cc_github\n\
                     Squid Cache (Version 6.9): Terminated abnormally.";
        let outcome = Outcome {
            gateway_running: false,
            end: RunEnd::Exited(1),
            elapsed: Duration::from_millis(400),
            self_test: false,
        };
        assert_eq!(
            verdict(fatal, &outcome),
            Verdict::GatewayDown(fatal.to_string())
        );

        let r = report(fatal, &outcome);
        assert!(r.contains("GATEWAY DID NOT START"), "{r}");
        assert!(r.contains("Bungled /etc/squid/conf.d/allow.conf"), "{r}");
        assert!(!r.contains("NO PROXY TRAFFIC"), "{r}");
    }

    #[test]
    fn a_dead_gateway_with_no_log_says_so_rather_than_pointing_at_nothing() {
        let r = report(
            "",
            &Outcome {
                gateway_running: false,
                end: RunEnd::Exited(1),
                elapsed: Duration::from_millis(400),
                self_test: true,
            },
        );
        assert!(r.contains("GATEWAY DID NOT START"), "{r}");
        assert!(r.contains("log came back empty"), "{r}");
        assert!(r.contains("squid -k parse"), "{r}");
        // The claim is only true when there is something above to read.
        assert!(!r.contains("Squid names the cause above"), "{r}");
    }

    #[test]
    fn a_dead_gateway_outranks_the_traffic_it_served_before_dying() {
        let outcome = Outcome {
            gateway_running: false,
            end: RunEnd::Exited(0),
            elapsed: Duration::from_secs(3),
            self_test: false,
        };
        assert!(matches!(
            verdict(ALLOWED, &outcome),
            Verdict::GatewayDown(_)
        ));
    }

    // ---- the run's own outcome ----

    #[test]
    fn a_failed_run_is_not_accused_of_ignoring_the_proxy() {
        let r = report(
            "",
            &Outcome {
                gateway_running: true,
                end: RunEnd::Exited(127),
                elapsed: Duration::from_millis(900),
                self_test: false,
            },
        );
        assert!(r.contains("NO PROXY TRAFFIC"), "{r}");
        assert!(r.contains("exited 127 after 0.9s"), "{r}");
        assert!(!r.contains("ignores HTTPS_PROXY"), "{r}");
    }

    #[test]
    fn a_command_that_never_started_is_not_accused_either() {
        let r = report(
            "",
            &Outcome {
                gateway_running: true,
                end: RunEnd::NotRun,
                elapsed: Duration::ZERO,
                self_test: false,
            },
        );
        assert!(r.contains("never started"), "{r}");
        assert!(!r.contains("ignores HTTPS_PROXY"), "{r}");
    }

    // ---- the positive control ----

    #[test]
    fn a_silent_self_test_implicates_the_harness_and_not_a_client() {
        let r = report(
            "",
            &Outcome {
                gateway_running: true,
                end: RunEnd::Exited(0),
                elapsed: Duration::from_secs(2),
                self_test: true,
            },
        );
        assert!(r.contains("NO PROXY TRAFFIC"), "{r}");
        assert!(r.contains("harness or the gateway"), "{r}");
        assert!(!r.contains("ignores HTTPS_PROXY"), "{r}");
    }

    #[test]
    fn the_self_test_asks_for_both_hosts_through_the_proxy() {
        let argv = self_test_argv();
        assert_eq!(argv[0], "-c");
        for h in SELF_TEST_HOSTS {
            assert!(argv[1].contains(&format!("https://{h}/")), "{}", argv[1]);
        }
        assert!(argv[1].starts_with("curl "), "{}", argv[1]);
    }

    #[test]
    fn a_clean_exit_with_no_traffic_still_implicates_the_client() {
        let r = report(
            "",
            &Outcome {
                gateway_running: true,
                end: RunEnd::Exited(0),
                elapsed: Duration::from_secs(4),
                self_test: false,
            },
        );
        assert!(r.contains("ignores HTTPS_PROXY"), "{r}");
    }
}
