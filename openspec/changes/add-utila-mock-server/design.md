# Design

## Context

See `proposal.md` for motivation and scope. The repository is now a multi-crate Cargo workspace (`crates/utilars`, `crates/utila-mock`, `xtask`), with `crates/utilars` exposing its progenitor-generated OpenAPI wire structs under a hidden `wire` feature (`utilars::wire`) and the `utilars` CLI binary at `src/main.rs`. The `/_test/*` control plane contract is specified in `testapi/*.tsp` (TypeSpec), and the Utila v2 API contract is vendored at `openapi/utila.v2.json`.

Per `AGENTS.md`, all workspace crates must pass `RUSTFLAGS="-D warnings" cargo clippy --workspace --all-targets`, avoid non-mockable clocks in non-test code (`tokio::time::Instant` / injectable clock), and satisfy the CRAP + ≥90% per-function coverage floor (`just gate`).

## Goals / Non-Goals

**Goals:**
- Single `axum` application usable both as an in-process Rust library (`utila_mock::TestServer`) and a standalone CLI binary (`utila-mock`) for non-Rust consumers.
- Zero schema drift between `utilars` and `utila-mock` by serializing/deserializing `utilars::wire::*` structs directly in `/v2/*` handlers.
- One relational storage model across SQLite `:memory:`, file SQLite, and PostgreSQL via `sqlx`.
- Deterministic, race-free tests: injectable clock, deterministic address/tx-hash generator, per-vault isolation via `POST /_test/seed`, and full HTTP + domain fault injection.

**Non-Goals:**
- Upstream proxy or record/replay against live Utila servers.
- Real blockchain RPC/broadcasting or cryptographic MPC signing (only JWT auth verification and RSA-4096 webhook signing use real crypto).
- Emulating deferred Utila v2 endpoints (Gas Stations, Address Book, Wallet Labels, Confidential Tokens, `wallets:deriveContextHash`, `wallets:setLabels`, `evmSubmissions`, and `amlReports`) beyond returning `501 Not Implemented`.

## Decisions

### 1. Storage: `sqlx` with SQLite `:memory:` as the in-memory backend
- **Decision**: Use `sqlx` (`sqlite` + `postgres` features) with a thin `Store` abstraction and two embedded migration sets (`migrations/sqlite`, `migrations/postgres`) sharing identical table/column names. Ephemeral mode uses `sqlite::memory:` with `max_connections(1)` so all queries share the same in-memory database.
- **Alternative considered**: Hand-rolled `RwLock<HashMap<...>>` in-memory store alongside SQLite/Postgres. Rejected because maintaining filtering, cursor pagination, and transactional balance reservations across 3 distinct engines triples bug surface.
- **Alternative considered**: SeaORM. Rejected because `sqlx` keeps queries explicit, lightweight, and avoids heavy macro boilerplate.

### 2. Wire types: Reuse `utilars::wire` directly
- **Decision**: `crates/utila-mock` depends on `utilars = { path = "../utilars", features = ["wire"] }` and constructs/parses `V2Vault`, `V2Wallet`, `V2Transaction`, etc. directly.
- **Alternative considered**: Separate `utila-wire` crate or hand-written JSON structs. Rejected because `progenitor` emits client + types together in `generated.rs`; a hidden `wire` feature reuses them with zero duplicate codegen and guarantees compile-time drift detection on every `cargo xtask pull && cargo xtask gen`.

### 3. AIP-160 filter parsing: Evaluate `aip-160` crate, compile AST to SQL predicates
- **Decision**: Evaluate the `aip-160` crate on crates.io to parse `filter` strings into a typed AST, then translate the AST through a per-resource field/function allowlist into parameterized SQL `WHERE` clauses (with regex matching handled either via SQLite/Postgres regex or post-filter for `regex(displayName, ...)`). If `aip-160` does not accept Utila's multi-arg function syntax (`state(A,B)`), implement a small recursive-descent parser (~250 lines) producing the same AST and structured `400 INVALID_ARGUMENT` errors with byte offset + reason.
- **Alternative considered**: Ad-hoc string splitting. Rejected because Utila filters combine `AND`/`OR`/`NOT`/`-`, parentheses, and variadic function calls.

