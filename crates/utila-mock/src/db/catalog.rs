//! Default pre-seeded Utila networks and assets catalog.

use serde::{Deserialize, Serialize};
use utilars::{AssetId, NetworkId};

/// Network definition stored in `networks`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkRecord {
    pub id: NetworkId,
    pub display_name: String,
    pub family: String,
    #[serde(default)]
    pub testnet: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caip2: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_contract_address: Option<String>,
}

/// Asset definition stored in `assets`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetRecord {
    pub id: AssetId,
    pub display_name: String,
    pub symbol: String,
    pub network: String,
    pub decimals: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract_address: Option<String>,
}

/// Built-in networks seeded on startup and after `POST /_test/reset?reseed=true`.
pub fn default_networks() -> Vec<NetworkRecord> {
    vec![
        NetworkRecord {
            id: NetworkId::ETHEREUM_MAINNET,
            display_name: "Ethereum".into(),
            family: "EVM".into(),
            testnet: false,
            caip2: Some("eip155:1".into()),
            batch_contract_address: Some("0x000000000000000000000000000000000000ba7c".into()),
        },
        NetworkRecord {
            id: NetworkId::ETHEREUM_SEPOLIA,
            display_name: "Ethereum Sepolia".into(),
            family: "EVM".into(),
            testnet: true,
            caip2: Some("eip155:11155111".into()),
            batch_contract_address: Some("0x000000000000000000000000000000000000ba7c".into()),
        },
        NetworkRecord {
            id: NetworkId::BITCOIN_MAINNET,
            display_name: "Bitcoin".into(),
            family: "BITCOIN".into(),
            testnet: false,
            caip2: Some("bip122:000000000019d6689c085ae165831e93".into()),
            batch_contract_address: None,
        },
        NetworkRecord {
            id: NetworkId::BITCOIN_TESTNET,
            display_name: "Bitcoin Testnet".into(),
            family: "BITCOIN".into(),
            testnet: true,
            caip2: Some("bip122:000000000933ea01ad0ee984209779ba".into()),
            batch_contract_address: None,
        },
        NetworkRecord {
            id: NetworkId::SOLANA_MAINNET,
            display_name: "Solana".into(),
            family: "SOLANA".into(),
            testnet: false,
            caip2: Some("solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp".into()),
            batch_contract_address: None,
        },
        NetworkRecord {
            id: NetworkId::TRON_MAINNET,
            display_name: "Tron".into(),
            family: "TRON".into(),
            testnet: false,
            caip2: Some("tron:0x2b6653dc".into()),
            batch_contract_address: None,
        },
    ]
}

/// Built-in assets seeded on startup and after `POST /_test/reset?reseed=true`.
pub fn default_assets() -> Vec<AssetRecord> {
    vec![
        AssetRecord {
            id: AssetId::ETH,
            display_name: "Ether".into(),
            symbol: "ETH".into(),
            network: NetworkId::ETHEREUM_MAINNET.resource_name(),
            decimals: 18,
            contract_address: None,
        },
        AssetRecord {
            id: AssetId::USDC_ETHEREUM,
            display_name: "USD Coin".into(),
            symbol: "USDC".into(),
            network: NetworkId::ETHEREUM_MAINNET.resource_name(),
            decimals: 6,
            contract_address: Some("0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48".into()),
        },
        AssetRecord {
            id: AssetId::USDT_ETHEREUM,
            display_name: "Tether USD".into(),
            symbol: "USDT".into(),
            network: NetworkId::ETHEREUM_MAINNET.resource_name(),
            decimals: 6,
            contract_address: Some("0xdac17f958d2ee523a2206206994597c13d831ec7".into()),
        },
        AssetRecord {
            id: AssetId::ETH_SEPOLIA,
            display_name: "Sepolia Ether".into(),
            symbol: "ETH".into(),
            network: NetworkId::ETHEREUM_SEPOLIA.resource_name(),
            decimals: 18,
            contract_address: None,
        },
        AssetRecord {
            id: AssetId::BTC,
            display_name: "Bitcoin".into(),
            symbol: "BTC".into(),
            network: NetworkId::BITCOIN_MAINNET.resource_name(),
            decimals: 8,
            contract_address: None,
        },
        AssetRecord {
            id: AssetId::BTC_TESTNET,
            display_name: "Bitcoin Testnet".into(),
            symbol: "tBTC".into(),
            network: NetworkId::BITCOIN_TESTNET.resource_name(),
            decimals: 8,
            contract_address: None,
        },
        AssetRecord {
            id: AssetId::SOL,
            display_name: "Solana".into(),
            symbol: "SOL".into(),
            network: NetworkId::SOLANA_MAINNET.resource_name(),
            decimals: 9,
            contract_address: None,
        },
        AssetRecord {
            id: AssetId::USDC_SOLANA,
            display_name: "USD Coin (Solana)".into(),
            symbol: "USDC".into(),
            network: NetworkId::SOLANA_MAINNET.resource_name(),
            decimals: 6,
            contract_address: Some("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v".into()),
        },
        AssetRecord {
            id: AssetId::TRX,
            display_name: "Tron".into(),
            symbol: "TRX".into(),
            network: NetworkId::TRON_MAINNET.resource_name(),
            decimals: 6,
            contract_address: None,
        },
        AssetRecord {
            id: AssetId::USDT_TRON,
            display_name: "Tether USD (Tron)".into(),
            symbol: "USDT".into(),
            network: NetworkId::TRON_MAINNET.resource_name(),
            decimals: 6,
            contract_address: Some("TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t".into()),
        },
    ]
}

/// Normalize an asset resource name or bare id to its bare id (`assets/foo` -> `foo`).
pub fn bare_asset_id(asset: &str) -> &str {
    asset.strip_prefix("assets/").unwrap_or(asset)
}

/// Normalize a network resource name or bare id to its bare id (`networks/foo` -> `foo`).
pub fn bare_network_id(network: &str) -> &str {
    network.strip_prefix("networks/").unwrap_or(network)
}
