import "@typespec/http";
import "./common.tsp";

using TypeSpec.Http;

namespace UtilaMockControl;

model TransitionTransactionRequest {
  state: TransactionState;
  hash?: string;
  blockNumber?: string;

  /** Error message recorded when transitioning to FAILED / MINED_FAILED / DECLINED. */
  error?: string;
}

model TransitionTransactionResponse {
  name: string;
  previousState: TransactionState;
  state: TransactionState;
  hash?: string;
  blockNumber?: string;
}

@route("/_test/transactions/{vaultId}/{transactionId}/transition")
interface TransactionsControl {
  @post
  transition(
    @path vaultId: string,
    @path transactionId: string,
    @body body: TransitionTransactionRequest,
  ): TransitionTransactionResponse | ControlError;
}
