//! The maps part of a sync run. Region files (tiles and road data) the peer holds and
//! this node lacks are copied into the maps folder; the maps component then adds them to
//! its selection and builds the graph and the sea data here, without network
//! (`POST /api/sync/adopt`). Regions this node holds stay as they are.

use crate::receive::{fetch_item, peer_items};
use crate::sign::Conn;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

/// The own maps component, reached with `maps_token`.
#[derive(Clone)]
pub struct Maps {
    client: reqwest::Client,
    url: String,
    token: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct MapsReport {
    pub regions_copied: Vec<String>,
    /// Regions not copied: this node routes (or has sea data) and the peer has no road
    /// data for them.
    pub regions_without_road_data: Vec<String>,
    /// Why nothing was copied (another zoom, a job running).
    pub skipped: Option<String>,
}

impl Maps {
    pub fn new(client: reqwest::Client, url: &str, token: &str) -> Maps {
        Maps {
            client,
            url: url.trim_end_matches('/').to_string(),
            token: token.to_string(),
        }
    }

    pub fn req(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.client
            .request(method, format!("{}{path}", self.url))
            .bearer_auth(&self.token)
    }

    pub async fn regions(&self) -> Result<Value, String> {
        let r = self
            .req(reqwest::Method::GET, "/api/sync/regions")
            .send()
            .await
            .map_err(|e| format!("maps: {e}"))?;
        if !r.status().is_success() {
            return Err(format!("maps: HTTP {}", r.status()));
        }
        r.json().await.map_err(|e| format!("maps: {e}"))
    }

    async fn adopt(&self, body: &Value) -> Result<(), String> {
        let r = self
            .req(reqwest::Method::POST, "/api/sync/adopt")
            .json(body)
            .send()
            .await
            .map_err(|e| format!("maps: {e}"))?;
        if r.status().is_success() {
            Ok(())
        } else {
            let code = r.status();
            let text = r.text().await.unwrap_or_default();
            Err(format!(
                "maps: adopt: HTTP {code}: {}",
                text.chars().take(200).collect::<String>()
            ))
        }
    }
}

struct Region {
    tiles: String,
    pbf: Option<String>,
}

fn region_map(v: &Value) -> BTreeMap<String, Region> {
    v["regions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            Some((
                r["id"].as_str()?.to_string(),
                Region {
                    tiles: r["tiles"].as_str()?.to_string(),
                    pbf: r["pbf"].as_str().map(str::to_string),
                },
            ))
        })
        .collect()
}

async fn peer_regions(peer: &Conn) -> Result<Value, String> {
    let r = peer
        .req(reqwest::Method::GET, "/sync/maps/regions", b"")
        .send()
        .await
        .map_err(|e| format!("peer: {e}"))?;
    if !r.status().is_success() {
        return Err(format!("peer: HTTP {} for the map regions", r.status()));
    }
    r.json().await.map_err(|e| format!("peer: {e}"))
}

/// `dir`: the own maps folder. `rate_mbps`: 0 — no limit.
pub async fn sync(
    peer: &Conn,
    maps: &Maps,
    dir: &Path,
    rate_mbps: u64,
) -> Result<MapsReport, String> {
    let mut rep = MapsReport::default();
    let theirs = peer_regions(peer).await?;
    let ours = maps.regions().await?;
    if theirs["running"] == true || ours["running"] == true {
        rep.skipped = Some("a map download or build is busy; maps wait for the next run".into());
        return Ok(rep);
    }
    let (t, o) = (region_map(&theirs), region_map(&ours));
    let new: Vec<(&String, &Region)> = t.iter().filter(|(id, _)| !o.contains_key(*id)).collect();
    if new.is_empty() {
        return Ok(rep);
    }
    if !o.is_empty() && theirs["max_zoom"] != ours["max_zoom"] {
        rep.skipped = Some(format!(
            "maps differ in zoom: the peer has {}, this node {}",
            theirs["max_zoom"], ours["max_zoom"]
        ));
        return Ok(rep);
    }
    let need_pbf_here = ours["routing"] == true || ours["sea"] == true;
    let mut take = Vec::new();
    for (id, r) in new {
        if need_pbf_here && r.pbf.is_none() {
            rep.regions_without_road_data.push(id.clone());
        } else {
            take.push((id, r));
        }
    }
    if take.is_empty() {
        return Ok(rep);
    }
    let items: BTreeMap<String, crate::manifest::Item> = peer_items(peer, "maps")
        .await?
        .into_iter()
        .map(|i| (i.id.clone(), i))
        .collect();
    // A new node without network has no region catalog: the peer's one names the regions.
    if !dir.join("catalog.json").exists() {
        if let Some(it) = items.get("catalog.json") {
            fetch_item(peer, it, dir, rate_mbps)
                .await
                .map_err(|e| format!("maps: catalog.json: {e}"))?;
        }
    }
    for (id, r) in &take {
        for f in std::iter::once(&r.tiles).chain(r.pbf.as_ref()) {
            let it = items
                .get(f)
                .ok_or_else(|| format!("peer: {f} of region {id} is not in its file list"))?;
            fetch_item(peer, it, dir, rate_mbps)
                .await
                .map_err(|e| format!("maps: {f}: {e}"))?;
        }
    }
    // Road data for every region kept and copied: routing and sea can follow the peer.
    let all_pbf = o.values().all(|r| r.pbf.is_some()) && take.iter().all(|(_, r)| r.pbf.is_some());
    let ids: Vec<String> = take.iter().map(|(id, _)| (*id).clone()).collect();
    maps.adopt(&json!({
        "regions": ids,
        "max_zoom": theirs["max_zoom"],
        "routing": all_pbf && theirs["routing"] == true,
        "sea": all_pbf && theirs["sea"] == true,
    }))
    .await?;
    rep.regions_copied = ids;
    Ok(rep)
}
