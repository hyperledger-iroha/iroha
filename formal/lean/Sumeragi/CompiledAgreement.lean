import Sumeragi.CompiledCycle
import Sumeragi.FeedbackAgreement

/-! Agreement for two nodes that publish an acknowledged configuration window.
Each notice has independent queue and worker provenance in the same historical
committee and domain. The nodes may form their certificates in different
views. The safety argument requires no upper bound on worker or message delay. -/
namespace Sumeragi.CompiledAgreement
open FeedbackAgreement AppliedNotice

variable {c : Committee} {h : History c} {d : VotePoolAgreement.Domain}

structure Receipt (h : History c) (d : VotePoolAgreement.Domain) extends Seen h d where
  prior : State
  headers : Headers
  valid : Config → Bool
  after : State
  observed : CompiledWindow.applyNotice prior headers valid event = some (after,event.header)

/-- Recover the certificate from the observed FIFO occurrence, even when
other entries or earlier worker notices compare equal. -/
structure Source (receipt : Receipt h d) (step : Step h d) : Prop extends Bound receipt.toSeen step where
  compiledTip : (CompiledCycle.install step.site.env step.site.state step.formation.qc).tip.commitQC =
    some step.formation.qc
  compiledOutput : (CompiledCycle.install step.site.env step.site.state step.formation.qc).result.emitted[
      step.available.older.length]? = some step.available.item
  advances : receipt.after.applied.toNat = receipt.prior.applied.toNat + 1
  publishedHeight : receipt.after.applied = d.height

theorem source (r : Receipt h d) : ∃ step, Source r step := by
  obtain ⟨step,b⟩ := dispatched r.toSeen
  have seen := r.observed
  rw [CompiledWindow.consume_eq] at seen
  cases consumed : consume r.headers r.valid r.prior r.event with
  | none => simp [consumed] at seen
  | some xs =>
    simp only [consumed, Option.map_some, Option.some.injEq, Prod.mk.injEq] at seen
    have eq := seen.1
    have next := (AppliedNotice.advanced consumed).1
    rw [consumed] at next
    refine ⟨step, b, ?_, ?_, ?_, ?_⟩
    · simpa only [CompiledCycle.install_eq, CertifiedApply.Site.installed] using b.installed
    · simpa only [CompiledCycle.install_eq, CertifiedApply.Site.installed] using b.offered
    · simpa only [← eq] using next
    · rw [← eq]
      exact r.toSeen.height

/-- Both published heights come from the same certified block hash and
execution result. The full QC, header and ordered durable/application marks
remain attached to each independent source witness. -/
theorem agreement (rules : HonestRules h) (a b : Receipt h d) :
    ∃ x y, Source a x ∧ Source b y ∧ a.after.applied = b.after.applied ∧
      a.event.blockHash = b.event.blockHash ∧ x.job.qc.fields.value = y.job.qc.fields.value := by
  obtain ⟨x,left⟩ := source a
  obtain ⟨y,right⟩ := source b
  exact ⟨x,y,left,right,left.publishedHeight.trans right.publishedHeight.symm,sameValue rules left.toBound right.toBound⟩

end Sumeragi.CompiledAgreement
