# Proposal

## Why

Projects integrating with Utila v2 (across Rust, Go, TypeScript, Python, etc.) currently have no local or CI test server that emulates Utila's custody workflows, transaction state machine, ledger accounting, external deposits/withdrawals, or signed webhooks. Building `utila-mock` in this workspace lets consuming projects run fast, deterministic end-to-end tests against a real HTTP server whose wire types stay compile-time synced with `openapi/utila.v2.json`.

## What Changes

- Implement `crates/utila-mock` as a standalone CLI binary (`utila-mock`) and reusable Rust library (`utila_mock::TestServer` supporting in-process `127.0.0.1:0` and Unix-domain-socket `start_unix()` network-less testing) sharing `utilars::wire` generated OpenAPI types.
- Add `UtilaClientBuilder::http_client(reqwest::Client)` to `utilars` so Rust tests (and production callers) can supply custom transports such as Unix domain sockets (`reqwest::ClientBuilder::unix_socket`).
- Emulate the 5 core Utila v2 API tags (Vaults, Wallets & Addresses, Balances & UTXOs, Assets & Networks, Transactions) with full AIP-160 filtering on v1 list endpoints, `requestId` idempotency, permissive-by-default / opt-in strict RS256 JWT auth, and `501 Not Implemented` for unimplemented tags.
- Implement a stateful ledger and transaction lifecycle engine supporting configurable `auto` and `manual` modes, approval quorum, policy/AML rules, deterministic format-valid address generation, and non-custodial/external counterparty transfers (both Utila → external withdrawals and external → Utila `INCOMING` deposits).
- Implement the `/_test/*` control plane API specified in `testapi/*.tsp`, including fixture seeding, reset, runtime config/policy overrides, manual transaction transitions, external ledger inspection, webhook delivery logs/replay, and both HTTP and domain fault injection.
- Deliver real RSA-4096 signed outbound webhooks (`X-Utila-Signature`) with a queryable delivery log.
- Back state with `sqlx` supporting SQLite `:memory:` (default), file-based SQLite, and Postgres with embedded migrations.
- Add structured `tracing` (`pretty`/`json`) with OpenTelemetry OTLP export, a multi-stage `Dockerfile`, and a GitHub Actions workflow publishing multi-arch images to `ghcr.io/martynovs/utila-mock`.

## Capabilities

### New Capabilities
- `mock-api-surface`: Utila v2 HTTP endpoints for Vaults, Wallets & Addresses, Balances & UTXOs, Assets & Networks, and Transactions, including AIP-160 filtering, pagination, idempotency, and auth modes.
- `mock-ledger-simulation`: Stateful transaction lifecycle engine (`auto`/`manual`, quorum, policy, AML), ledger-accurate balance reservation/settlement, default asset/network catalog, deterministic address generation, and external/non-custodial counterparty accounting.
- `mock-control-plane`: `/_test/*` HTTP control API (defined in `testapi/*.tsp`) for server info, seeding, reset, runtime config, balance/UTXO/catalog mutations, manual transaction transitions, external transfers/balances, webhook management, and HTTP + domain fault injection.
- `mock-webhooks`: RSA-4096 signed outbound webhook delivery, delivery log recording/querying, replay, and webhook fault injection.
- `mock-runtime-storage`: `utila-mock` CLI & library entrypoint, storage backends (SQLite `:memory:`, file SQLite, Postgres) with embedded migrations, structured logging + OTLP export, `/healthz`, `Dockerfile`, and GHCR publishing.

### Modified Capabilities
- `utila-client`: Add `UtilaClientBuilder::http_client(reqwest::Client)` so callers and network-less Rust tests can inject a custom `reqwest::Client` (e.g. configured with `unix_socket`).

## Impact

- **Workspace crates**: `crates/utila-mock` (main implementation), `crates/utilars` (consumes existing hidden `wire` feature; adds additive `UtilaClientBuilder::http_client(reqwest::Client)` method).
- **Specs & tooling**: `testapi/*.tsp` serves as the source of truth for `/_test/*` contracts; `openapi/utila.v2.json` remains the source of truth for `/v2/*`.
- **Dependencies**: Adds `axum`, `tower-http`, `sqlx` (sqlite + postgres), `clap`, `tracing`, `tracing-subscriber`, `tracing-opentelemetry`, `opentelemetry-otlp`, `aip-160` (evaluated for filtering), and `rsa`/`sha2` (reused for webhook signing) to `crates/utila-mock`.
- **CI / Delivery**: Adds `Dockerfile` and `.github/workflows/docker-mock.yml` for multi-arch GHCR publishing.
