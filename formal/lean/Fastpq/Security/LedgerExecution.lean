import Fastpq.Security.LedgerRows
import Fastpq.Security.LedgerSteps
import Fastpq.Security.EffectExecution

/-! Follow the public ports through both runs of 32 hash pairs. The
ledger side checks the two balance writes in order. Supplying the digest
function and identifying the prepared pair are explicit inputs. -/

-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn numerators<
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::fn pair(&self, index: usize)
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect/funded_preparation.rs::fn build_rows(

namespace Fastpq.Security.LedgerRows
open SmtFixedRows FieldRealization FixedAirInputs EffectExecution QuantityWords
noncomputable section
set_option maxHeartbeats 1200000
set_option maxRecDepth 8192

variable {s : Statement} {w : Trace} (ok : Run s w)

include ok in
theorem startAt (a : Nat) (bound : a < 65536) :
    start w a = if a < 32768 then liftDigest s.roots.oldRoot else fresh w 32767 := by
  induction a with
  | zero => exact initial ok
  | succ a ih =>
    rw [root_step ok (by omega),ih (by omega)]
    split
    · subst a; rfl
    · split <;> split <;> first | rfl | omega

include ok in
theorem within (base len : Nat) (aligned : base % 1024 = 0)
    (bound : base + len < 65536) (small : len < 1024) :
    old w (base+len) = (if len ≤ 407 then old w base else digest w (base+407)) ∧
    fresh w (base+len) = (if len ≤ 919 then fresh w base else digest w (base+919)) ∧
    sibling w (base+len) = sibling w base := by
  induction len with
  | zero => exact ⟨rfl,rfl,rfl⟩
  | succ k ih =>
    have eq : (base+k)%1024 = k := by omega
    have h := children_step ok (a:=base+k) (by omega) (by omega)
    obtain ⟨a,b,c⟩ := ih (by omega) (by omega)
    rw [Nat.add_succ,h.1,h.2.1,h.2.2,a,b,c,eq]
    refine ⟨?_,?_,rfl⟩
    · by_cases same : k = 407
      · subst k; rfl
      · rw [if_neg same]; split <;> split <;> first | rfl | omega
    · by_cases same : k = 919
      · subst k; rfl
      · rw [if_neg same]; split <;> split <;> first | rfl | omega

include ok in
theorem handoff (level : Nat) (h : level < 63) (same : level ≠ 31) :
    old w (1024*(level+1)) = digest w (1024*level+407) ∧
    fresh w (1024*(level+1)) = digest w (1024*level+919) := by
  have a := within ok (1024*level) 1023 (by omega) (by omega) (by decide)
  have b := next_pair ok (a:=1024*level+1023) (by omega) (by omega) (by omega)
  rw [show 1024*(level+1) = 1024*level+1023+1 by omega,b.1,b.2]
  exact ⟨a.1,a.2.1⟩

/-- A witness for an executed, prepared pair must import the successive
state values and chain its two public roots through the intermediate root.
The state argument indexes the already allocated paths. -/
theorem correspondence {v : Verifier.Profile Base Extension} {src : Checked}
    {p : AirEvaluator.Program n} {sheet : ConcreteAir.Sheet}
    (air : ConcreteAir.Pointwise v p sheet src.statement)
    (hash : UInt32 → Units → Digest) {e : Entry} {before afterState : State}
    (prepared : src.statement.updates = pair hash e)
    (executed : applyEntry before e = some afterState) :
    Effects.Valid (view e) ∧ Effects.balanceChange (view e) = Effects.supplyChange (view e) ∧
    ∃ trace, Nonempty (Run src.statement trace) ∧
      old trace 0 = liftDigest (hash e.first.path (before e.first.path)) ∧
      fresh trace 0 = liftDigest (hash e.first.path (put before e.first e.first.path)) ∧
      old trace 32768 = liftDigest (hash e.second.path (put before e.first e.second.path)) ∧
      fresh trace 32768 = liftDigest (hash e.second.path (afterState e.second.path)) ∧
      old trace 32767 = liftDigest src.statement.roots.oldRoot ∧
      old trace 65535 = fresh trace 32767 ∧
      fresh trace 65535 = liftDigest src.statement.roots.newRoot := by
  obtain ⟨trace,⟨run⟩⟩ := physical air
  obtain ⟨valid,x,y,rfl⟩ := applied executed
  have a := leaves run 0
  have b := leaves run 1
  rw [prepared] at a b
  refine ⟨valid,Effects.balance_change_eq_supply_change valid,trace,⟨run⟩,?_,?_,?_,?_,?_,?_,final_root run⟩
  · rw [x]; exact a.1
  · simp only [put,if_true]; exact a.2
  · rw [y]; exact b.1
  · simp only [put,if_true]; exact b.2
  · rw [prior_root run (.inl rfl)]; exact startAt run 32767 (by decide)
  · rw [prior_root run (.inr rfl)]; exact startAt run 65535 (by decide)

end
end Fastpq.Security.LedgerRows
