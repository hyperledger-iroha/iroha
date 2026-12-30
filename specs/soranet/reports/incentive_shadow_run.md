---
title: SoraNet Relay Incentive Shadow Run
summary: How to run, sign and verify the 60-day relay incentive shadow run.
---

# Overview

A shadow run calculates the payout of every approved relay epoch in a window. It
uses the same signed reports and the same reward engine as the payout daemon, but
it changes no ledger and issues nothing. Sora Parliament needs a signed 60-day
shadow run before it can enable automatic payouts.

**No qualifying shadow run exists yet.** The retained
[fixture](#illustrative-fixture) is an example of a report, not evidence.

## Prerequisites

- The approved budget digest from independently authenticated governance records.
- The approved reward configuration. Its payout routes decide which relay epochs
  must be present. Without an approval, use a candidate configuration together with
  the digest from `budget-digest`. Such a run tests the parameters only.
- A directory with one [closed relay epoch](../relay_incentive_plan.md#closed-epoch-acceptance)
  named `relay-<hex>-epoch-<n>.to` for every approved relay and epoch in the window.
  Relay telemetry and the orchestrator metrics log are not accepted.

Epochs are 3,600 seconds long, so 60 days are 1,440 epochs per relay. One report
can cover up to 1,000,000 relay epochs.

## Running the shadow run

```bash
iroha app sorafs incentives service shadow-run \
  --approved-budget "$APPROVED_BUDGET" \
  --config reward_config.json \
  --first-epoch "$FIRST" --last-epoch "$LAST" \
  --metrics-dir closed \
  --report-out shadow_run.json
```

The command:

1. Lists every relay epoch that the approved routes require in the window.
2. Verifies the auditor signature, the measurements and the schedule of each report.
3. Calculates the score and payout with the reward engine and again with the
   independent implementation in `reward_recompute.rs`.
4. With `--state <ledger>`, compares each calculated payout with the payout that the
   ledger records.
5. Prints the report. It exits with an error and writes no file unless the report
   is clean.

A report is clean when these four lists are empty:

| List | Content |
|---|---|
| `missing` | Required relay epochs without a report. |
| `rejected` | Reports that fail verification, belong to another epoch or relay, or for which the two calculations differ. |
| `unexpected` | Other `.to` files in the directory, except reports with a valid name from outside the window. |
| `ledger_differences` | With `--state`, payouts of the window that the ledger lacks, records differently than the signed evidence, or records without an approved route in this budget. |

The report also holds the budget digest, network, window, tool version, the BLAKE3
digest of every input file, the score, payout and skip reason of every epoch, the
totals per relay, the Gini coefficient and the largest relay's share. All values are
integers. Nothing depends on the time of the run, so the same inputs and tool version
always give the same bytes.

Use `--state` with the staging ledger. `service reconcile` proves that the payments equal
the ledger, and only this comparison proves that the ledger equals the signed evidence.
The report names the ledger by its digest, so keep the exact file for verification.

A clean report proves that the inputs are complete and the arithmetic is right. It
does not judge whether the distribution is fair, whether the auditor's uptime and
compliance verdicts are true, or whether latency suffered. Those need a separate
analysis.

## Signing and verification

The operator signs a clean report with the key of the client configuration. The same
command signs [reconciliation](../relay_incentive_plan.md#reconciliation) reports.

```bash
iroha --config operator.toml app sorafs incentives service sign-report \
  --report shadow_run.json --signature-out shadow_run.sig
```

The signature is a hexadecimal line over the BLAKE3 derive-key digest of the report
with the context `iroha.soranet.reward-report.v1`.

A reviewer obtains the signer's public key independently and repeats the run:

```bash
iroha app sorafs incentives service shadow-run \
  --approved-budget "$APPROVED_BUDGET" \
  --config reward_config.json \
  --first-epoch "$FIRST" --last-epoch "$LAST" \
  --metrics-dir closed \
  --verify-report shadow_run.json --signature shadow_run.sig \
  --public-key "$SIGNER_PUBLIC_KEY"
```

Verification succeeds only if the recalculated report is clean and identical to the
file and the signature belongs to that key. A signature alone never passes, because
the inputs are always checked again. For a reconciliation report, add the same three
options to the original `reconcile` command. If the shadow run used `--state`, repeat that
option with the same ledger file.

## Before requesting approval

- Retain the signed reports, the approved configuration, the shadow-run report, its
  signature and the signer's public key.
- Reconcile the payouts of the staging ledger and sign that report as well.
- Add a short analysis of the distribution and of warning, suspended and low-confidence
  epochs.

## Illustrative fixture

`fixtures/documentation/soranet_incentive_shadow_run.{json,pub,sig}` shows an early
report format with synthetic values. **It is not evidence of a shadow run, and nothing
in the repository reads it.** The current tools neither write nor verify this format.

Its values do not fit together, which rules out a real replay:

- The summary counts three suspended epochs, while the relay rows add up to four.
- The payouts do not follow from the scores and the base reward.
- Epoch numbers 18120–18179 fall in 2019 if counted in days, not in the stated window
  of October and November 2025.

The detached signature covers the JSON file, so the file stays unchanged. It shows only
that the holder of the enclosed key signed these bytes.
