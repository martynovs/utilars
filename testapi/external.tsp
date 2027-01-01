import "@typespec/http";
import "./common.tsp";

using TypeSpec.Http;

namespace UtilaMockControl;

model ExternalTransferRequest {
  /** External sender on-chain address (outside Utila). */
  fromAddress: string;

  /** Destination Utila wallet address (or tracked external address). */
  toAddress: string;

  /** Asset resource name or alias. */
  asset: string;

  /** Decimal amount in display units. */
  amount: string;

  /** Optional explicit on-chain tx hash; generated deterministically if omitted. */
  txHash?: string;

  /** Optional memo / destination tag. */
  memo?: string;

  /** Optional target state; defaults to the receiving vault's configured txMode. */
  targetState?: TransactionState;
}

model ExternalTransferResponse {
  /** Created INCOMING transaction resource name, if toAddress belongs to a Utila vault. */
  transactionName?: string;
  state: TransactionState;
  txHash: string;
}

model ExternalAddressBalances {
  address: string;
  balances: AssetAmount[];
}

model SetExternalBalancesRequest {
  mode?: BalanceMutationMode = BalanceMutationMode.set;
  balances: AssetAmount[];
}

@route("/_test/external")
interface ExternalCounterparties {
  @route("/transfer")
  @post
  transfer(@body body: ExternalTransferRequest): {
    @statusCode statusCode: 201;
    @body body: ExternalTransferResponse;
  } | ControlError;

  @route("/balances/{address}")
  @get
  getBalances(@path address: string): ExternalAddressBalances | ControlError;

  @route("/balances/{address}")
  @put
  setBalances(
    @path address: string,
    @body body: SetExternalBalancesRequest,
  ): ExternalAddressBalances | ControlError;
}
