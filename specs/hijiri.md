# Hijiri policy records

Hijiri defines bounded on-chain account-risk and fee-multiplier records. Its
portable data model, custom-parameter validation, and permission checks remain
available. The CBSI first-release retail fee schedule is specified in
`specs/retail_wallet_fees.md` and is priced from `ValidationFeePolicyV1`.
Hijiri records do not add a separate CBSI fee quote or signed payment marker.

## State and validation

`HijiriParametersV1` is stored under `iroha:hijiri_parameters_v1`. It contains
at most 256 ordered fee bands, a penalty cap, and a default account risk. Its
canonical payload is bounded to 64 KiB. At most one `HijiriAccountRiskV1`
custom parameter applies to a canonical `AccountId`; its reserved identifier
starts with `iroha:hijiri_account_risk_v1:` and its payload is bounded to 4 KiB.
Both records use digest-linked revision sequences. An account-risk successor
cannot change its embedded account identity.

Risk and multiplier values use unsigned Q16.16. Risk lies in `[0, 1]`; bands
have strictly increasing, nonzero upper bounds, and the last band ends at
exactly `1`. Multipliers and the penalty cap are at least `1`.
`SetParameter` applies the record-transition checks. Outside genesis, a
caller needs `CanSetHijiriParameters`; generic parameter-writing authority
does not grant that permission.

The neutral genesis parameter has revision 1, no predecessor, one band ending
at risk `1` with multiplier `1`, a penalty cap of `1`, and default risk `0`.
A missing account record remains distinct from an explicit record with that
same default risk.

## First-release boundary

CBSI payment admission, status, signed assessments, and immutable receipts use
the retail fee contract. Clients must not infer a current price or finality
proof from a raw Hijiri custom-parameter read. The portable observer, evidence,
and incentive types have no production ingestion, settlement, consensus, or
pricing owner in this release.

The canonical record types and hashing rules live in
`crates/iroha_data_model/src/hijiri/mod.rs`. Parameter transition validation
lives in `crates/iroha_core/src/smartcontracts/isi/world.rs`; permission
ownership is in the default executors and
`crates/iroha_executor_data_model/src/permission.rs`.