### 4. Fault injection architecture: Unified `FaultRegistry` evaluated at 3 hook points
- **Decision**: Store active `FaultRule`s in the database/registry and evaluate `FaultMatch` + decrement `remaining` atomically at three hook points:
  1. **HTTP middleware (`tower` layer on `/v2/*`)**: `http` (status/code/message/delay) and `auth_reject` (`401`).
  2. **Transaction engine**: `tx_outcome` (force terminal failure state) and `tx_stall` (hold at intermediate state).
  3. **Webhook dispatcher**: `webhook_drop`, `webhook_delay`, `webhook_duplicate`, `webhook_bad_signature`.
- **Alternative considered**: Separate endpoints per fault type. Rejected because a single `POST /_test/faults` with a `@discriminated("kind")` `FaultAction` union (defined in `testapi/faults.tsp`) gives one uniform CRUD surface and clean `#[serde(tag = "kind")]` Rust types.

### 5. Ledger accounting & external counterparties
- **Decision**: Store balances in human-readable decimal display units (`TEXT` decimal strings parsed via `rust_decimal::Decimal` for exact arithmetic without float rounding) keyed by `(vault_id, wallet_id, address_id, asset_id)` with `amount`, `reserved`, and `frozen`. For wallet-level balances where `address_id` is omitted, store `address_id = ""` (empty string sentinel rather than `NULL`) so `UNIQUE(vault_id, wallet_id, address_id, asset_id)` behaves identically in both SQLite and Postgres.
  - On `transactions:initiate` (`assetTransfer` / `assetBatchTransfer`): validate `available = amount - reserved - frozen >= transfer_amount` (unless `noBalanceCheck`), increment `reserved` atomically inside a DB transaction. Raw chain/message transaction kinds progress through states without mutating balances.
  - On `CONFIRMED`: decrement `amount` and `reserved` on source; credit each destination if it matches a vault wallet address OR credit `external_balances(address, asset_id)`.
  - On terminal failure/cancel: decrement `reserved`.
  - On `POST /_test/external/transfer`: if `toAddress` resolves to a vault wallet, insert a `direction = INCOMING` transaction, progress per vault `txMode`, credit wallet balance on `CONFIRMED`, and emit webhooks; if `toAddress` is outside Utila, update `external_balances` directly and omit `transactionName`.

### 6. Injectable clock (`AGENTS.md` compliance)
- **Decision**: Define a `Clock: Send + Sync` trait (`now_utc(&self) -> DateTime<Utc>`) used for all timestamps (`createTime`, `updateTime`, `createdAt`, `deliveredAt`, and strict JWT `exp` validation) and use `tokio::time::sleep` / `tokio::time::Instant` for `txDelayMs` and fault delays. Production wires `SystemClock`; tests inject a deterministic `FakeClock` + `#[tokio::test(start_paused = true)]`.

### 7. Webhooks: Real RSA-4096 PSS signing matching `utilars::webhook`
- **Decision**: Generate an ephemeral RSA-4096 keypair at startup (or load from `--webhook-key-pem` for deterministic CI runs). Sign payloads using RSA-4096 + SHA-512 PSS (`rsa` + `sha2`, same versions already in `Cargo.lock`) and emit `X-Utila-Signature`, verifiable with `utilars::webhook::WebhookKey::from_pem` + `verify_with_key`. Record every event in `webhook_deliveries` before attempting HTTP POST so tests can assert via `GET /_test/webhooks/deliveries` even with no listener running.
- **Note on keygen speed**: RSA-4096 key generation takes ~0.5–1.5s; in tests / CLI, accept an optional pre-generated PEM or generate once at server startup (not per test reset).

### 8. Observability: `tracing` + optional OpenTelemetry OTLP export
- **Decision**: Use `tracing` + `tracing-subscriber` (`pretty` or `json` format) with `tower-http::trace::TraceLayer` for HTTP spans, and attach `tracing-opentelemetry` + `opentelemetry-otlp` when `OTEL_EXPORTER_OTLP_ENDPOINT` / `--otlp-endpoint` is set. Flush the tracer provider gracefully on `SIGINT`/`SIGTERM`.

