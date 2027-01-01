import "@typespec/http";
import "./common.tsp";

using TypeSpec.Http;

namespace UtilaMockControl;

model CreateWebhookRequest {
  url: url;

  /** Optional vault scope; omit to receive events from all vaults. */
  vaultId?: string;

  /** Optional event type filter, e.g. `["TRANSACTION_CREATED", "TRANSACTION_STATE_UPDATED"]`. */
  eventTypes?: string[];
  enabled?: boolean = true;
}

model WebhookTarget {
  id: string;
  url: url;
  vaultId?: string;
  eventTypes?: string[];
  enabled: boolean;
  createdAt: utcDateTime;
}

model WebhookDelivery {
  id: string;
  webhookId?: string;
  url?: url;
  vaultId: string;
  eventType: string;
  resource: string;
  status: WebhookDeliveryStatus;
  httpStatus?: uint16;
  attempts: uint32;
  signatureHeader: string;
  payload: Record<unknown>;
  error?: string;
  createdAt: utcDateTime;
  deliveredAt?: utcDateTime;
}

@route("/_test/webhooks")
interface Webhooks {
  @post
  create(@body body: CreateWebhookRequest): {
    @statusCode statusCode: 201;
    @body body: WebhookTarget;
  } | ControlError;

  @get
  list(): {
    webhooks: WebhookTarget[];
  };

  @route("/{id}")
  @delete
  remove(@path id: string): {
    @statusCode statusCode: 204;
  } | ControlError;

  @route("/deliveries")
  @get
  listDeliveries(
    @query vaultId?: string,
    @query eventType?: string,
    @query resource?: string,
    @query status?: WebhookDeliveryStatus,
  ): {
    deliveries: WebhookDelivery[];
  } | ControlError;

  @route("/deliveries/{id}/replay")
  @post
  replayDelivery(@path id: string): WebhookDelivery | ControlError;
}
