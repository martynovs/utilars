# Tasks

## 1. Crate Dependencies, Config & Telemetry

- [x] 1.0 Add `UtilaClientBuilder::http_client(reqwest::Client)` to `crates/utilars/src/client.rs` (returning `ApiError::Config` if combined with `timeout`/`connect_timeout`) and `pub use reqwest;` to `crates/utilars/src/lib.rs`, and verify unit tests cover custom client injection (including `.base_url("http://localhost")` over UDS) and the conflicting-timeout error.
- [x] 1.1 Add runtime dependencies (`axum`, `tower`, `tower-http`, `tokio` with `net`/`rt-multi-thread`/`macros`/`signal`/`time`/`sync`, `sqlx` with `sqlite` + `postgres`, `clap`, `serde`, `serde_json`, `serde_yaml`, `rust_decimal`, `chrono`, `uuid`, `rsa = "0.9"`, `sha2 = "0.10"`, `rand = "0.8"`, `base64`, `jsonwebtoken`, `tracing`, `tracing-subscriber`, `tracing-opentelemetry`, `opentelemetry`, `opentelemetry-otlp`, `reqwest`, `regex`) to `crates/utila-mock/Cargo.toml` (keeping `rsa`/`sha2`/`rand` version-locked with `utilars`) and verify `RUSTFLAGS="-D warnings" cargo clippy --workspace --all-targets` succeeds.
- [x] 1.2 Implement `crates/utila-mock/src/config.rs` (CLI flags + env vars including `--host`, `--webhook-key-pem`, `--jwt-audience`, `--jwt-subject`, global/per-vault `RuntimeConfig`) and an injectable `Clock` trait (`SystemClock` / `FakeClock` for timestamps and JWT `exp`), and verify unit tests cover defaults, env overrides, per-vault config inheritance, and fake clock advancement.
- [x] 1.3 Implement `crates/utila-mock/src/telemetry.rs` (`pretty`/`json` tracing subscriber + optional OTLP exporter via `OTEL_EXPORTER_OTLP_ENDPOINT`) and verify unit tests confirm subscriber initialization without panicking.

## 2. Database Schema, Migrations & Default Catalog

- [x] 2.1 Write embedded SQL migrations (`migrations/sqlite` and `migrations/postgres`) covering `vaults`, `wallets`, `wallet_addresses`, `assets`, `networks`, `balances`, `utxos`, `external_balances`, `transactions`, `transaction_votes`, `idempotency_keys`, `vault_configs`, `webhooks`, `webhook_deliveries`, and `fault_rules`, and verify migration tests pass on SQLite `:memory:`.
- [x] 2.2 Implement `crates/utila-mock/src/db/` repository layer (`sqlx` pool init for `sqlite::memory:`, file SQLite, and Postgres) plus the default pre-seeded catalog (Ethereum Mainnet/Sepolia, Bitcoin Mainnet/Testnet, Solana, Tron + common assets) and deterministic chain-valid address generator, and verify unit tests cover CRUD, persistence across SQLite file reopen, and address format validation per chain family.

## 3. AIP-160 Filter Engine

- [x] 3.1 Evaluate `aip-160` crate compatibility with Utila's filter syntax (`state(A,B)`, `regex(displayName, "...")`, `wallet_archived()`, `-external`); integrate it or implement the recursive-descent parser in `crates/utila-mock/src/filter/` with structured `400 INVALID_ARGUMENT` errors (byte offset + reason), and verify unit tests cover valid expressions and parse errors.
- [x] 3.2 Implement per-resource SQL predicate compilation (`transactions`, `wallets`, `addresses`) for all documented Utila filter fields and functions, and verify integration tests against SQLite `:memory:` confirm accurate filtering for every supported field/function.

## 4. Auth, Fault Injection & Webhooks

- [x] 4.1 Implement `crates/utila-mock/src/auth.rs` middleware (permissive Bearer by default, opt-in strict RS256 JWT validation, auth bypass on `/_test/*` and `/healthz`) and verify tests cover permissive, strict valid, strict invalid/expired, and bypass paths.
- [x] 4.2 Implement `crates/utila-mock/src/faults.rs` (`FaultMatch`, discriminated `FaultAction` for `http`, `tx_outcome`, `tx_stall`, `auth_reject`, `webhook_drop`, `webhook_delay`, `webhook_duplicate`, `webhook_bad_signature`, atomic `remaining` countdown) and HTTP fault middleware, and verify unit tests cover matching, remaining expiration, and latency injection.
- [x] 4.3 Implement `crates/utila-mock/src/webhooks.rs` (RSA-4096 SHA-512 PSS signing, Utila webhook JSON envelopes for transaction/AML/wallet events, persistent delivery log, async HTTP POST delivery, replay, and webhook fault hooks) and verify an end-to-end test validates mock-signed webhooks using `utilars::webhook::WebhookKey::from_pem` + `verify_with_key` + `Event::parse`, plus drop/duplicate/bad-signature faults.

