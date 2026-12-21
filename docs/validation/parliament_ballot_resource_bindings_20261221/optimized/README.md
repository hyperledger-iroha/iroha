# Parliament V1 verifier measurements

The candidate writes complete eight-block AES batches into their output
buffer and copies only the short tail. It transposes eight columns and
eight rows at a time. The degree checks and field additions can inline
across crate boundaries. Marked operands keep their first computed degree
error without recomputing it. Counter order, provider calls, erasure of scratch,
proof bytes and budgets are unchanged. The [source list](runtime.sha256)
covers 175 accounting inputs. This run used
`36aad3b5af3edbbc9d5c11c9daba30a9354681d7` with local changes.
The [receipt](cold.json) identifies the overlay, build commands, compiler,
source digests and public fixtures. Source and feature assertions are
unsigned engineering evidence.

## Repeating the missed calls

The [preceding run](../inventory/README.md) had 14 deploy misses. The new
runs repeated all 124 distinct proofs, sample indices and retry counts.
The receipt binds the identities and lists the old and new values for
each missed position. All 14 met the requested strict limit on replay.
The slowest took 66.801 ms.

The [intermediate build](intermediate/cold.json) changed only the AES
buffer handling and transpose. It recovered all 14 calls but had one new
miss at 253.651 ms on a valid three-seat vote in run 2. The final build
took 82.937 ms at that same position. The intermediate
observation remains a failure for that build.

The control binary came from the original deploy build. Both programs
ran three times on a shared Apple M1 Ultra with normal OS caches. Each
run measured 248 fresh-input calls in one process, including registration
and both valid and late-invalid votes. Runs occurred in order of control 1,
candidate 1, candidate 2, control 2, control 3, candidate 3. The table
uses milliseconds except for the last column.

| Run | Control median | Candidate median | Control max | Candidate max | Misses, control / candidate |
|---|---:|---:|---:|---:|---:|
| 1 | 70.330 | 54.978 | 77.694 | 61.483 | 0 / 0 |
| 2 | 71.261 | 57.404 | 117.563 | 132.695 | 0 / 0 |
| 3 | 71.054 | 56.221 | 102.002 | 128.808 | 0 / 0 |

The candidate had a lower median in every pair and a higher maximum
in two pairs. The control also met the deadline on this run. The code
changes alone cannot explain the disappearance of every miss.

## Candidate observations

All 1,426 accelerated samples in this campaign met the local timing target.
Every accelerated verification is judged against an exclusive 250 ms
limit. A valid and late-invalid maximum in ms is shown for each input.
The canonical release worker starts a new supervised process for every
call. The standalone release and deploy examples decode fresh inputs
inside a warm process.

| Input | Canonical release | Standalone release | Standalone deploy |
|---|---:|---:|---:|
| Registration | — | 50.590 / 52.885 | 122.304 / 121.625 |
| 3 seats | 93.653 / 84.299 | 98.546 / 146.188 | 113.696 / 92.744 |
| 500 seats | 95.935 / 92.793 | 68.070 / 69.271 | 128.808 / 132.695 |
| 1,000 seats | 109.253 / 114.129 | 91.167 / 78.785 | 100.561 / 88.622 |

| Accelerated sample set | Observations | At or above 250 ms |
|---|---:|---:|
| Canonical verification | 186 | 0 |
| Charged standalone process | 248 | 0 |
| Standalone release | 248 | 0 |
| Standalone deploy | 744 | 0 |

The six canonical fixtures were reverified with their original 28-bit
stamps. The median was 69.764 ms and p95 was 91.685 ms.
The longest supervised interval was 142.524 ms.
The maximum occupied block end was 6,291,456 bytes. The separate
55-control campaign did not isolate verification time. Its longest
accelerated original took 309.747 ms including launch. Portable verification
controls took 882.812 to 1305.921 ms. The 248 standalone
fresh processes took at most 89.004 ms including launch.

## Compiled worker observations

The [provider comparison](worker-provider.json) checks four release
images against 92 source inputs each. It checks the constructor's selected
table entries, branch instructions, direct targets and all eight nonempty
slice lengths. A maximum candidate vote has 356,584 encryption calls.
Under the assumed ARM AES dispatch, the selected path visits 38,509,408
AESE and 35,758,736 AESMC instructions. Under portable dispatch it calls
the four-block fixslice routine 706,769 times. Each path includes 15,440,520
instructions in the fill routine and 73,508,986 in the normal provider
destructor. Each count applies only to its named region. Runtime dispatch,
key expansion, native copies, exceptional paths and time remain separate.

The [TLS measurement](worker-tls.json) finds 6,488 bytes of static template
and 336 bytes of descriptors in each canonical executable. Each standalone
worker has 96 and 168 bytes respectively. Runtime allocations and destructor
registration remain unbounded by that measurement. The resolved portions of
the canonical worker stack reached 15,472 bytes for accelerated code and
18,256 for portable code. Both leave 134 indirect calls unresolved. Neither
is an upper bound for the whole worker.

To recheck a retained campaign, pass its directory containing `canonical/`,
`charged/` and `stack/` to each analyzer. Both commands require fresh output
paths. The stack subdirectories contain the audits and raw captures for each
family and mode. A different compiler or build can require a new path review.

```sh
python3.12 -B scripts/parliament_ballot_worker_tls.py --root "$campaign" --output "$out/tls.json"
python3.12 -B scripts/parliament_ballot_worker_provider.py --root "$campaign" --output "$out/provider.json"
```

## Evidence boundary

The [charged comparison](charged-peaks.json) reconciles 120 observations
with the unchanged allocation model. The [sampler](ideal_sampler_accounting/receipt.json)
and [oracle](oracle_log_circuit/receipt.json) source reports retain the
same numerical terms. Both qualification requests still refuse.
The [resource contract](../../../../specs/parliament_ballot_resource_contract.md)
describes the operation schedule, conditional proof-phase memory bound
and remaining compiled and native paths.

These runs cannot establish a worst-case deadline or quantify the effect
of host scheduling on one sample. No physical baseline validator or phone
qualification, production approval or independent review follows.
