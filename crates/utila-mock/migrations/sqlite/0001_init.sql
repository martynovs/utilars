CREATE TABLE IF NOT EXISTS vaults (
    id TEXT PRIMARY KEY NOT NULL,
    display_name TEXT NOT NULL,
    created_at TIMESTAMP NOT NULL
);

CREATE TABLE IF NOT EXISTS wallets (
    vault_id TEXT NOT NULL,
    id TEXT NOT NULL,
    display_name TEXT NOT NULL,
    external BOOLEAN NOT NULL DEFAULT FALSE,
    archived BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMP NOT NULL,
    PRIMARY KEY (vault_id, id)
);

CREATE TABLE IF NOT EXISTS wallet_networks (
    vault_id TEXT NOT NULL,
    wallet_id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    network TEXT NOT NULL,
    PRIMARY KEY (vault_id, wallet_id, seq)
);

CREATE TABLE IF NOT EXISTS wallet_addresses (
    vault_id TEXT NOT NULL,
    wallet_id TEXT NOT NULL,
    id TEXT NOT NULL,
    network TEXT NOT NULL,
    address TEXT NOT NULL,
    display_name TEXT NOT NULL DEFAULT '',
    created_at TIMESTAMP NOT NULL,
    PRIMARY KEY (vault_id, wallet_id, id)
);
CREATE INDEX IF NOT EXISTS idx_wallet_addresses_addr ON wallet_addresses (address);

CREATE TABLE IF NOT EXISTS assets (
    id TEXT PRIMARY KEY NOT NULL,
    display_name TEXT NOT NULL,
    symbol TEXT NOT NULL,
    network TEXT NOT NULL,
    decimals INTEGER NOT NULL,
    contract_address TEXT
);

CREATE TABLE IF NOT EXISTS networks (
    id TEXT PRIMARY KEY NOT NULL,
    display_name TEXT NOT NULL,
    family TEXT NOT NULL,
    testnet BOOLEAN NOT NULL DEFAULT FALSE,
    caip2 TEXT,
    batch_contract_address TEXT
);

-- Exact arbitrary-precision decimal amounts use TEXT in SQLite because SQLite's NUMERIC
-- affinity coerces decimals to IEEE-754 REAL (f64), whereas Postgres uses native NUMERIC.
CREATE TABLE IF NOT EXISTS balances (
    vault_id TEXT NOT NULL,
    wallet_id TEXT NOT NULL,
    address_id TEXT NOT NULL DEFAULT '',
    asset_id TEXT NOT NULL,
    amount TEXT NOT NULL DEFAULT '0',
    reserved TEXT NOT NULL DEFAULT '0',
    frozen TEXT NOT NULL DEFAULT '0',
    version BIGINT NOT NULL DEFAULT 0,
    PRIMARY KEY (vault_id, wallet_id, address_id, asset_id)
);

CREATE TABLE IF NOT EXISTS utxos (
    id TEXT PRIMARY KEY NOT NULL,
    vault_id TEXT NOT NULL,
    wallet_id TEXT NOT NULL,
    address_id TEXT NOT NULL,
    network TEXT NOT NULL,
    tx_hash TEXT NOT NULL,
    vout INTEGER NOT NULL,
    value TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'AVAILABLE',
    script_type TEXT,
    confirmations INTEGER NOT NULL DEFAULT 6,
    created_at TIMESTAMP NOT NULL
);

CREATE TABLE IF NOT EXISTS external_balances (
    address TEXT NOT NULL,
    asset_id TEXT NOT NULL,
    amount TEXT NOT NULL DEFAULT '0',
    frozen TEXT NOT NULL DEFAULT '0',
    version BIGINT NOT NULL DEFAULT 0,
    PRIMARY KEY (address, asset_id)
);

