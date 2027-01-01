import "@typespec/http";
import "./common.tsp";

using TypeSpec.Http;

namespace UtilaMockControl;

model AmlRules {
  /** On-chain addresses that trigger AML screening action. */
  blockedAddresses?: string[];
  action?: AmlAction = AmlAction.DENY;
}

model RuntimeConfig {
  /** Present when returning vault-scoped config; omitted for global defaults. */
  vaultId?: string;
  txMode: TxMode;
  txDelayMs: uint64;
  pauseAtState: TransactionState;
  noBalanceCheck: boolean;
  approvalQuorum: uint32;
  autoDeclineAbove?: AssetAmount;
  amlRules: AmlRules;
}

model ConfigPatch {
  /** Omit to update global defaults; set to override for a specific vault. */
  vaultId?: string;
  txMode?: TxMode;
  txDelayMs?: uint64;
  pauseAtState?: TransactionState;
  noBalanceCheck?: boolean;
  approvalQuorum?: uint32;

  /** Set to `null` to clear an existing threshold. */
  autoDeclineAbove?: AssetAmount | null;
  amlRules?: AmlRules;
}

@route("/_test/config")
interface Config {
  @get
  get(@query vaultId?: string): RuntimeConfig | ControlError;

  @patch
  update(@body patch: ConfigPatch): RuntimeConfig | ControlError;
}
