# Spec Delta

## Purpose

Simulates stateful custody accounting, transaction lifecycle progression, policy/AML checks, deterministic address generation, and external/non-custodial counterparty payments.

## ADDED Requirements

### Requirement: Configurable transaction lifecycle progression
The system SHALL support `auto` and `manual` transaction modes configurable globally and per vault. In `auto` mode, initiated transactions SHALL progress through `AWAITING_APPROVAL` → `SIGNED` → `PUBLISHED` → `MINED` → `CONFIRMED` (immediately or with `txDelayMs` between steps). In `manual` mode, transactions SHALL pause at `pauseAtState` until advanced via Utila API calls (`vote`, `publish`, `cancel`) or the control plane `/transition` endpoint.

#### Scenario: Auto mode confirms initiated transfer
- **WHEN** a vault is in `auto` mode with `txDelayMs=0` and a valid asset transfer is initiated
- **THEN** the transaction progresses to `CONFIRMED` with a generated `hash` and `blockNumber`

#### Scenario: Manual mode pauses until voted and transitioned
- **WHEN** a vault is in `manual` mode with `pauseAtState=AWAITING_APPROVAL` and a transfer is initiated
- **THEN** the transaction remains in `AWAITING_APPROVAL` until approved or transitioned via `/_test/transactions/{vaultId}/{transactionId}/transition`

### Requirement: Approval quorum, policy threshold, and AML screening
The system SHALL evaluate configurable approval quorum (`approvalQuorum`), amount decline threshold (`autoDeclineAbove`), and AML screening rules (`amlRules.blockedAddresses` and `action: DENY | ALLOW | ALERT`) during transaction progression.

#### Scenario: Blocked destination triggers AML decline
- **WHEN** `amlRules.blockedAddresses` includes `"0xdead..."` with `action=DENY` and a transfer is initiated to `"0xdead..."`
- **THEN** the transaction transitions to `DECLINED_BY_AML_POLICY` and no balance is debited

#### Scenario: Quorum requires N approvals before signing
- **WHEN** `approvalQuorum=2` and one `APPROVE` vote is cast via `transactionRequests/{id}:vote`
- **THEN** the transaction stays in `AWAITING_APPROVAL` until a second `APPROVE` vote is cast

### Requirement: Ledger-accurate balance reservation and settlement
On `assetTransfer` and `assetBatchTransfer` initiation, the system SHALL check available balance (unless `noBalanceCheck` is set), reserve funds in flight, release reservations on terminal failure/cancellation, and debit source / credit destinations on `CONFIRMED`. Raw chain and message transaction kinds SHALL progress and emit webhooks without mutating balances.

#### Scenario: Insufficient balance is rejected
- **WHEN** a wallet holds `1.0` ETH and a client initiates a transfer of `2.0` ETH with balance checks enabled
- **THEN** the server rejects the request with HTTP `400` and leaves balances unchanged

#### Scenario: Canceled transaction releases reserved funds
- **WHEN** a manual-mode transfer reserves `1.0` ETH and is subsequently canceled via `:cancel`
- **THEN** the wallet's available balance is restored by `1.0` ETH

### Requirement: Default asset/network catalog and deterministic address generation
The system SHALL ship with a pre-seeded catalog of common networks and assets (Ethereum Mainnet/Sepolia + ETH/USDC/USDT, Bitcoin Mainnet/Testnet + BTC, Solana + SOL/USDC, Tron + TRX/USDT) extensible via seed/control APIs, and generate format-valid deterministic addresses per chain family (`0x` 40-hex for EVM, bech32 for BTC, base58 for Solana/Tron).

#### Scenario: Creating a wallet address produces a chain-valid address
- **WHEN** a client creates an address on `networks/ethereum-mainnet`
- **THEN** the returned address matches `^0x[0-9a-fA-F]{40}$`

### Requirement: External and non-custodial counterparty simulation
The system SHALL support `external: true` watch-only wallets (rejecting `transactions:initiate` from them), track external address balances, credit external addresses on confirmed withdrawals, create `INCOMING` vault transactions for external deposits to Utila addresses, and settle external-to-external transfers in `external_balances` (with `transactionName` omitted).

#### Scenario: Outgoing withdrawal credits external counterparty ledger
- **WHEN** a Utila wallet sends `50.0` USDC to an external address `"0xext..."` and the transaction reaches `CONFIRMED`
- **THEN** the Utila wallet is debited `50.0` USDC and `GET /_test/external/balances/0xext...` reports `50.0` USDC

#### Scenario: External deposit creates INCOMING transaction and credits wallet
- **WHEN** a test calls `POST /_test/external/transfer` from `"0xext..."` to a Utila wallet's address for `25.0` USDC
- **THEN** an `INCOMING` transaction is created in that vault, progresses to `CONFIRMED`, credits the Utila wallet by `25.0` USDC, and emits transaction webhooks

#### Scenario: External-to-external transfer updates external ledger without vault transaction
- **WHEN** a test calls `POST /_test/external/transfer` between two addresses not belonging to any Utila vault
- **THEN** the external ledger credits `toAddress` (and debits `fromAddress` if tracked) and returns `transactionName` as absent
