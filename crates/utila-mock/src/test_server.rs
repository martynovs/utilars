//! In-process Rust `TestServer` harness supporting both loopback (`127.0.0.1:0`) and
//! network-less Unix domain sockets (`start_unix()`).

use std::ops::Deref;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context as _, Result};
use tokio::task::JoinHandle;
use utilars::{SignerSource, UtilaClient};
use uuid::Uuid;

use crate::api::build_router;
use crate::auth::AuthConfig;
use crate::config::{Clock, RuntimeConfig, SystemClock, DEFAULT_JWT_AUDIENCE};
use crate::db::Store;
use crate::engine::Engine;
use crate::faults::FaultRegistry;
use crate::webhooks::WebhookDispatcher;

const TEST_RSA_PEM: &str = include_str!("../../utilars/tests/test_key.pem");
const TEST_SERVICE_ACCOUNT: &str = "test@mock.utilaserviceaccount.io";

/// Builder for customizing [`TestServer`] before starting.
pub struct TestServerBuilder {
    db_url: String,
    config: RuntimeConfig,
    auth: AuthConfig,
    clock: Arc<dyn Clock>,
    webhook_key_pem: Option<String>,
}

impl Default for TestServerBuilder {
    fn default() -> Self {
        Self {
            db_url: "sqlite::memory:".into(),
            config: RuntimeConfig::default(),
            auth: AuthConfig {
                strict: false,
                public_key_pem: None,
                jwt_audience: DEFAULT_JWT_AUDIENCE.into(),
                jwt_subject: None,
            },
            clock: Arc::new(SystemClock),
            webhook_key_pem: Some(TEST_RSA_PEM.into()),
        }
    }
}

impl TestServerBuilder {
    pub fn db_url(mut self, url: impl Into<String>) -> Self {
        self.db_url = url.into();
        self
    }

    pub fn config(mut self, config: RuntimeConfig) -> Self {
        self.config = config;
        self
    }

    pub fn auth(mut self, auth: AuthConfig) -> Self {
        self.auth = auth;
        self
    }

    pub fn webhook_key_pem(mut self, pem: impl Into<String>) -> Self {
        self.webhook_key_pem = Some(pem.into());
        self
    }

    pub fn clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    /// Start on an ephemeral loopback TCP port (`127.0.0.1:0`).
    pub async fn start(self) -> Result<TestServer> {
        let engine = self.build_engine().await?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let base_url = format!("http://{}", listener.local_addr()?);
        let client = build_test_client(&base_url, None)?;
        let router = build_router(engine.clone());
        let task = tokio::spawn(async move {
            drop(axum::serve(listener, router).await);
        });

        Ok(TestServer {
            engine,
            client,
            base_url,
            socket_path: None,
            task,
        })
    }

    /// Start on a temporary Unix domain socket (zero TCP ports; works in `--network=none` sandboxes).
    #[cfg(unix)]
    pub async fn start_unix(self) -> Result<TestServer> {
        let engine = self.build_engine().await?;
        let short_id = Uuid::new_v4().simple().to_string();
        let short_id = short_id.get(..12).unwrap_or(&short_id);
        let socket_path = std::env::temp_dir().join(format!("um-{short_id}.sock"));
        drop(std::fs::remove_file(&socket_path));

        let listener = tokio::net::UnixListener::bind(&socket_path)
            .with_context(|| format!("bind unix socket {}", socket_path.display()))?;
        let base_url = "http://localhost".to_string();
        let http = utilars::reqwest::Client::builder()
            .unix_socket(socket_path.as_path())
            .build()?;
        let client = build_test_client(&base_url, Some(http))?;
        let router = build_router(engine.clone());
        let task = tokio::spawn(async move {
            drop(axum::serve(listener, router).await);
        });

        Ok(TestServer {
            engine,
            client,
            base_url,
            socket_path: Some(socket_path),
            task,
        })
    }

    async fn build_engine(self) -> Result<Engine> {
        let store = Store::connect(&self.db_url).await?;
        let webhooks = WebhookDispatcher::new(self.webhook_key_pem.as_deref())?;
        Ok(Engine::builder(store, webhooks)
            .config(self.config)
            .clock(self.clock)
            .auth(self.auth)
            .build_persisted()
            .await)
    }
}

/// Running in-process `utila-mock` server for Rust tests. Shuts down and cleans up on `Drop`.
pub struct TestServer {
    engine: Engine,
    client: UtilaClient,
    base_url: String,
    socket_path: Option<PathBuf>,
    task: JoinHandle<()>,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
        if let Some(path) = &self.socket_path {
            drop(std::fs::remove_file(path));
        }
    }
}

fn build_test_client(
    base_url: &str,
    http: Option<utilars::reqwest::Client>,
) -> Result<UtilaClient> {
    let signer = SignerSource::local_pem(TEST_RSA_PEM.as_bytes()).context("test signer")?;
    let mut b = UtilaClient::builder()
        .credential(TEST_SERVICE_ACCOUNT, signer)
        .base_url(base_url);
    if let Some(client) = http {
        b = b.http_client(client);
    }
    b.build().context("build test UtilaClient")
}

impl TestServer {
    pub fn builder() -> TestServerBuilder {
        TestServerBuilder::default()
    }

    /// Start with default `sqlite::memory:` + `auto` mode on `127.0.0.1:0`.
    pub async fn start() -> Result<Self> {
        Self::builder().start().await
    }

    /// Start with default `sqlite::memory:` + `auto` mode on a temporary Unix domain socket.
    #[cfg(unix)]
    pub async fn start_unix() -> Result<Self> {
        Self::builder().start_unix().await
    }

    /// Pre-wired [`UtilaClient`] targeting this test server.
    pub const fn client(&self) -> &UtilaClient {
        &self.client
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Temporary Unix domain socket path when started with [`TestServer::start_unix`].
    pub fn socket_path(&self) -> Option<&std::path::Path> {
        self.socket_path.as_deref()
    }

    pub const fn engine(&self) -> &Engine {
        &self.engine
    }
}

impl Deref for TestServer {
    type Target = Engine;

    fn deref(&self) -> &Self::Target {
        &self.engine
    }
}

impl AsRef<Engine> for TestServer {
    fn as_ref(&self) -> &Engine {
        &self.engine
    }
}

impl AsRef<UtilaClient> for TestServer {
    fn as_ref(&self) -> &UtilaClient {
        &self.client
    }
}

impl AsRef<Store> for TestServer {
    fn as_ref(&self) -> &Store {
        &self.engine.store
    }
}

impl AsRef<FaultRegistry> for TestServer {
    fn as_ref(&self) -> &FaultRegistry {
        &self.engine.faults
    }
}

impl AsRef<WebhookDispatcher> for TestServer {
    fn as_ref(&self) -> &WebhookDispatcher {
        &self.engine.webhooks
    }
}
