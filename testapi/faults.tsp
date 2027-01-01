import "@typespec/http";
import "./common.tsp";

using TypeSpec.Http;

namespace UtilaMockControl;

/** Optional scoping criteria for when a fault rule fires. All set fields must match (AND). */
model FaultMatch {
  /** HTTP method filter (mainly for `http` faults). */
  method?: HttpMethod;

  @doc("Glob or prefix pattern against the request path, e.g. `/v2/vaults/*/transactions:initiate`.")
  pathPattern?: string;

  /** Restrict to a specific vault. */
  vaultId?: string;

  /** Restrict to a specific wallet. */
  walletId?: string;

  /** Restrict to a specific asset resource name or alias. */
  asset?: string;

  /** Restrict to transactions targeting this destination address. */
  destinationAddress?: string;

  /** Restrict to webhook deliveries of these event types. */
  eventTypes?: string[];
}

/** General HTTP error and/or latency fault. */
model HttpFaultAction {
  kind: "http";

  /** HTTP status code to return (e.g. 429, 503). Omit for delay-only fault. */
  status?: uint16;

  /** Optional gRPC/Utila error code in the response body. */
  code?: int32;
  message?: string;

  /** Artificial latency in milliseconds before responding. */
  delayMs?: uint64 = 0;
}

/** Force a matching transaction into a failure/terminal state (e.g. FAILED, MINED_FAILED, DECLINED, DECLINED_BY_AML_POLICY, DROPPED, EXPIRED). */
model TransactionOutcomeFaultAction {
  kind: "tx_outcome";
  state: TransactionState;
  error?: string;
}

/** Hold a matching transaction in a specific intermediate state (even when vault txMode is `auto`). */
model TransactionStallFaultAction {
  kind: "tx_stall";
  atState: TransactionState;
}

/** Reject authentication with 401 Unauthenticated (useful for testing JWT refresh even in permissive mode). */
model AuthRejectFaultAction {
  kind: "auth_reject";
  message?: string;
}

/** Drop outbound webhook delivery without sending HTTP POST (recorded with status `dropped`; tests polling fallback). */
model WebhookDropFaultAction {
  kind: "webhook_drop";
}

/** Delay outbound webhook delivery (tests out-of-order or slow webhook handling). */
model WebhookDelayFaultAction {
  kind: "webhook_delay";
  delayMs: uint64;
}

/** Deliver the same webhook event multiple times (tests consumer idempotency). */
model WebhookDuplicateFaultAction {
  kind: "webhook_duplicate";

  /** Total deliveries to send (e.g. 2 sends the event twice). */
  count: uint32 = 2;
}

/** Corrupt the `X-Utila-Signature` header (tests webhook signature verification rejection). */
model WebhookBadSignatureFaultAction {
  kind: "webhook_bad_signature";
}

@discriminated(#{ envelope: "none", discriminatorPropertyName: "kind" })
union FaultAction {
  http: HttpFaultAction,
  tx_outcome: TransactionOutcomeFaultAction,
  tx_stall: TransactionStallFaultAction,
  auth_reject: AuthRejectFaultAction,
  webhook_drop: WebhookDropFaultAction,
  webhook_delay: WebhookDelayFaultAction,
  webhook_duplicate: WebhookDuplicateFaultAction,
  webhook_bad_signature: WebhookBadSignatureFaultAction,
}

model CreateFaultRequest {
  /** Which requests, transactions, or webhooks this fault applies to. */
  match: FaultMatch;

  /** What fault to inject when `match` hits. */
  action: FaultAction;

  /** Number of matching events to affect; omit for unlimited until deleted. */
  remaining?: uint32;
}

model FaultRule {
  id: string;
  match: FaultMatch;
  action: FaultAction;
  remaining?: uint32;
  hits: uint64;
  createdAt: utcDateTime;
}

@route("/_test/faults")
interface Faults {
  @post
  create(@body body: CreateFaultRequest): {
    @statusCode statusCode: 201;
    @body body: FaultRule;
  } | ControlError;

  @get
  list(): {
    faults: FaultRule[];
  };

  @delete
  clearAll(): {
    @statusCode statusCode: 204;
  };

  @route("/{id}")
  @delete
  remove(@path id: string): {
    @statusCode statusCode: 204;
  } | ControlError;
}
