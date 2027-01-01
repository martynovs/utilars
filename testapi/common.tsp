import "@typespec/http";

using TypeSpec.Http;

namespace UtilaMockControl;

enum TxMode {
  /** Transactions automatically progress to CONFIRMED (immediately or after txDelayMs). */
  auto,

  /** Transactions pause at pauseAtState until advanced via Utila API or /transition. */
  manual,
}

enum DbBackend {
  memory,
  sqlite,
  postgres,
}

enum BalanceMutationMode {
  set,
  credit,
  debit,
}

enum AmlAction {
  DENY,
  ALLOW,
  ALERT,
}

enum TransactionState {
  AWAITING_APPROVAL,
  AWAITING_AML_POLICY_CHECK,
  DECLINED_BY_AML_POLICY,
  AWAITING_POLICY_CHECK,
  AWAITING_SIGNATURE,
  SIGNED,
  AWAITING_PUBLISH,
  PUBLISHED,
  MINED,
  MINED_FAILED,
  FAILED,
  DECLINED,
  CANCELED,
  DROPPED,
  CONFIRMED,
  EXPIRED,
  AWAITING_BUNDLE_APPROVAL,
}

enum WebhookDeliveryStatus {
  delivered,
  failed,
  dropped,
  recorded,
}

enum HttpMethod {
  GET,
  POST,
  PUT,
  PATCH,
  DELETE,
}

model ControlErrorBody {
  code: string;
  message: string;
  details?: Record<unknown>;
}

@error
model ControlError {
  @statusCode statusCode: 400 | 404 | 409 | 412 | 500;
  @body body: ControlErrorBody;
}

model AssetAmount {
  /** Asset resource name or alias, e.g. `assets/native.ethereum-mainnet` or `assets/erc20.ethereum-mainnet.usdc`. */
  asset: string;

  /** Human-readable decimal amount in display units, e.g. `"10.5"`. */
  amount: string;

  /** Optional frozen decimal amount. */
  frozen?: string;
}

model SeedAsset {
  id: string;
  displayName: string;
  symbol: string;
  network: string;
  decimals: int32;
  contractAddress?: string;
}

model SeedNetwork {
  id: string;
  displayName: string;
  family: string;
  testnet?: boolean = false;
  caip2?: string;
}
