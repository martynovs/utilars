# Spec Delta

## Purpose

Emulates the Utila v2 HTTP API surface for the five core custody tags so external clients can exercise realistic end-to-end workflows against a wire-compatible local or CI server.

## ADDED Requirements

### Requirement: Core Utila v2 endpoint coverage
The system SHALL serve wire-compatible Utila v2 endpoints (per `openapi/utila.v2.json`) for Vaults, Wallets & Addresses (including archive/unarchive and wildcard `wallets/-/addresses`), Balances & UTXOs, Assets (`batchGet`, `get`, vault `get`), Networks (`list`, `get`, vault `list`, latest batch contract), and Transactions (`initiate`, `get`, `list`, `batchGet`, `cancel`, `publish`, `replace`, `vote`, `estimateFee`, `simulate`, `simulations/latest`, `setNote`, `amlScreening`).

#### Scenario: Standard client round-trip against emulated endpoints
- **WHEN** a client using `utilars` (or any HTTP client targeting Utila v2) lists vaults, creates a wallet and address, queries balances (resolving assets via `GET /v2/assets:batchGet`), and initiates a transaction
- **THEN** every request and response conforms to the JSON schema and HTTP status codes in `openapi/utila.v2.json`

#### Scenario: Wildcard wallet address lookup
- **WHEN** a client requests `GET /v2/vaults/{vaultId}/wallets/-/addresses?filter=address("0x...")`
- **THEN** the server searches across all wallets in `{vaultId}` and returns matching addresses

### Requirement: Unimplemented endpoints return 501 Not Implemented
The system SHALL return HTTP `501 Not Implemented` with a structured error payload for Utila v2 endpoints outside the v1 scope: Gas Stations, Address Book, Wallet Labels, Confidential Tokens, `wallets:deriveContextHash`, `wallets:setLabels`, `evmSubmissions`, and `amlReports`.

#### Scenario: Request to an unimplemented Utila v2 endpoint
- **WHEN** a client sends a request to `/v2/vaults/{vaultId}/gasStations` or `/v2/vaults/{vaultId}/evmSubmissions/{id}`
- **THEN** the server responds with HTTP `501` and an error message identifying the unimplemented endpoint

### Requirement: Full AIP-160 filter support on v1 list endpoints
The system SHALL parse and evaluate all AIP-160 filter fields and functions documented in `openapi/utila.v2.json` for `transactions`, `wallets`, and `addresses` (`AND`/`OR`/`NOT`/`-`, parentheses, comparisons, variadic functions, `regex(...)`; `has_label(...)` matches none while labels are deferred). Invalid filters SHALL return HTTP `400` (`INVALID_ARGUMENT`) with parse offset and reason.

#### Scenario: Valid compound filter narrows results
- **WHEN** a client requests `GET /v2/vaults/{vaultId}/transactions?filter=state(CONFIRMED,MINED) AND from_wallet("vaults/v1/wallets/w1")`
- **THEN** the server returns only transactions matching both predicates

#### Scenario: Invalid filter syntax returns clear parse error
- **WHEN** a client sends a malformed `filter` expression or references an unsupported field/function
- **THEN** the server responds with HTTP `400` (`INVALID_ARGUMENT`) and an error message naming the parse offset and reason

### Requirement: Cursor pagination, sorting, archival visibility, and views
The system SHALL support `pageSize`, `pageToken`, `nextPageToken`, `skip`, `orderBy`, `showArchived` (on wallets), and `view` (`BASIC` / `FULL`) where defined by `openapi/utila.v2.json`.

#### Scenario: Paginated traversal yields all items without duplicates
- **WHEN** a vault contains 5 wallets and a client lists them with `pageSize=2`
- **THEN** following `nextPageToken` returns 2, 2, and 1 wallets with an empty/omitted `nextPageToken` on the final page

#### Scenario: Archived wallets hidden unless showArchived is set
- **WHEN** a wallet is archived via `:archive` and a client calls `GET /v2/vaults/{vaultId}/wallets` without `showArchived=true`
- **THEN** the archived wallet is omitted until `showArchived=true` is passed

### Requirement: Transaction initiate idempotency
The system SHALL enforce `requestId` idempotency on `POST /v2/vaults/{vaultId}/transactions:initiate`: repeating a request with the same `(vaultId, requestId)` SHALL return the existing transaction without creating a duplicate or double-debiting balances.

#### Scenario: Duplicate initiate request returns existing transaction
- **WHEN** a client calls `transactions:initiate` twice with the same `requestId`
- **THEN** both calls return the same transaction resource name and only one balance reservation is made

### Requirement: Configurable Bearer and strict RS256 JWT authentication
The system SHALL accept any non-empty `Authorization: Bearer <token>` header on `/v2/*` by default, and when strict auth mode is enabled SHALL verify RS256 JWT signatures against `--public-key-pem`, check `exp`, verify `aud` against `--jwt-audience` (default `"https://api.utila.io/"`), and if `--jwt-subject` is configured verify `sub` matches. Requests to `/_test/*` and `/healthz` SHALL bypass Utila auth.

#### Scenario: Permissive mode accepts any Bearer token
- **WHEN** strict auth is disabled and a client sends `Authorization: Bearer test-token` to `/v2/vaults`
- **THEN** the server processes the request normally

#### Scenario: Strict mode rejects invalid or wrong-subject JWT
- **WHEN** strict auth is enabled and a client sends an unsigned, expired, wrong-audience, or wrong-subject JWT to `/v2/vaults`
- **THEN** the server responds with HTTP `401`