## 5. Ledger & Transaction Lifecycle Engine

- [x] 5.1 Implement `crates/utila-mock/src/engine/ledger.rs` (atomic balance checks, reservation on initiate, settlement on `CONFIRMED`, release on terminal failure/cancel, external counterparty balance credit/debit) and verify unit tests cover insufficient funds, cancel release, internal transfer, withdrawal to external address, and `noBalanceCheck`.
- [x] 5.2 Implement `crates/utila-mock/src/engine/transactions.rs` (`auto` and `manual` modes with injectable `tokio::time::Instant` delay, approval quorum via `vote`, `autoDeclineAbove` policy threshold, AML blocklist rules, `requestId` idempotency, `tx_outcome`/`tx_stall` fault hooks, and `INCOMING` external deposit progression) and verify `#[tokio::test(start_paused = true)]` tests cover every state transition and policy/AML path.

## 6. Utila v2 API Handlers (`/v2/*`)

- [x] 6.1 Implement Vaults (`list`, `get`), Assets (`batchGet`, `get`, vault `get`), and Networks (`list`, `get`, vault `list`, latest batch contract) handlers using `utilars::wire` types with cursor pagination, and verify round-trip tests using `utilars::UtilaClient`.
- [x] 6.2 Implement Wallets & Addresses handlers (`create`, `get`, `list` with `showArchived`/`orderBy`/`skip`, `batchGet`, `archive`, `unarchive`, `batchArchive`, `batchUnarchive`; address `create`, `get`, `list` including wildcard `wallets/-/addresses`, `batchGet`) and verify round-trip tests using `utilars::UtilaClient` (including `external: true` wallets).
- [x] 6.3 Implement Balances & UTXOs handlers (vault/wallet/address balances, UTXOs, refresh) and verify round-trip tests using `utilars::UtilaClient`.
- [x] 6.4 Implement Transactions handlers (`initiate` for `assetTransfer`, `assetBatchTransfer`, and raw/message kinds; `get`, `list`, `batchGet`, `cancel`, `publish`, `replace`, `vote`, `estimateFee`, `simulate`, `simulations/latest`, `setNote`, `amlScreening`) plus the `501 Not Implemented` fallback for deferred `/v2/*` endpoints (`gasStations`, `addressBookEntries`, `walletLabels`, `erc7984ConfidentialTokens`, `wallets:getEvmZamaConfidentialActivation`, `wallets:deriveContextHash`, `wallets:setLabels`, `evmSubmissions`, `amlReports`), and verify round-trip tests using `utilars::UtilaClient`.

## 7. Control Plane (`/healthz` & `/_test/*`) & CLI Entrypoint

- [x] 7.1 Implement `crates/utila-mock/src/api/control/` handlers matching `testapi/*.tsp` (`GET /healthz`, `GET /_test/info`, `POST /_test/seed`, `POST /_test/reset`, `GET`/`PATCH /_test/config`, `PUT /_test/balances`, `POST /_test/utxos`, `POST /_test/assets`, `POST /_test/networks`, `POST /_test/transactions/{vaultId}/{transactionId}/transition`, `POST /_test/external/transfer`, `GET`/`PUT /_test/external/balances/{address}`, `/_test/webhooks/*`, `/_test/faults/*`) and verify integration tests cover every control endpoint.
- [x] 7.2 Implement `crates/utila-mock/src/test_server.rs` (`TestServer::start()` on `127.0.0.1:0`, `#[cfg(unix)] TestServer::start_unix()` on a short temp socket path `um-<short-id>.sock` with `http://localhost` base URL, `TestServer::builder()`, infallible pre-built `client(&self) -> &UtilaClient` with static test credential + RSA keypairs, direct Rust control methods, and server task abort + socket unlink on `Drop`) and verify a Unix-socket integration test runs end-to-end with zero TCP sockets.
- [x] 7.3 Wire `crates/utila-mock/src/main.rs` (CLI startup, startup `--seed` file loading, startup banner printing bound URL + webhook public key, graceful `SIGINT`/`SIGTERM` shutdown flushing OTLP spans) and verify CLI smoke test starts, serves `/healthz`, and shuts down cleanly.

## 8. Packaging, CI & Final Verification

- [x] 8.1 Add multi-stage `Dockerfile` for `utila-mock` and `.github/workflows/docker-mock.yml` publishing multi-arch (`linux/amd64`, `linux/arm64`) images to `ghcr.io/martynovs/utila-mock` on release tags and `main`, and verify `docker build` (or syntax/lint check if Docker is unavailable locally).
- [x] 8.2 Document `utila-mock` usage (CLI flags, env vars, Docker Compose example, `/_test/*` quickstart) in `crates/utila-mock/README.md`.
- [x] 8.3 Run full workspace verification: `RUSTFLAGS="-D warnings" cargo clippy --workspace --all-targets`, `cargo test --workspace`, `just gate` (CRAP + ≥90% coverage floor), and `cargo fmt --all --check`.
