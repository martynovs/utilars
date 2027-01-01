# Spec Delta

## Purpose

Delivers cryptographically signed Utila webhook events for transaction, AML, and wallet lifecycle changes and records deliveries for test assertion and replay.

## ADDED Requirements

### Requirement: RSA-4096 signed webhook delivery and event envelope
The system SHALL load or generate an RSA-4096 keypair at startup, sign outbound payloads using RSA-4096 SHA-512 PSS (`X-Utila-Signature`, verifiable via `utilars::webhook::WebhookKey::from_pem` + `verify_with_key`), emit Utila JSON envelopes (`id`, `vault`, `type`, `resourceType`, `resource`, `details`) for `TRANSACTION_CREATED`, `TRANSACTION_STATE_UPDATED`, `TRANSACTION_AML_SCREENING_RESULT_READY`, `WALLET_CREATED`, and `WALLET_ADDRESS_CREATED`, and POST to matching enabled targets.

#### Scenario: Consumer verifies mock webhook signature with utilars::webhook
- **WHEN** a transaction is created and confirmed while a webhook URL is registered
- **THEN** the receiving endpoint receives `TRANSACTION_CREATED` and `TRANSACTION_STATE_UPDATED` payloads whose `X-Utila-Signature` headers pass `utilars::webhook::verify_with_key` (with `WebhookKey::from_pem` loaded from `webhookPublicKeyPem` in `GET /_test/info`) and parse cleanly with `Event::parse`

### Requirement: Persistent webhook delivery log and replay
The system SHALL record every emitted webhook event (even if no target URL is registered, with `status=recorded`) in the delivery store, expose `GET /_test/webhooks/deliveries` with filtering (`vaultId`, `eventType`, `resource`, `status`), and support `POST /_test/webhooks/deliveries/{id}/replay`.

#### Scenario: Test asserts emitted webhook without running a listener
- **WHEN** a test initiates a transaction without registering a webhook URL and queries `GET /_test/webhooks/deliveries?vaultId=v1`
- **THEN** the delivery log contains the event `payload` and `signatureHeader`

### Requirement: Webhook domain fault injection
The system SHALL apply matching `webhook_drop` (recording `status=dropped`), `webhook_delay`, `webhook_duplicate`, and `webhook_bad_signature` fault rules during outbound webhook delivery.

#### Scenario: Bad signature fault causes consumer verification failure
- **WHEN** a `webhook_bad_signature` fault is active for `TRANSACTION_STATE_UPDATED`
- **THEN** the delivered `X-Utila-Signature` header is corrupted and fails `verify_with_key`
