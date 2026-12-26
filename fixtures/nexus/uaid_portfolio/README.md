# UAID portfolio fixture

[`global_default_portfolio.json`](global_default_portfolio.json) records the
response to `GET /v1/accounts/uaid:{hex}/portfolio` for a single account in
the `universal` data space with two asset positions.

The [portfolio test](../../../crates/iroha_torii/tests/accounts_portfolio.rs)
seeds the in-process router, checks for HTTP 200 and compares the parsed
response with the checked-in JSON. Run it from the repository root.

```sh
cargo test -p iroha_torii --features test-fixtures --test torii_core_routes \
  accounts_portfolio::accounts_portfolio_snapshot_matches_fixture -- --exact
```

The test only compares values. If the response contract changes, review the
seeded data and update the fixture alongside the implementation.
