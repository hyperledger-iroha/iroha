import Sumeragi.CompiledRules
import Sumeragi.CompiledAgreement
import Sumeragi.CompiledRouteAgreement
import Sumeragi.CompiledIntake
import Sumeragi.CompiledFormationRoutes

/-! # The safety theorems from the compiled history

Each top-level agreement theorem takes `rules : HonestMemberRules h`. Here each is restated
with `K : CompiledRules.Compiled c h` in its place, through `CompiledRules.rules`. The old
theorems are unchanged; every corollary is the old theorem applied to `rules K`, so its other
hypotheses (the receipts, routes and intakes) are exactly the old ones.

What a reader must still accept is the list of fields of `Compiled`: the settings
`CompiledRules.Base` (observations, the `tmo_preimage` bytes, three cryptographic origin
premises against the derived logs), the digest binding of `Digests`, and per honest key a
`CompiledRules.Run`: an entry (`fresh`: `noneDue`; `restored`: the store and two-program
premises of `RestoredViewInvariant.entered_restored_follows`; `general`: the premises of
`CompiledViewInvariant.follows'` and evidence for the earlier events) and evidenced traces
whose remaining `[rust]` premises include `finite` and `TcLink` (`EStep.verifiedTc`), pooled's
pool-step premises (`selected`, `asPooled`, the restored step's `durable`), the view bound of
an own timeout's lock (`lockView`), and the `FormationReentry.Step` premises of a formed QC's
chain from the fresh vote pool. Restored records enter as `CompiledRules.RecordIn` (the
compiled `decode` and `record_matches_tip` results) with per-certificate verifier
observations. The reports `join.md` and `join2.md` give the complete classified table. -/
namespace Sumeragi.CompiledSafety

open CompiledRules (Compiled rules)

section Feedback

variable {c : Committee} {h : History c} {d : VotePoolAgreement.Domain}

/-- `CompiledAgreement.agreement` from the compiled history. -/
theorem agreement (K : Compiled c h) (a b : CompiledAgreement.Receipt h d) :
    ∃ x y, CompiledAgreement.Source a x ∧ CompiledAgreement.Source b y ∧ a.after.applied = b.after.applied ∧
      a.event.blockHash = b.event.blockHash ∧ x.job.qc.fields.value = y.job.qc.fields.value :=
  CompiledAgreement.agreement (rules K) a b

/-- `CompiledRouteAgreement.agreement` from the compiled history. -/
theorem routeAgreement (K : Compiled c h) (a b : CompiledRouteAgreement.Receipt h d) :
    ∃ x y, CompiledRouteAgreement.Source a x ∧ CompiledRouteAgreement.Source b y ∧
      a.after.applied = b.after.applied ∧ a.event.blockHash = b.event.blockHash ∧
      x.job.qc.fields.value = y.job.qc.fields.value :=
  CompiledRouteAgreement.agreement (rules K) a b

/-- `CompiledRouteAgreement.agreementAt` from the compiled history. -/
theorem routeAgreementAt (K : Compiled c h) (a b : CompiledRouteAgreement.Observed h d) :
    ∃ m n x y, CompiledRouteAgreement.At a m x ∧ CompiledRouteAgreement.At b n y ∧
      a.after.applied = b.after.applied ∧ a.event.blockHash = b.event.blockHash ∧
      x.job.qc.fields.value = y.job.qc.fields.value :=
  CompiledRouteAgreement.agreementAt (rules K) a b

/-- `CompiledIntake.agreement` from the compiled history. -/
theorem intakeAgreement (K : Compiled c h) {env₁ env₂ : CommitInstall.Env} {s₁ s₂ : CommitInstall.State}
    {q₁ q₂ : VotePool.QC} {a b : CommitInstall.Installed}
    (left : CompiledIntake.Intake h d env₁ s₁ q₁ a) (right : CompiledIntake.Intake h d env₂ s₂ q₂ b) :
    a.tip.value = b.tip.value :=
  CompiledIntake.agreement (rules K) left right

/-- `CompiledFormationRoutes.mixedAgreement` from the compiled history. -/
theorem mixedAgreement (K : Compiled c h) (a : CompiledFormationRoutes.Receipt h d)
    (b : CompiledRouteAgreement.Receipt h d) :
    ∃ x y, CompiledFormationRoutes.Source a x ∧ CompiledRouteAgreement.Source b y ∧
      a.after.applied = b.after.applied ∧ a.event.blockHash = b.event.blockHash ∧
      x.job.qc.fields.value = y.job.qc.fields.value :=
  CompiledFormationRoutes.mixedAgreement (rules K) a b

/-- `CompiledFormationRoutes.agreement` (two local or route installs) from the compiled
history. -/
theorem localAgreement (K : Compiled c h) {env₁ env₂ : CommitInstall.Env} {s₁ s₂ : CommitInstall.State}
    {q₁ q₂ : VotePool.QC} {a b : CommitInstall.Installed}
    (left : CompiledFormationRoutes.LocalRoute h d env₁ s₁ q₁ a)
    (right : CompiledFormationRoutes.LocalRoute h d env₂ s₂ q₂ b) :
    a.tip.value = b.tip.value :=
  CompiledFormationRoutes.agreement (rules K) left right

/-- `CompiledFormationRoutes.routeAgreement` from the compiled history. -/
theorem localRouteAgreement (K : Compiled c h) {env₁ env₂ : CommitInstall.Env}
    {s₁ s₂ : CommitInstall.State} {q₁ q₂ : VotePool.QC} {a b : CommitInstall.Installed}
    (left : CompiledFormationRoutes.LocalRoute h d env₁ s₁ q₁ a)
    (right : RouteInstall.Route h d env₂ s₂ q₂ b) :
    a.tip.value = b.tip.value :=
  CompiledFormationRoutes.routeAgreement (rules K) left right

/-- `HonestSafety.honestAgreement` (two honest-member CommitQCs) from the compiled history. -/
theorem commitAgreement (K : Compiled c h) {v w : Nat} {x y : Value}
    (left : HonestCommitQC h v x) (right : HonestCommitQC h w y) : x = y :=
  honestAgreement (rules K) left right

end Feedback

end Sumeragi.CompiledSafety
