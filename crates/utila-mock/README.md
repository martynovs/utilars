# `utila-mock`

Local and CI test server emulating the Utila v2 API, built on the same generated wire types as `utilars`.

## Quick Start (CLI / Non-Rust Services)

```sh
cargo run -p utila-mock -- --port 8080 --mode auto
```

Or via Docker Compose:

```yaml
services:
  utila-mock:
    image: ghcr.io/martynovs/utila-mock:latest
    ports:
      - "8080:8080"
    environment:
      TX_MODE: auto
      DATABASE_URL: sqlite::memory:
      LOG_FORMAT: json
```

Point your service's `UTILA_BASE_URL` at `http://localhost:8080` and seed isolated test vaults via `POST /_test/seed`.

## CLI Flags & Environment Variables

| Flag | Env Var | Default | Description |
| --- | --- | --- | --- |
| `--host` | `HOST` | `127.0.0.1` (`0.0.0.0` in Docker) | Bind address |
| `--port` | `PORT` | `8080` | Bind port |
| `--db` | `DATABASE_URL` | `sqlite::memory:` | `sqlite::memory:`, `sqlite://file.db`, or `postgres://...` |
| `--mode` | `TX_MODE` | `auto` | `auto` or `manual` transaction progression |
| `--tx-delay-ms` | `TX_DELAY_MS` | `0` | Delay between automatic state transitions |
| `--no-balance-check` | `NO_BALANCE_CHECK` | `false` | Skip balance validation on `transactions:initiate` |
| `--seed` | `SEED_FILE` | — | Startup YAML or JSON fixture file |
| `--webhook-url` | `WEBHOOK_URL` | — | Default outbound webhook target URL |
| `--webhook-key-pem` | `WEBHOOK_KEY_PEM` | generated | Deterministic RSA-4096 PEM private key for signing webhooks |
| `--strict-auth` | `STRICT_AUTH` | `false` | Require valid RS256 JWT on `/v2/*` |
| `--public-key-pem` | `PUBLIC_KEY_PEM` | — | RSA public key PEM for `--strict-auth` |
| `--jwt-audience` | `JWT_AUDIENCE` | `https://api.utila.io/` | Expected JWT `aud` claim in strict mode |
| `--jwt-subject` | `JWT_SUBJECT` | — | Optional expected JWT `sub` claim in strict mode |
| `--log-format` | `LOG_FORMAT` | `pretty` | `pretty` or `json` |
| `--otlp-endpoint` | `OTEL_EXPORTER_OTLP_ENDPOINT` | — | Optional OTLP HTTP endpoint for OpenTelemetry span export |

## Control Plane (`/_test/*`)

Full TypeSpec contract lives in `testapi/*.tsp`:

- `GET /healthz`, `GET /_test/info` (returns `webhookPublicKeyPem`), `POST /_test/seed`, `POST /_test/reset?reseed=true`
- `GET`/`PATCH /_test/config` (global or per-vault `txMode`, `approvalQuorum`, `autoDeclineAbove`, `amlRules`)
- `PUT /_test/balances`, `POST /_test/utxos`, `POST /_test/assets`, `POST /_test/networks`
- `POST /_test/transactions/{vaultId}/{transactionId}/transition`
- `POST /_test/external/transfer` (simulate inbound deposits & external transfers), `GET`/`PUT /_test/external/balances/{address}`
- `POST`/`GET`/`DELETE /_test/webhooks`, `GET /_test/webhooks/deliveries`, `POST /_test/webhooks/deliveries/{id}/replay`
- `POST`/`GET`/`DELETE /_test/faults` (HTTP & domain faults: `http`, `tx_outcome`, `tx_stall`, `auth_reject`, `webhook_drop`, `webhook_delay`, `webhook_duplicate`, `webhook_bad_signature`)

## Network-less Rust Tests (`TestServer::start_unix()`)

```rust
let server = utila_mock::TestServer::start_unix().await?; // zero TCP ports
server.seed(&seed_request).await?;
let vaults = server.client().vaults().list().send().await?;
```
