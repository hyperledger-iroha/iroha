# Custody findings

## Social reward funding and escrow obligations can share a balance

**Admission checked** on 2026-12-02 by `isi_findings::social_reward_funding_is_outside_initial_admission` in the shared checkout at `46bf38daa8`. The ordinary Initial executor refused the Twitter follow reward claim before it read or moved funds.

The default configuration assigns the same account to the viral reward pool and the viral
escrow. Both use the configured reward asset. The reward helper verifies the pool, asset,
binding and reward amount. The daily and campaign budgets limit reward expenditure. None of
those checks establishes how much of that pool's balance is already owed to open escrows.
See `crates/iroha_config/src/parameters/defaults.rs:4496`,
`crates/iroha_config/src/parameters/actual.rs:2456`,
`crates/iroha_core/src/smartcontracts/isi/social.rs:105` and
`crates/iroha_core/src/smartcontracts/isi/asset.rs:4396`.

`Iroha.Isi.Custody.Social.shared_pool_reserve_counterexample` proves a conditional result about
the balance model. If the shared source bucket exactly covers the sum owed on distinct pending
records, any positive reward debit to another account leaves that bucket short by the debit.
Its proof uses the successful transfer equation and shows that the outstanding rows are
unchanged. Full-handler reachability and the configuration of any deployed network are open.

Keep rewards in a separate balance and bind each escrow to its funding asset and balance scope.
Maintain the aggregate owed per custody bucket at creation, release and refund. Enforce that
floor in every debit path that can spend from the bucket, including fees. A configuration change
must preserve backing for existing obligations.

## FX rate conversion has a partial numeric constructor

The FX quote path checks for a positive oracle rate, then passes its mantissa and scale
to `Numeric::new`. That constructor panics when checked conversion reports an unsupported scale. The oracle
aggregation check establishes a common decimal scale across submissions. Equal scales do
not establish that the normalized rate fits the numeric type. If an authenticated observation
has a positive mantissa and an unrepresentable normalized scale, conversion can panic before
the settlement handler can return its ordinary validation error.

The model distinguishes constructor failure from quote refusal and exact conversion.
`Iroha.Isi.Custody.Settlement.Fx.constructorFailure_of_unrepresentable` proves the constructor
outcome for that class of observations. This is a boundary property of the pricing function.
No deployed feed or accepted transaction history was tested.

Use `Numeric::try_new` at the conversion site and map its error to the handler's invalid-price
error before multiplication. If feeds require representable values, enforce the same condition
at oracle admission. See `crates/iroha_core/src/smartcontracts/isi/settlement.rs:365`,
`crates/iroha_primitives/src/numeric.rs:521` and
`crates/iroha_data_model/src/oracle/mod.rs:2703`.
