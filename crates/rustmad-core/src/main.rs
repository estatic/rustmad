use rustmad_core::cli::Command;
use rustmad_core::config::Config;
use rustmad_core::embed::Embedder;
use rustmad_core::http::{router, AppState};
use rustmad_core::ingest::IngestOptions;
use rustmad_core::jobs::IngestService;
use rustmad_core::library::LibraryService;
use rustmad_core::search::SearchService;
use rustmad_core::services::targets_from_config;
use rustmad_core::wiki::{WikiProxy, WikiReader};
use std::process::ExitCode;
use std::sync::Arc;

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let path = match rustmad_core::cli::parse(&args) {
        Ok(Command::Serve(path)) => path,
        Ok(Command::RebuildIndex { collection, config }) => {
            return rebuild_index(collection.as_deref(), &config).await
        }
        Ok(Command::GeoIndex { config }) => return geo_index(&config),
        Ok(Command::MigrateIndex {
            direction,
            collection,
            switch,
            config,
        }) => return migrate_index(direction, collection.as_deref(), switch, &config).await,
        Ok(Command::CheckIndex {
            collection,
            nprobe,
            config,
        }) => return check_index(collection.as_deref(), &nprobe, &config).await,
        Err(e) => {
            eprintln!("rustmad-core: {e}");
            return ExitCode::FAILURE;
        }
    };

    let cfg = match Config::load(&path) {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!("rustmad-core: {err}");
            return ExitCode::FAILURE;
        }
    };

    // Токен для API/MCP: из конфига, иначе автогенерация в файл рядом с конфигом.
    let token_file = path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .join("api.token");
    let api_token =
        match rustmad_core::token::ensure_api_token(cfg.api_token.as_deref(), &token_file) {
            Ok(t) => t,
            Err(err) => {
                eprintln!(
                    "rustmad-core: cannot prepare api token at {}: {err}",
                    token_file.display()
                );
                return ExitCode::FAILURE;
            }
        };

    // Токен операций — отдельный файл `ops.token`: токен API лежит в конфиге ZeroClaw.
    let ops_file = token_file.with_file_name("ops.token");
    let ops_token = match rustmad_core::token::ensure_api_token(cfg.ops_token.as_deref(), &ops_file)
    {
        Ok(t) => t,
        Err(err) => {
            eprintln!(
                "rustmad-core: cannot prepare ops token at {}: {err}",
                ops_file.display()
            );
            return ExitCode::FAILURE;
        }
    };

    // Токен агента для `/mcp/ops` — третий файл: агент предлагает, человек подтверждает.
    let agent_file = token_file.with_file_name("agent-ops.token");
    let agent_ops_token =
        match rustmad_core::token::ensure_api_token(cfg.agent_ops_token.as_deref(), &agent_file) {
            Ok(t) => t,
            Err(err) => {
                eprintln!(
                    "rustmad-core: cannot prepare agent ops token at {}: {err}",
                    agent_file.display()
                );
                return ExitCode::FAILURE;
            }
        };
    if agent_ops_token == ops_token || agent_ops_token == api_token {
        eprintln!("rustmad-core: agent_ops_token must differ from ops_token and api_token");
        return ExitCode::FAILURE;
    }
    // The sync component's token: config, else `sync-ops.token` next to it (the installer
    // writes the file); none — `/ops/sync/*` is off.
    let sync_file = token_file.with_file_name("sync-ops.token");
    let sync_ops_token =
        match rustmad_core::token::optional_token(cfg.sync_ops_token.as_deref(), &sync_file) {
            Ok(t) => t,
            Err(err) => {
                eprintln!(
                    "rustmad-core: cannot read sync ops token at {}: {err}",
                    sync_file.display()
                );
                return ExitCode::FAILURE;
            }
        };
    if let Some(t) = &sync_ops_token {
        if t.len() < 32 || [&ops_token, &api_token, &agent_ops_token].contains(&t) {
            eprintln!(
                "rustmad-core: sync_ops_token needs at least 32 characters and must differ from the other tokens"
            );
            return ExitCode::FAILURE;
        }
    }

    // Один `Store` для поиска и индексации: у дискового индекса один писатель.
    let store = match rustmad_core::store::store_from_config(&cfg) {
        Ok(s) => Arc::new(s),
        Err(e) => {
            eprintln!("rustmad-core: index {}: {e}", cfg.index.dir.display());
            return ExitCode::FAILURE;
        }
    };
    let search = SearchService::new(
        store.clone(),
        Embedder::new(&cfg.provider, &cfg.embed_model),
    );
    let ingest = IngestService::new(
        store,
        Arc::new(Embedder::new(&cfg.provider, &cfg.embed_model)),
        cfg.library_dir.clone(),
        IngestOptions {
            dim: cfg.embed_dim,
            ..IngestOptions::default()
        },
    )
    .with_transcribe(cfg.transcribe.clone());
    // One live chat provider for the translator, the curator and web summaries.
    let llm = rustmad_core::llm::Llm::new(
        cfg.llm
            .as_ref()
            .map(|l| l.active.as_str())
            .unwrap_or("default"),
        cfg.chat_provider(),
    );
    let translator = Arc::new(rustmad_core::translate::Translator::from_llm(
        llm.clone(),
        cfg.translations_dir.clone(),
    ));
    let ingest = ingest.with_translator(translator.clone());
    let mut state = AppState::new(Arc::new(search))
        .with_llm(llm.clone())
        .with_ingest(Arc::new(ingest))
        .with_api_token(Some(api_token.clone()))
        .with_ops_token(Some(ops_token))
        .with_open_ops(cfg.ui.open_ops)
        .with_agent_ops_token(Some(agent_ops_token))
        .with_sync_ops_token(sync_ops_token)
        .with_embed_dim(cfg.embed_dim)
        .with_allowed_hosts(cfg.allowed_hosts.clone())
        .with_services(targets_from_config(&cfg))
        .with_config_path(path.clone())
        .with_lang(cfg.ui.lang)
        .with_index_dir(cfg.index.dir.clone())
        .with_geo(Arc::new(rustmad_core::geoindex::SharedGeo::new(
            cfg.index.dir.clone(),
        )));
    if !cfg.wiki_url.is_empty() {
        state = state
            .with_wiki(Arc::new(WikiProxy::new(&cfg.wiki_url)))
            .with_wiki_reader(Arc::new(WikiReader::new(&cfg.wiki_url)))
            .with_curator(Arc::new(rustmad_core::curate::Curator::from_llm(
                llm.clone(),
                &cfg.wiki_url,
                cfg.curate_manifest.clone(),
            )));
    }
    let files =
        rustmad_core::files::FileStore::new(cfg.library_dir.clone(), cfg.files_manifest.clone())
            .with_max_bytes(cfg.upload_max_bytes);
    match files.sweep_partial_uploads() {
        Ok(n) if n > 0 => eprintln!("rustmad-core: removed {n} unfinished upload(s)"),
        Ok(_) => {}
        Err(e) => eprintln!("rustmad-core: sweep uploads: {e}"),
    }
    // Временные файлы расшифровки после сбоя службы; моложе часа — может идти другой экземпляр.
    let n = rustmad_core::transcribe::sweep_temp(
        &std::env::temp_dir(),
        std::time::Duration::from_secs(3600),
    );
    if n > 0 {
        eprintln!("rustmad-core: removed {n} stale transcription temp file(s)");
    }
    match files.reset_indexing() {
        Ok(n) if n > 0 => eprintln!("rustmad-core: {n} file(s) were indexing at stop; back to new"),
        Ok(_) => {}
        Err(e) => eprintln!("rustmad-core: files manifest: {e}"),
    }
    let files = Arc::new(files);
    state = state.with_files(files.clone());
    // The download queue client: from the bus when components and MQTT are set up.
    let mut zim_fetch = None;
    if rustmad_core::web::enabled(&cfg.web) {
        state = state.with_web(Arc::new(rustmad_core::web::Web::from_llm(
            cfg.web.clone(),
            llm.clone(),
            rustmad_core::web::fetch::Net::Public,
        )));
    }
    // Компоненты: реестр всегда (меню из кэша), шина MQTT — если задан `[mqtt]`.
    // Неверный `components.toml` не останавливает ядро: компонентов нет, запись в журнал.
    match rustmad_core::components::registry::Registry::load(
        &cfg.components_file,
        &cfg.components_cache,
    ) {
        Ok(registry) => {
            let components = Arc::new(rustmad_core::components::bus::Components::new(registry));
            // Манифесты из кэша: инструменты MCP — сразу, не дожидаясь MQTT.
            components.spawn_refresh_all();
            if let Some(mqtt) = cfg.mqtt.clone() {
                zim_fetch = Some(components.fetch());
                {
                    let st = state.clone();
                    rustmad_core::components::bus::spawn_bus_with_lang(
                        components.clone(),
                        mqtt,
                        Arc::new(move || st.lang()),
                        std::time::Duration::from_secs(10),
                    )
                };
            }
            state = state.with_components(components);
        }
        Err(err) => eprintln!("rustmad-core: components disabled: {err}"),
    }
    {
        let fetch = zim_fetch.unwrap_or_else(|| {
            rustmad_component::fetch::FetchClient::offline(
                rustmad_core::components::bus::FETCH_REQUESTER,
            )
        });
        let dir = cfg.zim_state_dir();
        let downloads = rustmad_core::zim_download::Downloads::new(dir.clone(), fetch);
        downloads.spawn_watch(files.clone());
        let sources = rustmad_core::zim_sources::Sources::new(
            dir,
            rustmad_core::zim_sources::COLLECTIONS,
            &cfg.zim.kiwix_catalog_url,
        );
        state = state.with_zim(Arc::new(rustmad_core::zim_api::Zim::new(
            sources, downloads,
        )));
    }
    state = state.with_translator(translator);
    if !cfg.kiwix_url.is_empty() {
        state = state.with_library(Arc::new(LibraryService::new(&cfg.kiwix_url)));
    }
    if !cfg.zeroclaw_url.is_empty() {
        state = state.with_chat(Arc::new(rustmad_core::chat::ChatClient::new(
            &cfg.zeroclaw_url,
            cfg.zeroclaw_token.clone(),
            &cfg.zeroclaw_agent,
        )));
        state = state.with_ops_chat(Arc::new(rustmad_core::chat::ChatClient::new(
            &cfg.zeroclaw_url,
            cfg.zeroclaw_token.clone(),
            &cfg.zeroclaw_ops_agent,
        )));
        state = state.with_nav_chat(Arc::new(rustmad_core::chat::ChatClient::new(
            &cfg.zeroclaw_url,
            cfg.zeroclaw_token.clone(),
            &cfg.zeroclaw_nav_agent,
        )));
        state = state.with_review_chat(Arc::new(rustmad_core::chat::ChatClient::new(
            &cfg.zeroclaw_url,
            cfg.zeroclaw_token.clone(),
            &cfg.zeroclaw_review_agent,
        )));
        if let Some(path) = &cfg.mesh.token_file {
            match rustmad_core::mesh::load_token(path) {
                Some(token) => {
                    let client = |agent: &str| {
                        Arc::new(rustmad_core::chat::ChatClient::new(
                            &cfg.zeroclaw_url,
                            cfg.zeroclaw_token.clone(),
                            agent,
                        ))
                    };
                    state = state.with_mesh(Arc::new(rustmad_core::mesh::MeshApi::new(
                        token,
                        client(&cfg.mesh.zeroclaw_mesh_agent),
                        client(&cfg.mesh.zeroclaw_mesh_public_agent),
                        std::time::Duration::from_secs(cfg.mesh.ask_timeout_secs),
                    )));
                }
                None => eprintln!(
                    "rustmad-core: mesh disabled: no token (>= 32 chars) in {}",
                    path.display()
                ),
            }
        }
    }
    state = state.with_ui(cfg.ui.themes_dir.clone(), cfg.ui.theme.clone());
    // Очередь автоиндексирования (v3 G.3): шаг раз в 10 с, флаг читается из конфига.
    let queue_state = state.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(rustmad_core::autoindex::TICK).await;
            rustmad_core::autoindex::tick(&queue_state).await;
        }
    });
    let app = router(state);

    let listener = match tokio::net::TcpListener::bind(&cfg.listen).await {
        Ok(l) => l,
        Err(err) => {
            eprintln!("rustmad-core: cannot listen on {}: {err}", cfg.listen);
            return ExitCode::FAILURE;
        }
    };
    println!(
        "rustmad-core: listening on {} (index={}, provider={}, embed_model={}, api=token, ui=public, token_file={})",
        cfg.listen,
        match cfg.index.backend {
            rustmad_core::config::Backend::Qdrant => format!("qdrant {}", cfg.qdrant_url),
            rustmad_core::config::Backend::Disk => format!("disk {}", cfg.index.dir.display()),
        },
        cfg.provider.base_url,
        cfg.embed_model,
        token_file.display()
    );
    if let Err(err) = axum::serve(listener, app).await {
        eprintln!("rustmad-core: server error: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// `rebuild-index`: обучение центров заново для коллекций дискового индекса.
/// `geo-index`: coordinates of all library articles into `<index dir>/geo/`.
fn geo_index(config: &std::path::Path) -> ExitCode {
    let cfg = match Config::load(config) {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!("rustmad-core: {err}");
            return ExitCode::FAILURE;
        }
    };
    let started = std::time::Instant::now();
    let last = std::cell::Cell::new(usize::MAX);
    let progress = |i: usize, n: usize| {
        let pct = (i * 100).checked_div(n).unwrap_or(100);
        if pct != last.replace(pct) {
            let eta = rustmad_core::jobs::eta_secs(0, i, n, started.elapsed().as_secs())
                .map(|s| format!(", ETA {}m{:02}s", s / 60, s % 60))
                .unwrap_or_default();
            eprintln!("geo-index: {i}/{n} articles, {pct}%{eta}");
        }
    };
    match rustmad_core::geoindex::build_library(&cfg.library_dir, &cfg.index.dir, &progress) {
        Ok(n) => {
            eprintln!("geo-index: {n} articles with coordinates");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("geo-index: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn rebuild_index(only: Option<&str>, config: &std::path::Path) -> ExitCode {
    let cfg = match Config::load(config) {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!("rustmad-core: {err}");
            return ExitCode::FAILURE;
        }
    };
    let idx = match rustmad_core::index::DiskIndex::open(cfg.index.dir.clone(), cfg.index.nprobe) {
        Ok(idx) => idx,
        Err(e) => {
            eprintln!("rustmad-core: index {}: {e}", cfg.index.dir.display());
            return ExitCode::FAILURE;
        }
    };
    let names = match only {
        Some(n) => vec![n.to_string()],
        None => match idx.list_collections() {
            Ok(n) => n,
            Err(e) => {
                eprintln!("rustmad-core: {e}");
                return ExitCode::FAILURE;
            }
        },
    };
    for name in names {
        println!("rebuild-index: {name}…");
        if let Err(e) = idx.rebuild(&name).await {
            eprintln!("rustmad-core: rebuild {name}: {e}");
            return ExitCode::FAILURE;
        }
        println!("rebuild-index: {name} done");
    }
    ExitCode::SUCCESS
}

/// `migrate-index --from-qdrant`: перенос коллекций из Qdrant и проверка качества.
/// Выход 0 — все коллекции прошли порог; 1 — нет или ошибка.
async fn migrate_index(
    direction: rustmad_core::cli::Direction,
    only: Option<&str>,
    switch: bool,
    config: &std::path::Path,
) -> ExitCode {
    use rustmad_core::index::migrate::{run_migrate, MigrateOptions};
    let mut out = std::io::stdout();
    match run_migrate(
        config,
        direction,
        only,
        switch,
        &MigrateOptions::default(),
        &mut out,
    )
    .await
    {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("rustmad-core: migrate-index: {e} (повторный запуск продолжит с места сбоя)");
            ExitCode::FAILURE
        }
    }
}

/// `check-index`: recall@10 of the disk index at several `nprobe` values (read only).
async fn check_index(only: Option<&str>, nprobe: &[usize], config: &std::path::Path) -> ExitCode {
    use rustmad_core::index::migrate::{check, check_queries};
    let cfg = match Config::load(config) {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!("rustmad-core: {err}");
            return ExitCode::FAILURE;
        }
    };
    let idx = match rustmad_core::index::DiskIndex::open(cfg.index.dir.clone(), cfg.index.nprobe) {
        Ok(idx) => idx,
        Err(e) => {
            eprintln!("rustmad-core: index {}: {e}", cfg.index.dir.display());
            return ExitCode::FAILURE;
        }
    };
    let names = match only {
        Some(n) => vec![n.to_string()],
        None => match idx.list_collections() {
            Ok(n) => n,
            Err(e) => {
                eprintln!("rustmad-core: check-index: {e}");
                return ExitCode::FAILURE;
            }
        },
    };
    let embedder = Embedder::new(&cfg.provider, &cfg.embed_model);
    let mut out = std::io::stdout();
    for name in names {
        if let Err(e) = check(&idx, &embedder, &check_queries(), &name, nprobe, &mut out).await {
            eprintln!("rustmad-core: check-index: {e}");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}
