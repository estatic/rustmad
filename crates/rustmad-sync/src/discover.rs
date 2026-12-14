//! `rustmad-sync discover`: find rustmad nodes on the LAN. mDNS (`dns-sd -B _rustmad._tcp`,
//! when the tool exists) first, then the own /24 of each real interface on port 443. Each
//! candidate is checked like `check` ([`crate::cli::probe`]).

use futures_util::stream::{self, StreamExt};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::net::Ipv4Addr;
use std::time::Duration;

/// Probes at once.
pub const PARALLEL: usize = 64;

/// Virtual interfaces (as `rustmad-uplink.sh`): loopback, bridges, jail epairs, tunnels, pf.
const SKIP: &[&str] = &[
    "lo", "bridge", "epair", "pflog", "pfsync", "tap", "tun", "gif", "gre", "enc", "vlan", "lagg",
    "wg", "ipsec",
];

/// IPv4 addresses of the up, non-virtual interfaces in `ifconfig` output.
pub fn own_ipv4(ifconfig: &str) -> Vec<Ipv4Addr> {
    let mut out = Vec::new();
    let mut use_it = false;
    for line in ifconfig.lines() {
        if !line.starts_with(char::is_whitespace) {
            let name = line.split(':').next().unwrap_or("");
            let flags = line
                .split_once('<')
                .and_then(|(_, r)| r.split_once('>'))
                .map(|(f, _)| f)
                .unwrap_or("");
            use_it =
                flags.split(',').any(|f| f == "UP") && !SKIP.iter().any(|p| name.starts_with(p));
            continue;
        }
        let mut w = line.split_whitespace();
        if use_it && w.next() == Some("inet") {
            if let Some(a) = w.next().and_then(|a| a.parse::<Ipv4Addr>().ok()) {
                out.push(a);
            }
        }
    }
    out
}

/// Every host .1–.254 of the /24 of each own address, without the own addresses.
pub fn candidates(own: &[Ipv4Addr]) -> Vec<Ipv4Addr> {
    let mut nets: Vec<[u8; 3]> = Vec::new();
    for a in own {
        let o = a.octets();
        let n = [o[0], o[1], o[2]];
        if !nets.contains(&n) {
            nets.push(n);
        }
    }
    let mut out = Vec::new();
    for n in nets {
        for h in 1..=254u8 {
            let a = Ipv4Addr::new(n[0], n[1], n[2], h);
            if !own.contains(&a) {
                out.push(a);
            }
        }
    }
    out
}

/// Instance names of the `Add` lines of `dns-sd -B` output.
pub fn browse_names(out: &str) -> Vec<String> {
    let mut v = Vec::new();
    for line in out.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() >= 7 && f[1] == "Add" && f[5].starts_with("_rustmad._tcp") {
            let name = f[6..].join(" ");
            if !v.contains(&name) {
                v.push(name);
            }
        }
    }
    v
}

/// The first IPv4 address of the `Add` lines of `dns-sd -G v4` output.
pub fn address_of(out: &str) -> Option<Ipv4Addr> {
    out.lines().find_map(|line| {
        let f: Vec<&str> = line.split_whitespace().collect();
        (f.len() >= 6 && f[1] == "Add")
            .then(|| f[5].parse().ok())
            .flatten()
    })
}

/// Checks every URL (at most [`PARALLEL`] at once); answers `{"url","name","version","sync"}`
/// of the rustmad nodes with sync, in the order of `urls`, one per URL and per node name.
pub async fn scan(urls: &[String], timeout: Duration) -> Vec<Value> {
    let (c, _) = crate::tls::client(None);
    let mut seen = HashSet::new();
    let unique: Vec<String> = urls
        .iter()
        .filter(|u| seen.insert(u.to_string()))
        .cloned()
        .collect();
    let mut got: Vec<(usize, Value)> = stream::iter(unique.into_iter().enumerate())
        .map(|(i, u)| {
            let c = c.clone();
            async move {
                let v = crate::cli::probe(&c, &u, timeout).await.ok()?;
                Some((
                    i,
                    json!({"url": u, "name": v["name"], "version": v["version"], "sync": v["sync"]}),
                ))
            }
        })
        .buffer_unordered(PARALLEL)
        .filter_map(|x| async { x })
        .collect()
        .await;
    got.sort_by_key(|(i, _)| *i);
    let mut names = HashSet::new();
    got.into_iter()
        .map(|(_, v)| v)
        .filter(|v| names.insert(v["name"].to_string()))
        .collect()
}

/// Output of `cmd args` within `t`; the command is killed then. None: no such tool.
async fn run_for(cmd: &str, args: &[&str], t: Duration) -> Option<String> {
    let mut child = tokio::process::Command::new(cmd)
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let mut buf = Vec::new();
    use tokio::io::AsyncReadExt;
    let _ = tokio::time::timeout(t, out.read_to_end(&mut buf)).await;
    let _ = child.kill().await;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// Addresses announced by mDNS (`_rustmad._tcp`); empty without `dns-sd`.
pub async fn mdns(t: Duration) -> Vec<Ipv4Addr> {
    let Some(b) = run_for("dns-sd", &["-B", "_rustmad._tcp", "local"], t).await else {
        return Vec::new();
    };
    let mut v = Vec::new();
    for name in browse_names(&b) {
        let host = format!("{name}.local");
        let g = run_for("dns-sd", &["-G", "v4", &host], Duration::from_secs(2)).await;
        if let Some(a) = g.as_deref().and_then(address_of) {
            if !v.contains(&a) {
                v.push(a);
            }
        }
    }
    v
}

/// mDNS, then the /24 scan. Own addresses are dropped.
pub async fn find(t: Duration) -> Vec<Value> {
    let ifc = run_for("ifconfig", &[], Duration::from_secs(3))
        .await
        .unwrap_or_default();
    let own = own_ipv4(&ifc);
    let mut addrs: Vec<Ipv4Addr> = mdns(t)
        .await
        .into_iter()
        .filter(|a| !own.contains(a))
        .collect();
    for a in candidates(&own) {
        if !addrs.contains(&a) {
            addrs.push(a);
        }
    }
    let urls: Vec<String> = addrs.iter().map(|a| format!("https://{a}")).collect();
    scan(&urls, Duration::from_secs(1)).await
}
