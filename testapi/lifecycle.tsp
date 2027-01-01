import "@typespec/http";
import "./common.tsp";
import "./config.tsp";
import "./webhooks.tsp";

using TypeSpec.Http;

namespace UtilaMockControl;

model HealthResponse {
  status: "ok";
}

model ServerInfo {
  version: string;
  dbBackend: DbBackend;
  txMode: TxMode;
  strictAuth: boolean;

  /** PEM-encoded RSA-4096 public key used to verify outbound `X-Utila-Signature` headers. */
  webhookPublicKeyPem: string;
}

model SeedWalletAddress {
  network: string;

  /** Optional explicit on-chain address; generated deterministically if omitted. */
  address?: string;

  displayName?: string;
}

model SeedWallet {
  /** Optional explicit wallet ID; generated if omitted. */
  id?: string;
  displayName: string;

  /** Marks a non-custodial / watch-only wallet (`v2Wallet.external`). */
  external?: boolean = false;
  archived?: boolean = false;
  networks?: string[];
  addresses?: SeedWalletAddress[];
  balances?: AssetAmount[];
}

model SeedVault {
  /** Optional explicit vault ID; generated if omitted. */
  id?: string;
  displayName: string;
  wallets?: SeedWallet[];
  config?: ConfigPatch;
}

model SeedExternalBalance {
  address: string;
  balances: AssetAmount[];
}

model SeedRequest {
  networks?: SeedNetwork[];
  assets?: SeedAsset[];
  vaults?: SeedVault[];
  externalBalances?: SeedExternalBalance[];
  webhooks?: CreateWebhookRequest[];
}

model SeededWallet {
  id: string;
  name: string;
  external: boolean;
  addresses: {
    id: string;
    name: string;
    network: string;
    address: string;
  }[];
}

model SeededVault {
  id: string;
  name: string;
  wallets: SeededWallet[];
}

model SeedResponse {
  vaults: SeededVault[];
  webhookIds: string[];
}

model ResetResponse {
  reset: true;
  reseeded: boolean;
}

@route("/healthz")
interface Health {
  @get
  check(): HealthResponse;
}

@route("/_test")
interface Lifecycle {
  @route("/info")
  @get
  info(): ServerInfo;

  @route("/reset")
  @post
  reset(@query reseed?: boolean): ResetResponse | ControlError;

  @route("/seed")
  @post
  seed(@body body: SeedRequest): {
    @statusCode statusCode: 201;
    @body body: SeedResponse;
  } | ControlError;
}
