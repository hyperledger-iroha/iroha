# zk-X509 presentation interval

Source contract for task X.1 of the [ZK delivery plan](zk_delivery_plan.md). It
states which public presentation windows a zk-X509 statement admits and where
that is decided. The protocol has no native verifier: every submission is
refused with a typed error, whatever window it names.

## Definition

One definition owns the predicate:
`crates/iroha_data_model/src/privacy/zk_x509_interval.rs`
(`PrivacyZkX509PresentationBoundsV1`, `PrivacyZkX509PresentationWindowV1`). It
takes already-parsed Unix seconds and is compiled in every build.

For a leaf-first path with validity periods `[notBefore_i, notAfter_i]` (both
inclusive) and its governed complete CRL `[thisUpdate, nextUpdate)`, a window
`[start, end]` of inclusive consensus seconds is admitted exactly when

| Predicate | Bound |
|---|---|
| shape | `start < end` and `end - start <= 300` |
| every certificate, lower | `start >= notBefore_i`, so `start >=` the **latest** `notBefore` |
| every certificate, upper | `end <= notAfter_i`, so `end <=` the **earliest** `notAfter` (leaf, intermediate or root) |
| CRL `thisUpdate`, inclusive | `start >= thisUpdate` |
| CRL `nextUpdate`, exclusive | `end < nextUpdate`; equality rejects |
| CRL age | `end - thisUpdate <= 300` |
| calendar | `end <= 253402300799` (`9999-12-31T23:59:59Z`) |

The bounds type names the two admissible window endpoints, not certificate
fields: `earliest_start` is the latest signed lower bound and `latest_end` is
the earliest signed upper bound. The shared vectors use the same two keys.

The executing block second `block_timestamp_ms / 1000` must lie in
`[start, end]`. With `TU`, `NU`, `PA` the CRL times and the public end, and
`Cmin` the earliest `notAfter` in the path, the last admissible block
timestamp is

```text
min(TU + 301, NU, Cmin + 1, PA + 1) * 1000 - 1   milliseconds
```

Revision 6 wrote `Cmax` (latest expiry) in this formula. That budgets a
deadline after an intermediate or root certificate has expired; presenting
such a credential is a security defect. Every other revocation predicate
(complete-CRL binding, serial non-membership, revocation precedence,
registration freshness) is unchanged.

## Where it is decided

`zk_x509_presentation_interval_sites.json` classifies every source file that
uses the window fields, the governed CRL update fields, the two ceilings or the
canonical API. The `canonical` sites take their verdict from the definition:

- statement validation checks the shape and calendar bound of the public window;
- CRL registration and rotation (`validate_zk_x509_crl_freshness_v1` in the ISI
  executor) admit a record only while the block second lies in its CRL-only
  bounds;
- the Python wallet setup rejects a CRL record whose CRL-only bounds are impossible.

The certificate validity periods are private, so neither chain check sees them:
a window past a private certificate expiry passes statement validation. A
builder that derives presentation bounds must use the canonical definition or
reproduce the shared vectors in its own language, and must be added to the site
inventory.

## Holder privacy

The window is public and the certificate validity dates are private. When a
certificate, not the public CRL, is the binding bound, the widest window ends
exactly at the earliest `notAfter`, and a window that starts at
`earliest_start` starts exactly at the latest `notBefore`. Either publishes an
exact private date. It can only happen within 300 seconds of an expiry or an
issuance. `window_publishes_private_bound` reports it from the combined
bounds, the CRL-only bounds and the window; a `false` result is not a general
privacy guarantee. Whether a wallet refuses or presents a shorter window is
wallet policy.

## Checks

- `python3 scripts/check_zk_x509_presentation_interval.py` (run by `make guards`
  and the PR workflow) — independent per-interval oracle against
  `fixtures/zk/x509/interval_vectors_v1.json`, and the site inventory against
  the source tree.
- `cargo test -p iroha_data_model --test zk_x509_presentation_interval` —
  definition, vectors, exhaustive boundary grid, deadline, the latest-expiry
  regression and the disclosure predicate.

What the site check does and does not establish:

- The scan is a name tripwire over the identifier spellings in `pattern`. Code
  that computes a window under other names is not found; the shared vectors are
  the control for that.
- Roles are reviewed classifications. Mechanically checked: every scanned file
  is classified and no entry is stale; a `canonical` site calls the canonical
  API and a non-test site that calls it is `canonical`; test files carry `test`.

## Open

Selection of the newest eligible CRL across merged CRL, policy and anchor
events, issuer spacing and withholding, and quiet-chain semantics belong to X.6.
An idle chain, a cached block time or a wallet TTL establishes no wall-clock
freshness, and no empty block is produced to supply it.
