import FastpqDeployTapeDrain

/-! Remove the sequence's machine-width checks and the redundant row
cap from the work criterion on a verified archive. Only the remaining
limits of each active owner need to be tested. The bound on the bill
is for one field, before the effect callbacks. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::if count > self.max_effects {
-- Rust: crates/norito/src/core.rs::pub(crate) fn reserve_decode_sequence_storage<T>(capacity: usize) -> Result<usize, Error> {
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read.rs::fn verify_record(
namespace Fastpq.Security.DeployTapeLimits
open DeployArchiveRead (Full Tape)
open DeployTapeAllocate (Supply Issued ceiling)
open DeployTapeInputs (Schedule)
open DeployTapeDeposit (Outputs)
open DeployTapePrepared (sizes Funded)
open FieldDebit (Tls)
open NoritoProof (Bytes)
set_option maxHeartbeats 640000

def Available (s : Tls) (t : Tape) :=
  ∀ a ∈ s.active.ids, let cell := s.thread.store a
    t.effects.length ≤ cell.sequence ∧ (∀ z ∈ sizes t, z ≤ cell.field) ∧
    t.effects.length ≤ cell.elements.free ∧
    529*t.effects.length + (sizes t).sum ≤ cell.bytes.free

def All (r : Full) (tls : Nat → Tls) :=
  ∀ i t, r.tapes[i]? = some t → Available (tls i) t

theorem rows (t : Tape) : (sizes t).length = t.effects.length ∧
    (∀ z ∈ sizes t, z ≤ 742) ∧ (sizes t).sum ≤ 742*t.effects.length := by
  have total (es : List FundedTape.Effect) :
      ((es.map EffectWire.body).map List.length).sum ≤ 742*es.length := by
    induction es with
    | nil => exact Nat.le_refl _
    | cons e es ih =>
      rw [List.map_cons,List.map_cons,List.sum_cons,List.length_cons,Nat.mul_succ,Nat.add_comm]
      exact Nat.add_le_add ih (DeployTapeSpans.rowSize e)
  refine ⟨by simp [sizes],?_,total _⟩
  intro z hz
  obtain ⟨b,mem,rfl⟩ := List.mem_map.mp hz
  obtain ⟨e,_,rfl⟩ := List.mem_map.mp mem
  exact DeployTapeSpans.rowSize e

variable {P : Type} [DecidableEq P] {c : DeployArchiveRecord.Context P}
  {lim : DeployArchiveRecord.Limits} {r : Full} {u : Supply} {g : Issued u r lim}
  {os : Outputs} {pool i : Nat} {raw : Bytes} {stable : Bool} {t : Tape}
  {p : Schedule} {base : Nat} {tls : Nat → Tls} {hist : DeployTapeLifetimes.Heap}

theorem widths (ok : DeployTapePools.Recovered c g os pool raw stable)
    (hit : r.tapes[i]? = some t) :
    t.effects.length < 2^32 ∧ 512*t.effects.length < 2^41 ∧
    529*t.effects.length + (sizes t).sum < 2^43 ∧ (∀ z ∈ sizes t, z < 2^10) := by
  have count := ((DeployTapeAllocate.ceiling_iff ..).mp
    (DeployTapeAllocate.effective ok hit).2).2
  obtain ⟨_,single,total⟩ := rows t
  exact ⟨count,by omega,by omega,fun z hz => Nat.lt_of_le_of_lt (single z hz) (by decide)⟩

theorem limits (ok : DeployTapePools.Recovered c g os pool raw stable)
    (hit : r.tapes[i]? = some t) (s : Tls) :
    DeployTapeWork.Fits s (ceiling lim).toNat (sizes t) ↔ Available s t := by
  have count := (DeployTapeAllocate.effective ok hit).2
  obtain ⟨_,bytes,_,field⟩ := widths ok hit
  simp only [DeployTapeWork.Fits,(rows t).1]
  exact ⟨fun h => h.2.2.2,fun h => ⟨count,by omega,
    fun z hz => Nat.lt_trans (field z hz) (by decide),h⟩⟩

theorem available (ok : DeployTapePools.Recovered c g os pool raw stable) :
    Funded lim r tls ↔ All r tls :=
  ⟨fun h _ _ hit => (limits ok hit _).mp (h _ _ hit),
   fun h _ _ hit => (limits ok hit _).mpr (h _ _ hit)⟩

theorem criterion (ok : DeployTapePools.Recovered c g os pool raw stable)
    (steps : DeployTapeDeposit.History g os hist) :
    (DeployTapeDrain.traverse u lim base raw p tls).isSome = true ↔
      DeployTapeResolve.passed r raw p = true ∧ All r tls := by
  rw [DeployTapeDrain.agree ok,DeployTapePrepared.criteria ok steps,available ok]

#print axioms rows
#print axioms widths
#print axioms limits
#print axioms available
#print axioms criterion
end Fastpq.Security.DeployTapeLimits
