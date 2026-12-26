# Relay incentive rollback plan

Use this playbook to stop relay payouts when governance requests it or a guardrail fires.
`<ledger>` is the incentives state file.

## Stop

1. **Halt the ledger.** Run this for every ledger:

   ```bash
   iroha app sorafs incentives service halt --state <ledger> --reason "<incident reference>"
   ```

   It waits for a running command. From then on, `process`, `record`, `dispute resolve`,
   `init --force` and the daemon refuse to issue payouts, also after a restart. Leave the daemon
   running, so that its metrics show `soranet_reward_halted 1`.
2. **Revoke the budget on chain.** The holder of the parameter authority sets
   `soranet_reward_budget_v1` to the JSON string `"revoked"`. Every live submission checks this
   parameter, including those from a ledger that was not halted.
3. **Collect what has already left the ledger.** A halt cannot recall it.

   ```bash
   iroha app sorafs incentives service submission-status --state <ledger>
   ```

   Settle each unresolved entry with `service resolve-submissions`, which also works during the
   halt. If it asks for a later block, repeat it when that block exists. Stop the downstream
   system from submitting exported transfer files that are still waiting, and do not submit a
   payment that was prepared from `service owed-transfers`.
4. **Record the incident.** Archive the ledger, the exported files, the reason and the time of
   both steps, and notify Parliament.

Do not run the daemon to "drain" payouts, and do not edit the ledger or the approval digest in it.
An edited ledger no longer replays.

## Resume

1. Fix the cause and check that the alerts of `soranet_incentives_rules.yml` are quiet, except for
   the effects of the halt itself.
2. Reconcile the ledger with `service reconcile` through the current height, and explain every
   open transfer, unlisted transaction and overpayment.
3. Obtain an approval from Parliament. The previous budget needs its parameter restored to the
   approved digest. For a new budget, publish its digest and run `service adopt-budget`, which
   works during a halt.
4. Run a shadow run for the epochs that will be processed next.
5. Run:

   ```bash
   iroha app sorafs incentives service resume \
     --state <ledger> --approved-budget <approved digest>
   ```

   It refuses a ledger that does not replay under the approved budget. Restart the daemon if the
   digest changed.
