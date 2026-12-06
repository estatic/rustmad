//! Extract sea data from PBFs into `<out>/sea`:
//! `cargo run --release -p rustmad-maps --example sea_extract -- <out dir> <pbf>...`
fn main() {
    let mut a = std::env::args().skip(1);
    let out = std::path::PathBuf::from(a.next().expect("give an out dir"));
    let paths: Vec<std::path::PathBuf> = a.map(Into::into).collect();
    let t = std::time::Instant::now();
    let (o, c) = rustmad_maps::pbf::read_sea(&paths, &|_| {}).expect("read");
    println!(
        "objects {} coast segments {} in {:.1?}",
        o.len(),
        c.len(),
        t.elapsed()
    );
    rustmad_maps::sea::store::save(&out, &o, &c).expect("save");
    let d = rustmad_maps::sea::store::load(&out).expect("load");
    for h in d.find("vrboska", None, 3) {
        println!("{:?} {:?} {} {}", h.kind, h.name, h.lat, h.lon);
    }
    // Split harbour → Šolta: open sea, then land on Šolta.
    println!("crossing {:?}", d.crossing([16.44, 43.50], [16.30, 43.38]));
}
