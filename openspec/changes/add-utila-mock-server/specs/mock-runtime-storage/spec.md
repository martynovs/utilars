# Spec Delta

## Purpose

Packages `utila-mock` as a standalone CLI binary, reusable Rust library, and multi-arch Docker image backed by SQLite or Postgres with structured observability.

## ADDED Requirements

### Requirement: Multi-backend SQL storage with embedded migrations
The system SHALL support SQLite in-memory (`sqlite::memory:`, default), file-based SQLite (`sqlite://...`), and PostgreSQL (`postgres://...`) via `--db` / `DATABASE_URL`, automatically applying embedded schema migrations on startup.

#### Scenario: File SQLite persists state across server restarts
- **WHEN** `utila-mock` starts with `--db sqlite://test.db`, seeds a vault, stops, and restarts with the same `--db`
- **THEN** the seeded vault is still returned by `GET /v2/vaults`

### Requirement: CLI flags, environment variables, startup seed, and readiness
The system SHALL expose matching CLI flags and env vars for network binding (`--host`/`--port`), DB (`--db`), lifecycle (`--mode`/`--tx-delay-ms`), seeding (`--seed`), webhooks (`--webhook-url`/`--webhook-key-pem`), strict auth (`--strict-auth`/`--public-key-pem`/`--jwt-audience`/`--jwt-subject`), and telemetry (`--log-format`/`--otlp-endpoint`), print bound URL + webhook public key on startup, and serve `GET /healthz`.

#### Scenario: Startup seed file pre-populates state
- **WHEN** `utila-mock --seed fixtures.yaml` starts
- **THEN** `/healthz` returns `200 {"status":"ok"}` and the seeded vaults/wallets/balances are immediately queryable

### Requirement: Structured tracing and OpenTelemetry OTLP export
The system SHALL emit structured `tracing` logs (`pretty` or `json`) for HTTP requests, transaction state transitions, fault matches, and webhook deliveries, and export spans via OTLP when `OTEL_EXPORTER_OTLP_ENDPOINT` or `--otlp-endpoint` is configured.

#### Scenario: JSON log mode emits machine-readable request logs
- **WHEN** `utila-mock --log-format json` handles a request to `/v2/vaults`
- **THEN** stdout emits a JSON log entry with request method, path, status, and latency

### Requirement: In-process Rust TestServer harness for network-less tests
`utila-mock` SHALL expose an in-process `TestServer` harness backed by `sqlite::memory:` and static test RSA keypairs: `start()` (`127.0.0.1:0`), `#[cfg(unix)] start_unix()` (short temp UDS path, `http://localhost` base URL, zero TCP ports), infallible `client() -> &UtilaClient`, and direct Rust control methods (`seed`, `reset`, `config`, `transition`, `external_transfer`, `add_fault`, `webhook_deliveries`). Dropping `TestServer` SHALL stop its server task and unlink any temp socket.

#### Scenario: Network-less Rust test runs over Unix domain socket
- **WHEN** a Rust test calls `TestServer::start_unix().await`, seeds a vault via `server.seed(...)`, and queries it via `server.client().vaults().list().send().await`
- **THEN** the test completes in-process with zero TCP ports opened and cleans up the temporary socket file on drop

### Requirement: Container image and GHCR publishing
The repository SHALL include a multi-stage `Dockerfile` producing a minimal container image for `utila-mock` (defaulting to `--host 0.0.0.0 --port 8080`) and a GitHub Actions workflow that builds and pushes multi-arch (`linux/amd64`, `linux/arm64`) images to `ghcr.io/martynovs/utila-mock` on release tags and `main`.

#### Scenario: Container starts cleanly with default in-memory DB
- **WHEN** the container image is started with no arguments
- **THEN** it listens on `0.0.0.0:8080` and responds `200` on `/healthz`
