# Spec Delta

## ADDED Requirements

### Requirement: Custom HTTP client injection on UtilaClientBuilder
`UtilaClientBuilder` SHALL provide an `http_client(reqwest::Client)` method allowing callers to supply a pre-configured `reqwest::Client` (e.g. bound to a Unix domain socket via `reqwest::ClientBuilder::unix_socket`, custom TLS roots, or a proxy), and `utilars` SHALL re-export `reqwest` (`pub use reqwest;`) so callers use the matching version. Combining `http_client` with `timeout` or `connect_timeout` on `UtilaClientBuilder` SHALL return `ApiError::Config` from `build()`.

#### Scenario: Caller injects a Unix-socket reqwest::Client
- **WHEN** a test builds a `reqwest::Client` with `.unix_socket(socket_path)` and passes it to `UtilaClient::builder().base_url("http://localhost").http_client(client)` (using `http://` so TLS is not initiated over plaintext UDS)
- **THEN** all `UtilaClient` requests route over the Unix domain socket with no TCP connections

#### Scenario: Combining http_client with builder timeout returns config error
- **WHEN** a caller sets both `.http_client(client)` and `.timeout(Duration::from_secs(5))` on `UtilaClientBuilder`
- **THEN** `build()` returns `Err(ApiError::Config(_))`