CREATE TABLE IF NOT EXISTS transactions (
    vault_id TEXT NOT NULL,
    id TEXT NOT NULL,
    request_id TEXT,
    external_id TEXT,
    direction TEXT NOT NULL DEFAULT 'OUTGOING',
    state TEXT NOT NULL,
    sub_type TEXT NOT NULL DEFAULT 'NATIVE_TRANSFER',
    network TEXT,
    asset_id TEXT,
    source_wallet_id TEXT,
    source_address_id TEXT NOT NULL DEFAULT '',
    from_wallet TEXT,
    to_wallet TEXT,
    from_address TEXT,
    to_address TEXT,
    sponsor TEXT,
    tx_hash TEXT,
    block_number TEXT,
    spam BOOLEAN NOT NULL DEFAULT FALSE,
    note TEXT,
    error_message TEXT,
    pending_approver TEXT,
    reserved BOOLEAN NOT NULL DEFAULT FALSE,
    settled BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMP NOT NULL,
    updated_at TIMESTAMP NOT NULL,
    version BIGINT NOT NULL DEFAULT 0,
    PRIMARY KEY (vault_id, id)
);

CREATE TABLE IF NOT EXISTS transaction_destinations (
    vault_id TEXT NOT NULL,
    transaction_id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    destination TEXT NOT NULL,
    amount TEXT NOT NULL,
    PRIMARY KEY (vault_id, transaction_id, seq)
);

CREATE TABLE IF NOT EXISTS transaction_votes (
    vault_id TEXT NOT NULL,
    transaction_id TEXT NOT NULL,
    voter TEXT NOT NULL,
    vote TEXT NOT NULL,
    created_at TIMESTAMP NOT NULL,
    PRIMARY KEY (vault_id, transaction_id, voter)
);

CREATE TABLE IF NOT EXISTS idempotency_keys (
    vault_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    transaction_id TEXT NOT NULL,
    created_at TIMESTAMP NOT NULL,
    PRIMARY KEY (vault_id, request_id)
);

CREATE TABLE IF NOT EXISTS vault_configs (
    vault_id TEXT PRIMARY KEY NOT NULL,
    tx_mode TEXT NOT NULL,
    pause_at_state TEXT NOT NULL,
    tx_delay_ms BIGINT NOT NULL DEFAULT 0,
    no_balance_check BOOLEAN NOT NULL DEFAULT FALSE,
    approval_quorum INTEGER NOT NULL DEFAULT 1,
    auto_decline_asset TEXT,
    auto_decline_amount TEXT,
    auto_decline_frozen TEXT,
    aml_action TEXT NOT NULL DEFAULT 'DENY'
);

CREATE TABLE IF NOT EXISTS vault_config_aml_blocked (
    vault_id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    address TEXT NOT NULL,
    PRIMARY KEY (vault_id, seq)
);

CREATE TABLE IF NOT EXISTS webhooks (
    id TEXT PRIMARY KEY NOT NULL,
    url TEXT NOT NULL,
    vault_id TEXT,
    filter_event_types BOOLEAN NOT NULL DEFAULT FALSE,
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMP NOT NULL
);

CREATE TABLE IF NOT EXISTS webhook_event_types (
    webhook_id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    event_type TEXT NOT NULL,
    PRIMARY KEY (webhook_id, seq)
);

CREATE TABLE IF NOT EXISTS webhook_deliveries (
    id TEXT PRIMARY KEY NOT NULL,
    webhook_id TEXT,
    url TEXT,
    vault_id TEXT NOT NULL,
    event_type TEXT NOT NULL,
    resource TEXT NOT NULL,
    status TEXT NOT NULL,
    http_status INTEGER,
    attempts INTEGER NOT NULL DEFAULT 0,
    signature_header TEXT NOT NULL,
    payload JSONB NOT NULL,
    error TEXT,
    created_at TIMESTAMP NOT NULL,
    delivered_at TIMESTAMP
);

CREATE TABLE IF NOT EXISTS fault_rules (
    id TEXT PRIMARY KEY NOT NULL,
    match_method TEXT,
    match_path_pattern TEXT,
    match_vault_id TEXT,
    match_wallet_id TEXT,
    match_asset TEXT,
    match_destination_address TEXT,
    match_filter_events BOOLEAN NOT NULL DEFAULT FALSE,
    action_kind TEXT NOT NULL,
    action_status INTEGER,
    action_code INTEGER,
    action_message TEXT,
    action_delay_ms BIGINT,
    action_tx_state TEXT,
    action_count INTEGER,
    remaining INTEGER,
    hits BIGINT NOT NULL DEFAULT 0,
    created_at TIMESTAMP NOT NULL
);

CREATE TABLE IF NOT EXISTS fault_rule_event_types (
    fault_rule_id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    event_type TEXT NOT NULL,
    PRIMARY KEY (fault_rule_id, seq)
);
