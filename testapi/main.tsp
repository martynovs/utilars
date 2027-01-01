import "@typespec/http";
import "./common.tsp";
import "./lifecycle.tsp";
import "./config.tsp";
import "./balances.tsp";
import "./transactions.tsp";
import "./external.tsp";
import "./webhooks.tsp";
import "./faults.tsp";

using TypeSpec.Http;

/**
 * Control plane API for `utila-mock` — a local/CI test server emulating the Utila v2 API.
 *
 * All `/_test/*` endpoints bypass Utila Bearer/JWT auth and let test suites seed isolated
 * fixtures, tune lifecycle/policy/AML behavior, simulate external deposits/withdrawals,
 * inspect signed webhook deliveries, and inject HTTP and domain faults.
 */
@service(#{ title: "Utila Mock Control API" })
namespace UtilaMockControl;
