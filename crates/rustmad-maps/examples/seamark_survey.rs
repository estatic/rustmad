//! Spike: count sea objects in a PBF.
//! `cargo run --release -p rustmad-maps --example seamark_survey -- <pbf>`
use std::collections::{BTreeSet, HashMap};

fn main() {
    let path = std::env::args().nth(1).expect("give a PBF path");
    let mut types: HashMap<(String, &'static str), u64> = HashMap::new();
    let mut extra: HashMap<&'static str, u64> = HashMap::new();
    let mut lights: HashMap<BTreeSet<String>, u64> = HashMap::new();
    let mut note = |tags: Vec<(String, String)>, what: &'static str| {
        let get = |k: &str| tags.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str());
        if let Some(t) = get("seamark:type") {
            *types.entry((t.to_string(), what)).or_default() += 1;
        }
        if what == "way" && get("natural") == Some("coastline") {
            *extra.entry("coastline ways").or_default() += 1;
        }
        if get("leisure") == Some("marina") {
            *extra
                .entry(if what == "way" {
                    "marina ways"
                } else {
                    "marina nodes"
                })
                .or_default() += 1;
        }
        if matches!(get("natural"), Some("reef" | "shoal")) {
            *extra.entry("reef/shoal").or_default() += 1;
        }
        let keys: BTreeSet<String> = tags
            .iter()
            .filter_map(|(k, _)| k.strip_prefix("seamark:light:").map(str::to_string))
            .collect();
        if !keys.is_empty() {
            *lights.entry(keys).or_default() += 1;
        }
    };
    let r = osmpbf::ElementReader::from_path(&path).expect("open the PBF");
    r.for_each(|e| match e {
        osmpbf::Element::Node(n) => note(own(n.tags()), "node"),
        osmpbf::Element::DenseNode(n) => note(own(n.tags()), "node"),
        osmpbf::Element::Way(w) => note(own(w.tags()), "way"),
        osmpbf::Element::Relation(r) => note(own(r.tags()), "relation"),
    })
    .expect("read the PBF");
    let mut t: Vec<_> = types.into_iter().collect();
    t.sort_by_key(|a| std::cmp::Reverse(a.1));
    println!("== seamark:type (type, element, count)");
    for ((ty, what), n) in t {
        println!("{ty}\t{what}\t{n}");
    }
    println!("== other");
    let mut e: Vec<_> = extra.into_iter().collect();
    e.sort();
    for (k, n) in e {
        println!("{k}\t{n}");
    }
    println!("== seamark:light:* key sets (top 30)");
    let mut l: Vec<_> = lights.into_iter().collect();
    l.sort_by_key(|a| std::cmp::Reverse(a.1));
    for (keys, n) in l.into_iter().take(30) {
        println!("{n}\t{}", keys.into_iter().collect::<Vec<_>>().join(","));
    }
}

fn own<'a>(tags: impl Iterator<Item = (&'a str, &'a str)>) -> Vec<(String, String)> {
    tags.map(|(k, v)| (k.to_string(), v.to_string())).collect()
}
