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
    /// `migrate-index --from-qdrant [--collection NAME] [CONFIG]`.
    MigrateIndex {
        collection: Option<String>,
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
        Some("migrate-index") => {
            let rest = &args[1..];
            if !rest.iter().any(|a| a == "--from-qdrant") {
                return Err("migrate-index needs --from-qdrant".into());
            }
            let rest: Vec<String> = rest
                .iter()
                .filter(|a| *a != "--from-qdrant")
                .cloned()
                .collect();
            let (collection, config) = sub_args(&rest)?;
            Ok(Command::MigrateIndex { collection, config })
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
