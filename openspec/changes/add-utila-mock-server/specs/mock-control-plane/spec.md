# Spec Delta

## Purpose

Provides the `/_test/*` HTTP control plane (specified in `testapi/*.tsp`) for test setup, runtime behavior tuning, manual state advancement, external transfer simulation, webhook management/inspection, and HTTP/domain fault injection.

## ADDED Requirements

### Requirement: Server info, fixture seeding, and reset
The system SHALL expose `GET /_test/info`, `POST /_test/seed`, and `POST /_test/reset` conforming to `testapi/lifecycle.tsp`. `POST /_test/seed` SHALL support creating isolated per-test vaults without disturbing other vaults; `POST /_test/reset` SHALL wipe all state and optionally re-apply default catalog + startup seed when `reseed=true`.

#### Scenario: Parallel tests seed isolated vaults
- **WHEN** two tests each call `POST /_test/seed` with their own vault fixture
- **THEN** each receives distinct vault/wallet/address IDs and their operations do not interfere

#### Scenario: Info exposes webhook public key
- **WHEN** a test calls `GET /_test/info`
- **THEN** the response includes `webhookPublicKeyPem`, `dbBackend`, `txMode`, `strictAuth`, and `version`

### Requirement: Runtime configuration and catalog mutations
The system SHALL expose `GET`/`PATCH /_test/config` (global and per-vault overrides), `PUT /_test/balances` (`set`/`credit`/`debit`), `POST /_test/utxos`, `POST /_test/assets`, and `POST /_test/networks` conforming to `testapi/config.tsp` and `testapi/balances.tsp`.

#### Scenario: Per-vault config override does not affect other vaults
- **WHEN** a test patches `/_test/config` with `vaultId="v1"` and `txMode="manual"`
- **THEN** transactions in `v1` pause in manual mode while transactions in `v2` continue using the global mode

### Requirement: Manual transaction transitions and external counterparty controls
The system SHALL expose `POST /_test/transactions/{vaultId}/{transactionId}/transition`, `POST /_test/external/transfer`, and `GET`/`PUT /_test/external/balances/{address}` conforming to `testapi/transactions.tsp` and `testapi/external.tsp`.

#### Scenario: Forced transition to MINED_FAILED settles failure and fires webhook
- **WHEN** a test posts `{"state":"MINED_FAILED","error":"execution reverted"}` to `/_test/transactions/v1/tx1/transition`
- **THEN** `tx1` transitions to `MINED_FAILED`, releases reserved funds, records the error, and emits a `TRANSACTION_STATE_UPDATED` webhook

### Requirement: Webhook target management and delivery inspection
The system SHALL expose `POST /_test/webhooks`, `GET /_test/webhooks`, `DELETE /_test/webhooks/{id}`, `GET /_test/webhooks/deliveries`, and `POST /_test/webhooks/deliveries/{id}/replay` conforming to `testapi/webhooks.tsp`.

#### Scenario: Register, list, and delete a webhook target
- **WHEN** a test registers a webhook via `POST /_test/webhooks`, lists it via `GET /_test/webhooks`, and removes it via `DELETE /_test/webhooks/{id}`
- **THEN** the target receives events while registered and stops receiving events after deletion

### Requirement: HTTP and domain fault injection
The system SHALL expose `POST`/`GET`/`DELETE /_test/faults` and `DELETE /_test/faults/{id}` conforming to `testapi/faults.tsp`, supporting `FaultMatch` predicates (`method`, `pathPattern`, `vaultId`, `walletId`, `asset`, `destinationAddress`, `eventTypes`), optional `remaining` hit counters, and discriminated `FaultAction` kinds (`http`, `tx_outcome`, `tx_stall`, `auth_reject`, `webhook_drop`, `webhook_delay`, `webhook_duplicate`, `webhook_bad_signature`).

#### Scenario: Counted HTTP 429 fault expires after remaining hits
- **WHEN** a test registers an `http` fault with `status=429`, `remaining=2`, and `pathPattern="/v2/vaults/*/transactions:initiate"`
- **THEN** the next two matching requests return HTTP `429` and the third succeeds normally

#### Scenario: Domain tx_outcome fault forces on-chain failure
- **WHEN** a test registers a `tx_outcome` fault matching `vaultId="v1"` with `state="MINED_FAILED"` and `error="out of gas"`
- **THEN** the next matching transaction in `v1` terminates in `MINED_FAILED` with that error