### 9. In-process Rust `TestServer` & network-less Unix domain sockets
- **Decision**: Add `UtilaClientBuilder::http_client(reqwest::Client)` and `pub use reqwest;` to `utilars` (rejecting conflicting `timeout`/`connect_timeout` builder calls with `ApiError::Config`), and expose `utila_mock::TestServer` (plus `TestServer::builder()` for custom config/strict-auth/keys) with both `TestServer::start()` (`127.0.0.1:0`) and `#[cfg(unix)] TestServer::start_unix()` (binding a `tokio::net::UnixListener` on a short temp path `um-<short-id>.sock` to stay well under macOS's 104-byte `sun_path` limit). `start_unix()` wires `reqwest::Client::builder().unix_socket(&path)` with `.base_url("http://localhost")` (explicit `http://` scheme so `reqwest` does not initiate TLS over the plaintext Unix socket). `TestServer` pre-builds an infallible `client(&self) -> &UtilaClient` during startup using a static test service-account email (`test@mock.utilaserviceaccount.io`) and static test RSA keypairs (avoiding ~1s keygen per test), exposes direct Rust control methods alongside `/_test/*`, and aborts/shuts down its background `axum::serve` task + unlinks the socket file on `Drop`.
- **Alternative considered**: Replacing `reqwest` with a generic `tower::Service` transport inside `utilars`. Rejected because `progenitor` hard-wires `reqwest::Client` in `src/generated.rs`; Unix domain sockets achieve zero-TCP, `--network=none` compatibility with a 10-line additive API on `UtilaClientBuilder`.

### 10. Module layout inside `crates/utila-mock/src/`
- `config.rs` — CLI (`clap`) + env config + runtime per-vault config
- `db/` — `sqlx` pool initialization, migrations, and repository methods
- `filter/` — AIP-160 parser + SQL predicate compiler
- `engine/` — transaction state machine, policy/AML evaluator, balance ledger, deterministic address/hash generator
- `faults.rs` — `FaultMatch` + `FaultAction` matcher and atomic hit counter
- `webhooks.rs` — RSA-4096 signer, async HTTP dispatcher, delivery log & replay
- `auth.rs` — permissive Bearer + strict RS256 JWT middleware
- `api/v2/` — `/v2/*` `axum` handlers (vaults, wallets, balances, assets, networks, transactions, 501 fallback)
- `api/control/` — `/_test/*` and `/healthz` `axum` handlers matching `testapi/*.tsp`
- `test_server.rs` — in-process `TestServer` (`start()`, `start_unix()`, `builder()`, `client()`, direct control handle)
- `telemetry.rs` — `tracing` + OTLP setup

## Risks / Trade-offs

- **SQLite vs Postgres SQL dialect differences** (`?` vs `$1`, `AUTOINCREMENT`, regex) → Use `sqlx::QueryBuilder` (which emits dialect-appropriate bind placeholders) and keep schema types portable (`TEXT`, `BIGINT`, `BOOLEAN`); run the integration test suite against SQLite `:memory:` by default and Postgres in CI/optional tests.
- **RSA-4096 keygen latency in unit tests** → Support passing a pre-generated keypair in `TestServer::builder()` (and default `TestServer::start()`/`start_unix()` to static test keys) so Rust unit/integration tests start in milliseconds.
- **CRAP & ≥90% coverage floor** → Keep `crates/utila-mock/src/main.rs` thin (excluded in `justfile`), decompose handlers and the state machine into small pure/testable functions, and use `tokio::time::Instant` for `txDelayMs` so `#[tokio::test(start_paused = true)]` tests run instantaneously.
- **TypeSpec emitter alignment** → `testapi/*.tsp` is the canonical contract for `/_test/*`; keep control plane serde structs in `api/control/types.rs` isolated so a future custom TypeSpec emitter can replace that file directly without touching handler logic.
