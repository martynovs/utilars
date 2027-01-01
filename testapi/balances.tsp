import "@typespec/http";
import "./common.tsp";

using TypeSpec.Http;

namespace UtilaMockControl;

model MutateBalanceRequest {
  mode: BalanceMutationMode;
  vaultId: string;
  walletId: string;
  addressId?: string;
  asset: string;
  amount: string;
  frozen?: string;
}

model BalanceRecord {
  vaultId: string;
  walletId: string;
  addressId?: string;
  asset: string;
  amount: string;
  frozen: string;
}

model SeedUtxoRequest {
  vaultId: string;
  walletId: string;
  addressId: string;
  network: string;
  txHash: string;
  vout: uint32;
  value: string;
  scriptType?: string;
  confirmations?: uint32 = 6;
}

@route("/_test/balances")
interface Balances {
  @put
  mutate(@body body: MutateBalanceRequest): BalanceRecord | ControlError;
}

@route("/_test/utxos")
interface Utxos {
  @post
  create(@body body: SeedUtxoRequest): {
    @statusCode statusCode: 201;
    @body body: SeedUtxoRequest;
  } | ControlError;
}

@route("/_test/assets")
interface Assets {
  @post
  create(@body body: SeedAsset): {
    @statusCode statusCode: 201;
    @body body: SeedAsset;
  } | ControlError;
}

@route("/_test/networks")
interface Networks {
  @post
  create(@body body: SeedNetwork): {
    @statusCode statusCode: 201;
    @body body: SeedNetwork;
  } | ControlError;
}
