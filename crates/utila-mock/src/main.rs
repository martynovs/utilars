//! CLI entrypoint for `utila-mock`.

use std::sync::Arc;

use anyhow::{Context as _, Result};
use clap::Parser as _;
use utila_mock::api::build_router;
use utila_mock::api::control::{apply_seed, SeedRequest};
use utila_mock::auth::AuthConfig;
use utila_mock::config::{Cli, Clock, SystemClock};
use utila_mock::db::Store;
use utila_mock::engine::Engine;
use utila_mock::telemetry;
use utila_mock::webhooks::{CreateWebhookRequest, WebhookDispatcher};

#[cfg(feature = "musl")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let _telemetry = telemetry::init(cli.log_format, cli.otlp_endpoint.as_deref())?;

    let store = Store::connect(&cli.db).await?;
    let webhooks = WebhookDispatcher::new(cli.webhook_key_pem.as_deref())?;
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let auth = AuthConfig {
        strict: cli.strict_auth,
        public_key_pem: cli.public_key_pem.clone(),
        jwt_audience: cli.jwt_audience.clone(),
        jwt_subject: cli.jwt_subject.clone(),
    };
    let engine = Engine::builder(store, webhooks)
        .config(cli.runtime_config())
        .clock(clock)
        .auth(auth)
        .build_persisted()
        .await;

    let mut startup_seed: Option<SeedRequest> = if let Some(seed_path) = &cli.seed {
        let raw = std::fs::read_to_string(seed_path)
            .with_context(|| format!("read seed file {}", seed_path.display()))?;
        let req: SeedRequest = if seed_path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        {
            serde_json::from_str(&raw).context("parse JSON seed file")?
        } else {
            serde_yaml::from_str(&raw).context("parse YAML seed file")?
        };
        Some(req)
    } else {
        None
    };

    if let Some(url) = &cli.webhook_url {
        let req = startup_seed.get_or_insert_with(SeedRequest::default);
        req.webhooks.push(CreateWebhookRequest {
            url: url.clone(),
            vault_id: None,
            event_types: None,
            enabled: true,
        });
    }

    if let Some(req) = startup_seed {
        engine.set_startup_seed(req.clone());
        let _ = apply_seed(&engine, &req)
            .await
            .map_err(|e| anyhow::anyhow!("apply startup seed: {}", e.message))?;
    }

    let addr = format!("{}:{}", cli.host, cli.port);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .with_context(|| format!("bind {addr}"))?;
    let bound = listener.local_addr()?;

    tracing::info!(
        address = %bound,
        db = ?engine.store.backend(),
        mode = ?cli.mode,
        strict_auth = cli.strict_auth,
        "utila-mock listening"
    );
    println!("utila-mock listening on http://{bound}");
    println!("Webhook public key:\n{}", engine.webhooks.public_key_pem());

    let router = build_router(engine);
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        drop(tokio::signal::ctrl_c().await);
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            let _ = sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
    tracing::info!("utila-mock shutting down");
}
