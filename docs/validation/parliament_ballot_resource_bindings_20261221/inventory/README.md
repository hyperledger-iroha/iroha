# Parliament V1 source inventory and cold measurements

These engineering observations use the modified
`b09a7e03ad3ae4425eb5e1668ce358a730956f9c` checkout.
The [source list](runtime.sha256) covers 166 accounting inputs.
The lockfile adds dependencies to `iroha_adoption_import`. The Norito
JSON schema module moved out of `lib.rs`. Neither change alters the
ballot wire or proof arithmetic. The [sampler](ideal_sampler_accounting/receipt.json)
and [oracle](oracle_log_circuit/receipt.json) records bind the new source
identities and still refuse qualification.

The [timing record](cold.json) retains the six mined input identities,
all canonical and standalone verification times and the build digests.
The cold runner checked 2,687 local inputs per mode and the reported Cargo
features. Build records are unsigned. See the
[worker instructions](../../../../crates/iroha_parliament_ballot/examples/canonical_resource_probe/README.md)
and the [preceding campaign](../README.md) for the procedure. Its two
release misses of 318.512 and 280.761 ms remain part of the evidence.

## Observed maxima on a shared M1 Ultra

The pairs below show valid and late-invalid maxima in milliseconds.
The release worker ran 31 fresh processes per fixed input with ordinary
OS caches. The standalone runs decoded cold inputs in a warm process.
The release build and three runs of the ThinLTO deploy binary used the
same 124 distinct proofs and retry counts.

| Input | Canonical release | Standalone release | Standalone deploy |
|---|---:|---:|---:|
| Registration | — | 96.307 / 128.923 | 98.806 / 107.093 |
| 3 seats | 99.814 / 97.097 | 98.719 / 91.083 | 360.967 / 277.611 |
| 500 seats | 94.053 / 111.657 | 99.135 / 97.707 | 252.817 / 271.913 |
| 1,000 seats | 122.025 / 107.387 | 89.901 / 87.516 | 385.484 / 315.825 |

The 186 canonical calls had a median of 85.410 ms and p95 of
99.814 ms. The longest supervised interval was
149.714 ms. The six portable verification controls
took 443.433 to 630.628 ms. The highest observed
routed block end was 6,291,456 bytes. The [charged standalone
comparison](charged-peaks.json) checks 120 controls. A separate set of 248
fresh standalone processes took at most 164.233 ms including launch.

| Accelerated sample set | Observations | At or above 250 ms |
|---|---:|---:|
| Canonical verification | 186 | 0 |
| Charged standalone process | 248 | 0 |
| Standalone release | 248 | 0 |
| Standalone deploy | 744 | 14 |

**The combined timing check fails.** Deploy maxima in run order were
133.758, 306.343 and 385.484 ms. The individual runs had zero, three and
eleven misses. Elapsed times for those entire processes were 40.80, 48.85
and 72.12 seconds. User plus system CPU times were 38.17, 39.08 and 40.42
seconds. These whole-run measurements include proof generation. They
cannot determine what delayed an individual call. In the separate
55-control campaign the longest accelerated original took 298.589 ms
including launch. Those controls did not time verification separately.

These finite runs cannot establish a worst-case deadline. The compiled
provider and exceptional costs, all-input allocation lifetimes, native
stack, TLS and direct system allocations remain open. Physical validator
and phone trials and independent review are outstanding. The
[resource checker](../../../../scripts/check_parliament_ballot_resource_accounting.py)
still refuses `--require-complete`. No production authority follows.
