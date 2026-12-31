# Safety records of the release before exclusion witnesses

Written by the encoder of commit `ffabf65e9a909f73d8d4c4fc6b230695ca48f27d`, a release whose records `before_exclusion.rs`
converts. The tool ran as an example of `iroha_sumeragi` inside a scratch checkout of exactly that commit, and that
release's own decoder read both records back. All keys come from public test labels and belong to no network.

- `fake-full`: every field present, with the simulator's hash and signatures and the key of seat 1 of
  `FakeValidators::new(4, 7, None)`. Seats 0 to 2 signed its certificates. The seat reserved a proposal and a Prepare at
  view 3 after a Prepare at view 1, and a timeout at view 4.
- `bls-idle`: an idle seat with the Iroha hash, as in production, and one timeout at view 43. The BLS-normal seed of its
  key is `TEST ONLY v2 safety record`. Its parent certificate carries simulator signatures.

Instance `11…11`, height 10.

| File | Bytes | SHA-256 |
|---|---|---|
| `bls-idle.record` | 605 | `05a63fec26a67e6e4a2b1264768ac9836170446f071c65b07ea6a0e44b094126` |
| `fake-full.record` | 2665 | `99da9afcf686732e00c5fd3f4f4f2a344920818b8b34d558a818dfbc0ef0f8e1` |
