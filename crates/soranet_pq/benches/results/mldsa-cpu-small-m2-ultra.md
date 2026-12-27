# CPU-only ML-DSA verification with distinct keys

The Apple M2 Ultra showed a small reduction in single-worker CPU time.
There was no repeatable parallel speedup against the strongest individual
schedule. The machine was shared with concurrent builds. Worker availability
varied substantially, including within individual trials.

## Results for 32-byte messages

Ratios above one favor batching. Each cell is the median over 12 cases
(ML-DSA-44, -65 and -87 with 2, 3, 4 and 8 keys each). “Strongest” selects
the best control separately in each run of each case, before taking medians.

| Measurement | One per job | Two per job | Matched jobs | Strongest | Range of 12 case medians vs strongest |
| --- | ---: | ---: | ---: | ---: | ---: |
| macOS dispatch, up to eight workers, elapsed | 1.003× | 1.057× | 1.004× | 0.984× | 0.947–1.025× |
| Installed eight-worker Rayon pool, elapsed | 0.993× | 1.019× | 0.980× | 0.959× | 0.916–0.999× |
| One caller thread, CPU time | 1.031× | 1.031× | 1.029× | 1.029× | 1.008–1.045× |

For ML-DSA-65 with four keys on one thread the batch used 67.42 µs,
compared with 70.31–70.40 µs for the individual schedules. With eight
available workers the scheduler can expose four independent checks,
so these small CPU savings need not translate into lower latency.

The separate `cargo bench --locked -p soranet_pq --bench mldsa_verify`
run also compared the two-signature kernel with two optimized individual
checks on the same thread. With 32-byte messages and distinct encoded keys
it saved 4.20%, 4.43% and 1.65% of CPU time for ML-DSA-44, -65 and -87.
These are medians over 41 alternating quartets of 64 signatures. They
exclude the outer batch scheduler.

## Method

- Apple silicon macOS, Rust 1.99.1, optimized Cargo benchmark artifacts
  for `iroha_crypto` with default features. Metal was disabled.
- Each measured invocation used a rotating subset of 64 deterministic
  signed messages, with different public keys at every position. Encoded
  keys, signatures and messages were identical across all methods in a
  trial. All signatures were valid. Setup, signing and pool installation
  preceded timing. Public-key decoding, matrix expansion, hashing,
  transforms, worker dispatch and joining were timed. No prepared keys
  or cached verifications were used.
- The batch used `pqc_verify_batch_deterministic`. Three controls used
  the same build of `soranet_pq::verify_mldsa` with an empty context.
  They took one or two signatures per ticket, or matched the batch job
  sizes, including its two-key scheduling decision.
- Five runs used corpus seeds 2001–2005. Each scenario had five warmups
  and 33 measured trials (31 for thread CPU time). Each trial ran all
  four methods twice in mirrored order. Both method order and the first
  key rotated. CPU time used a one-worker Rayon pool on the caller thread.
- Divide the sum of the two control times by the sum of the two batch
  times in each trial. Take the median within a run for each control.
  The smallest of those three ratios is that run's strongest comparison.
  Choosing the minimum can amplify noise. The separate columns show
  how sensitive the result is to this choice.

The [full measurements](mldsa-cpu-small-m2-ultra.csv) cover 162 scenarios
and 26,130 mirrored trials. Pool 0 denotes dispatch, pool 8 denotes Rayon
and pool 1 denotes caller CPU time. The mixed corpus cycles through 0, 1,
31, 32, 48, 64 and 69 bytes. Times are medians of run medians in µs per
whole batch. Each ratio is the median of its five run ratios. The low and
high columns give the observed range against the strongest control.
Wins count runs above one. Ratios use paired measurements, so they can
differ from quotients of the displayed times.

Run `cargo bench --locked -p iroha_crypto --bench signature_verification -- batch`
for the corresponding Criterion workloads. Criterion times the methods
separately. The mirrored measurements use the same controls in a single
timing loop.
