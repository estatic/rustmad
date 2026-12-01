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
    /// `migrate-index --from-qdrant [--collection NAME] [CONFIG]`.
    MigrateIndex {
        collection: Option<String>,
        config: PathBuf,
    },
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
        Some(path) => Ok(Command::Serve(PathBuf::from(path))),
        None => Ok(Command::Serve(PathBuf::from(DEFAULT_CONFIG))),
    }
}
