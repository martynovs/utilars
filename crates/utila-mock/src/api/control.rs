//! Control-plane domain types and [`apply_seed`] helper (used by the generated `/_test/*`
//! router in [`crate::api::control_generated`], [`crate::TestServer`], and the CLI `--seed` flag).

use serde::{Deserialize, Serialize};
use utilars::wire::V2TransactionStateEnum;
use utilars::{AddressId, AssetId, VaultId, WalletAddressRef, WalletId, WalletRef};
use uuid::Uuid;

use crate::api::v2::wallets::{upsert_wallet_addresses, AddressSeedSpec};
use crate::api::ApiErr;
use crate::config::{AssetAmount, ConfigPatch};
use crate::db::catalog::{AssetRecord, NetworkRecord};
use crate::db::{VaultRow, WalletRow};
use crate::engine::ledger::{mutate_external_balance, mutate_wallet_balance, BalanceMutationMode};
use crate::engine::Engine;
use crate::webhooks::CreateWebhookRequest;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeedWalletAddress {
    pub network: String,
    #[serde(default)]
    pub address: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeedWallet {
    #[serde(default)]
    pub id: Option<WalletId>,
    pub display_name: String,
    #[serde(default)]
    pub external: bool,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub networks: Vec<String>,
    #[serde(default)]
    pub addresses: Vec<SeedWalletAddress>,
    #[serde(default)]
    pub balances: Vec<AssetAmount>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeedVault {
    #[serde(default)]
    pub id: Option<VaultId>,
    pub display_name: String,
    #[serde(default)]
    pub wallets: Vec<SeedWallet>,
    #[serde(default)]
    pub config: Option<ConfigPatch>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeedExternalBalance {
    pub address: String,
    pub balances: Vec<AssetAmount>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeedRequest {
    #[serde(default)]
    pub networks: Vec<NetworkRecord>,
    #[serde(default)]
    pub assets: Vec<AssetRecord>,
    #[serde(default)]
    pub vaults: Vec<SeedVault>,
    #[serde(default)]
    pub external_balances: Vec<SeedExternalBalance>,
    #[serde(default)]
    pub webhooks: Vec<CreateWebhookRequest>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeededAddress {
    pub id: AddressId,
    pub name: String,
    pub network: String,
    pub address: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeededWallet {
    pub id: WalletId,
    pub name: String,
    pub external: bool,
    pub addresses: Vec<SeededAddress>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeededVault {
    pub id: VaultId,
    pub name: String,
    pub wallets: Vec<SeededWallet>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeedResponse {
    pub vaults: Vec<SeededVault>,
    pub webhook_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MutateBalanceRequest {
    pub mode: BalanceMutationMode,
    pub vault_id: VaultId,
    pub wallet_id: WalletId,
    #[serde(default)]
    pub address_id: Option<AddressId>,
    pub asset: AssetId,
    pub amount: String,
    #[serde(default)]
    pub frozen: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransitionRequest {
    pub state: V2TransactionStateEnum,
    #[serde(default)]
    pub hash: Option<String>,
    #[serde(default)]
    pub block_number: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetExternalBalancesRequest {
    #[serde(default)]
    pub mode: BalanceMutationMode,
    pub balances: Vec<AssetAmount>,
}

/// Apply a [`SeedRequest`] directly against an [`Engine`] (used by HTTP `/_test/seed`,
/// `TestServer::seed`, and CLI `--seed`).
pub async fn apply_seed(engine: &Engine, req: &SeedRequest) -> Result<SeedResponse, ApiErr> {
    let now = engine.clock.now_utc();
    for net in &req.networks {
        engine.store.upsert_network(net).await?;
    }
    for asset in &req.assets {
        engine.store.upsert_asset(asset).await?;
    }

    let mut vaults = Vec::with_capacity(req.vaults.len());
    for sv in &req.vaults {
        vaults.push(seed_vault(engine, sv, now).await?);
    }

    for ext in &req.external_balances {
        for b in &ext.balances {
            let _ = mutate_external_balance(
                &engine.store,
                &ext.address,
                &b.asset,
                BalanceMutationMode::Set,
                &b.amount,
                b.frozen.as_deref(),
            )
            .await?;
        }
    }

    let mut webhook_ids = Vec::with_capacity(req.webhooks.len());
    for wh in &req.webhooks {
        let created = engine.webhooks.add_target(wh.clone(), &engine.clock).await;
        webhook_ids.push(created.id);
    }

    Ok(SeedResponse {
        vaults,
        webhook_ids,
    })
}

async fn seed_vault(
    engine: &Engine,
    sv: &SeedVault,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<SeededVault, ApiErr> {
    let vid = sv
        .id
        .clone()
        .unwrap_or_else(|| VaultId::new(Uuid::new_v4().simple().to_string()));
    engine
        .store
        .upsert_vault(&VaultRow {
            id: vid.clone(),
            display_name: sv.display_name.clone(),
            created_at: now,
        })
        .await?;

    if let Some(patch) = &sv.config {
        let mut p = patch.clone();
        p.vault_id = Some(vid.clone());
        let _ = engine.patch_config(&p).await?;
    }

    let mut wallets = Vec::with_capacity(sv.wallets.len());
    for sw in &sv.wallets {
        wallets.push(seed_wallet(engine, &vid, sw, now).await?);
    }
    Ok(SeededVault {
        name: vid.resource_name(),
        id: vid,
        wallets,
    })
}

async fn seed_wallet(
    engine: &Engine,
    vid: &VaultId,
    sw: &SeedWallet,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<SeededWallet, ApiErr> {
    let wid = sw
        .id
        .clone()
        .unwrap_or_else(|| WalletId::new(Uuid::new_v4().simple().to_string()));
    engine
        .store
        .upsert_wallet(&WalletRow {
            vault_id: vid.clone(),
            id: wid.clone(),
            display_name: sw.display_name.clone(),
            external: sw.external,
            archived: sw.archived,
            networks: sw.networks.clone(),
            created_at: now,
        })
        .await?;

    let addr_specs: Vec<AddressSeedSpec> = if sw.addresses.is_empty() {
        sw.networks
            .iter()
            .map(|n| AddressSeedSpec {
                network: n.clone(),
                address: None,
                display_name: None,
            })
            .collect()
    } else {
        sw.addresses
            .iter()
            .map(|sa| AddressSeedSpec {
                network: sa.network.clone(),
                address: sa.address.clone(),
                display_name: sa.display_name.clone(),
            })
            .collect()
    };

    let addr_rows = upsert_wallet_addresses(engine, vid, &wid, &addr_specs, now).await?;
    let addrs = addr_rows
        .into_iter()
        .map(|row| SeededAddress {
            name: WalletAddressRef::resource_name(vid, &wid, &row.id),
            id: row.id,
            network: row.network,
            address: row.address,
        })
        .collect();

    for bal in &sw.balances {
        let _ = mutate_wallet_balance(
            &engine.store,
            BalanceMutationMode::Set,
            vid,
            &wid,
            "",
            &bal.asset,
            &bal.amount,
            bal.frozen.as_deref(),
        )
        .await?;
    }

    Ok(SeededWallet {
        name: WalletRef::resource_name(vid, &wid),
        id: wid,
        external: sw.external,
        addresses: addrs,
    })
}
