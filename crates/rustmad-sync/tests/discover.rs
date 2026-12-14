mod common;
use rustmad_sync::discover;
use std::net::Ipv4Addr;
use std::time::Duration;

/// A web server on the LAN that is not rustmad.
async fn other_server() -> String {
    let app = axum::Router::new().route(
        "/.well-known/rustmad",
        axum::routing::get(|| async { axum::Json(serde_json::json!({"app": "printer"})) }),
    );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    format!("http://{a}")
}

#[tokio::test]
async fn scan_finds_mock_node_and_skips_non_rustmad() {
    let node = common::serve("home").await;
    let other = other_server().await;
    // A closed port: nothing listens there.
    let closed = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", l.local_addr().unwrap())
    };
    let urls = vec![other, closed, node.base.clone(), node.base.clone()];
    let found = discover::scan(&urls, Duration::from_secs(1)).await;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["url"], node.base.as_str());
    assert_eq!(found[0]["name"], "home");
    assert_eq!(found[0]["sync"], rustmad_sync::SYNC_PROTOCOL);
    assert!(found[0]["version"].is_string());
    assert!(found[0].get("app").is_none());
}

#[test]
fn own_address_skipped() {
    let own = [Ipv4Addr::new(192, 0, 2, 7)];
    let c = discover::candidates(&own);
    assert_eq!(c.len(), 253);
    assert!(!c.contains(&Ipv4Addr::new(192, 0, 2, 7)));
    assert!(c.contains(&Ipv4Addr::new(192, 0, 2, 1)));
    assert!(c.contains(&Ipv4Addr::new(192, 0, 2, 254)));
    assert!(!c.contains(&Ipv4Addr::new(192, 0, 2, 0)));
    assert!(!c.contains(&Ipv4Addr::new(192, 0, 2, 255)));
}

#[test]
fn two_own_addresses_in_one_net_scan_it_once() {
    let own = [Ipv4Addr::new(192, 0, 2, 7), Ipv4Addr::new(192, 0, 2, 8)];
    let c = discover::candidates(&own);
    assert_eq!(c.len(), 252);
}

#[test]
fn ifconfig_virtual_interfaces_skipped() {
    let out = "em0: flags=8863<UP,BROADCAST,RUNNING> mtu 1500\n\tinet 192.0.2.7 netmask 0xffffff00 broadcast 192.0.2.255\n\
lo0: flags=8049<UP,LOOPBACK,RUNNING> mtu 16384\n\tinet 127.0.0.1 netmask 0xff000000\n\
bridge1: flags=8843<UP,BROADCAST,RUNNING> mtu 1500\n\tinet 10.77.0.1 netmask 0xffffff00\n\
wlan0: flags=8802<BROADCAST,SIMPLEX,MULTICAST> mtu 1500\n\tinet 198.51.100.4 netmask 0xffffff00\n\
epair0a: flags=8863<UP,BROADCAST,RUNNING> mtu 1500\n\tinet 10.77.0.20 netmask 0xffffff00\n";
    assert_eq!(discover::own_ipv4(out), vec![Ipv4Addr::new(192, 0, 2, 7)]);
}

#[test]
fn dns_sd_browse_and_address_lines() {
    let browse = "Browsing for _rustmad._tcp\nTimestamp     A/R    Flags  if Domain               Service Type         Instance Name\n\
10:00:00.000  Add        3   2 local.               _rustmad._tcp.       home\n\
10:00:00.001  Add        2   2 local.               _rustmad._tcp.       my node\n\
10:00:01.000  Rmv        0   2 local.               _rustmad._tcp.       gone\n";
    assert_eq!(
        discover::browse_names(browse),
        vec!["home".to_string(), "my node".to_string()]
    );
    let addr = "Timestamp     A/R Flags if Hostname                  Address                                      TTL\n\
10:00:00.000  Add     2  2 home.local.                 192.0.2.9                                    120\n";
    assert_eq!(
        discover::address_of(addr),
        Some(Ipv4Addr::new(192, 0, 2, 9))
    );
}
