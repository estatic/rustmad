//! Разбор аргументов: подкоманда первым аргументом, иначе путь конфига.

use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Запуск службы с конфигом.
    Serve(PathBuf),
    /// `rebuild-index [--collection NAME] [CONFIG]`.
    RebuildIndex {
        collection: Option<String>,
        config: PathBuf,
    },
    /// `geo-index [CONFIG]`: coordinates of library articles.
    GeoIndex { config: PathBuf },
    /// `migrate-index --from-qdrant|--to-qdrant [--collection NAME] [--switch] [CONFIG]`.
    MigrateIndex {
        direction: Direction,
        collection: Option<String>,
        /// After all collections pass the gate: write `[index] backend` into the config.
        switch: bool,
        config: PathBuf,
    },
    /// `check-index [--collection NAME] [--nprobe 16,32,...] [CONFIG]`.
    CheckIndex {
        collection: Option<String>,
        nprobe: Vec<usize>,
        config: PathBuf,
    },
}

const DEFAULT_NPROBE: [usize; 5] = [16, 32, 64, 128, 256];

/// `16,64` → `[16, 64]`; every value is at least 1.
fn nprobe_list(v: &str) -> Result<Vec<usize>, String> {
    v.split(',')
        .map(|p| match p.trim().parse::<usize>() {
            Ok(n) if n > 0 => Ok(n),
            _ => Err(format!("--nprobe: bad value {p}")),
        })
        .collect()
}

/// Direction of `migrate-index`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    FromQdrant,
    ToQdrant,
}

const DEFAULT_CONFIG: &str = "rustmad.toml";

/// Флаги подкоманды: `--collection NAME` и один путь конфига.
fn sub_args(rest: &[String]) -> Result<(Option<String>, PathBuf), String> {
    let mut collection = None;
    let mut config = None;
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--collection" => {
                let v = it.next().ok_or("--collection needs a name")?;
                collection = Some(v.clone());
            }
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            s if config.is_none() => config = Some(PathBuf::from(s)),
            s => return Err(format!("extra argument {s}")),
        }
    }
    Ok((
        collection,
        config.unwrap_or_else(|| PathBuf::from(DEFAULT_CONFIG)),
    ))
}

/// `args` — без имени программы.
pub fn parse(args: &[String]) -> Result<Command, String> {
    match args.first().map(String::as_str) {
        Some("rebuild-index") => {
            let (collection, config) = sub_args(&args[1..])?;
            Ok(Command::RebuildIndex { collection, config })
        }
        Some("geo-index") => {
            let (collection, config) = sub_args(&args[1..])?;
            if collection.is_some() {
                return Err("geo-index takes no --collection".into());
            }
            Ok(Command::GeoIndex { config })
        }
        Some("migrate-index") => {
            let mut direction = None;
            let mut switch = false;
            let mut rest = Vec::new();
            for a in &args[1..] {
                let d = match a.as_str() {
                    "--from-qdrant" => Direction::FromQdrant,
                    "--to-qdrant" => Direction::ToQdrant,
                    "--switch" => {
                        switch = true;
                        continue;
                    }
                    _ => {
                        rest.push(a.clone());
                        continue;
                    }
                };
                if direction.replace(d).is_some() {
                    return Err("migrate-index: give one of --from-qdrant, --to-qdrant".into());
                }
            }
            let direction = direction.ok_or("migrate-index needs --from-qdrant or --to-qdrant")?;
            let (collection, config) = sub_args(&rest)?;
            Ok(Command::MigrateIndex {
                direction,
                collection,
                switch,
                config,
            })
        }
        Some("check-index") => {
            let mut nprobe = DEFAULT_NPROBE.to_vec();
            let mut rest = Vec::new();
            let mut it = args[1..].iter();
            while let Some(a) = it.next() {
                if a == "--nprobe" {
                    nprobe = nprobe_list(it.next().ok_or("--nprobe needs values")?)?;
                } else {
                    rest.push(a.clone());
                }
            }
            let (collection, config) = sub_args(&rest)?;
            Ok(Command::CheckIndex {
                collection,
                nprobe,
                config,
            })
        }
        Some(path) => Ok(Command::Serve(PathBuf::from(path))),
        None => Ok(Command::Serve(PathBuf::from(DEFAULT_CONFIG))),
    }
}
