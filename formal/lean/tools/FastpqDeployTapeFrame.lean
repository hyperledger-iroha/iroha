import FastpqDeployTapeIdentityWords

/-! Interpret the identity, phase and completion probes on the same
1592-byte pending owner. The record is built from the two reservations
and the canonical context. Holes for inactive fields and padding have
no observation. The returned bytes are compared against the independent
mounted snapshot, including the two distinct charges.
TODO: derive stack and heap placement and exclusive access from the loader
and allocator. The linked windows supply the precise offsets. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::pub struct PendingFastpqEffectsDecodeV1 {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::pub fn is_complete(&self) -> bool {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::pub fn finish(&mut self) -> Result<AllocatedFastpqEffectsV1, Error> {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::self.phase = TapePhase::Taken;
namespace Fastpq.Security.DeployTapeFrame
open DeployResult (Image)
open DeployContext (read read64 encode readWritten)
open DeployTapeIdentity (State Input Identity conflict)
open DeployTapeIdentityWords (memory Fits Test)
open DeployTapeAllocate (Supply Issued filled)
open DeployTapeStorage (same view)
open DeployArchiveRead (Tape Full)
open DeployArchiveFinish (Phase)
open DeployTapeDeposit (Outputs arrays requests backing funded)
set_option maxHeartbeats 870000
set_option maxRecDepth 16384

def phase : Phase → Nat
  | .pending => 0
  | .complete => 1
  | .taken => 2

def owner (s : State) (rest : Image) : Image := fun j =>
  if j < 56 then memory s.source j
  else if j < 112 then memory s.context (j-56)
  else if j = 1584 then encode (phase s.phase) 0
  else rest j

/-- Only the branch operands use this view. The return copy uses bytes. -/
def load (m : Image) (j : Nat) :=
  if j = 1584 then read m j 1 else if j = 1440 then read m j 4 else read64 m j

theorem outer (s : State) (rest : Image) (x : Identity) (valid : Fits s.source) :
    Test (load (owner s rest)) 0 x ↔ conflict s.source x = false := by
  apply DeployTapeIdentityWords.agree _ _ _ _ valid
  intro j small
  simp only [load,Nat.zero_add,show j ≠ 1584 by omega,show j ≠ 1440 by omega,↓reduceIte]
  apply DeployCustody.sameRead
  intro i width
  simp only [owner,show j+i < 56 by omega,↓reduceIte]

theorem inner (s : State) (rest : Image) (x : Identity) (valid : Fits s.context) :
    Test (load (owner s rest)) 56 x ↔ conflict s.context x = false := by
  apply DeployTapeIdentityWords.agree _ _ _ _ valid
  intro j small
  simp only [load,show 56+j ≠ 1584 by omega,show 56+j ≠ 1440 by omega,↓reduceIte]
  apply DeployCustody.sameRead
  intro i width
  rw [Nat.add_assoc]
  simp only [owner,show ¬56+(j+i) < 56 by omega,show 56+(j+i) < 112 by omega,
    ↓reduceIte,Nat.add_sub_cancel_left]

theorem status (s : State) (rest : Image) :
    load (owner s rest) 1584 = phase s.phase := by
  change read (owner s rest) 1584 1 = _
  apply readWritten _ _ _ _ _ (by cases s.phase <;> decide)
  intro i hi
  have : i = 0 := by omega
  subst i
  rfl

noncomputable section
def context (t : Tape) : Image := fun j =>
  if j < 88 then DeployTapeHeader.entry t.entry j
  else DeployTapeHeader.source t.source (j-88)

def payload (u : Supply) (i : Nat) (t : Tape) : Image := fun j =>
  if j < 1328 then none
  else if j < 1384 then filled (u.effects i) (j-1328)
  else if j < 1440 then filled (u.ledgers i) (j-1384)
  else if j < 1568 then context t (j-1440)
  else none

variable {u : Supply} {r : Full} {lim : DeployArchiveRecord.Limits}
  {g : Issued u r lim} {os : Outputs} {i : Nat} {t : Tape}

theorem components (s : State) (u : Supply) (i : Nat) (t : Tape) :
    let m := owner s (payload u i t)
    (∀ j, j < 56 → m (1328+j) = filled (u.effects i) j) ∧
    (∀ j, j < 56 → m (1384+j) = filled (u.ledgers i) j) ∧
    (∀ j, j < 128 → m (1440+j) = context t j) := by
  refine ⟨?_,?_,?_⟩
  all_goals
    intro j h
    simp only [owner,payload,Nat.add_sub_cancel_left]
    repeat' first | rfl | omega | split

theorem handles (s : State) (u : Supply) (i : Nat) (t : Tape) :
    let rd := load (owner s (payload u i t))
    rd 1328 ≠ 2^64-1 ∧ rd 1384 ≠ 2^64-1 ∧ rd 1440 ≠ 2 := by
  obtain ⟨left,right,ctx⟩ := components s u i t
  have fx : load (owner s (payload u i t)) 1328 = read64 (filled (u.effects i)) 0 :=
    DeployCustody.sameRead _ _ _ _ _ (fun j h => by rw [Nat.zero_add];exact left _ (by omega))
  have led : load (owner s (payload u i t)) 1384 = read64 (filled (u.ledgers i)) 0 :=
    DeployCustody.sameRead _ _ _ _ _ (fun j h => by rw [Nat.zero_add];exact right _ (by omega))
  have tag : load (owner s (payload u i t)) 1440 =
      if t.entry.route.isSome then 1 else 0 := by
    change read _ _ 4 = _
    refine readWritten _ _ _ _ ?_ (by split <;> decide)
    intro j h
    rw [ctx _ (by omega)]
    simp only [context,show j < 88 by omega,↓reduceIte,DeployTapeHeader.entry,h]
  refine ⟨fun bad => (DeployTapeAllocate.present (u.effects i)).2 (fx.symm.trans bad),
    fun bad => (DeployTapeAllocate.present (u.ledgers i)).2 (led.symm.trans bad),?_⟩
  rw [tag]
  split <;> decide

def Copy (m out : Image) :=
  (∀ j, j < 24 → out j = m (1328+j)) ∧
  (∀ j, j < 128 → out (24+j) = m (1440+j)) ∧
  (∀ j, j < 24 → out (152+j) = m (1352+j)) ∧
  (∀ j, j < 56 → out (176+j) = m (1384+j))

theorem moved (s : State) (grant : Issued u r lim)
    (hit : r.tapes[i]? = some t) {out : Image}
    (copy : Copy (owner s (payload u i t)) out) :
    same out (DeployTapeHeap.funded (DeployTapeAllocate.state grant) i t) 232 := by
  obtain ⟨effects,ledger,ctx⟩ := components s u i t
  obtain ⟨vec,paid,bank⟩ := DeployTapeAllocate.nested grant hit
  obtain ⟨first,second,third,last⟩ := copy
  intro j lt
  by_cases a : j < 24
  · exact (first j a).trans ((effects j (by omega)).trans (vec j a).symm)
  by_cases b : j < 152
  · obtain ⟨k,rfl⟩ := Nat.exists_eq_add_of_le (show 24 ≤ j by omega)
    rw [second _ (by omega),ctx _ (by omega)]
    simp only [DeployTapeHeap.funded,b,context,DeployTapeHeader.tape,↓reduceIte,
      Nat.add_sub_cancel_left]
    repeat' first | rfl | omega | split | (congr 1 <;> omega)
  by_cases c : j < 176
  · obtain ⟨k,rfl⟩ := Nat.exists_eq_add_of_le (show 152 ≤ j by omega)
    rw [third _ (by omega),show 1352+k = 1328+(24+k) by omega,effects _ (by omega)]
    exact (paid k (by omega)).symm
  · obtain ⟨k,rfl⟩ := Nat.exists_eq_add_of_le (show 176 ≤ j by omega)
    rw [last _ (by omega),ledger _ (by omega)]
    exact (bank k (by omega)).symm

theorem installed (s : State)
    (ok : DeployTapeUnified.Ready (arrays g os) (requests os))
    (hit : r.tapes[i]? = some t) {out : Image}
    (copy : Copy (owner s (payload u i t)) out) :
    let b := backing g os
    same out (view (DeployTapeSnapshot.heap b r (requests os)) (b.plan.tapes+232*i)) 232 := by
  have actual := DeployTapeSnapshot.tape (s := backing g os) ok hit
  have header := moved s (funded g os) hit copy
  exact fun j lt => (header j lt).trans (actual j lt).symm

#print axioms outer
#print axioms inner
#print axioms status
#print axioms components
#print axioms handles
#print axioms moved
#print axioms installed
end
end Fastpq.Security.DeployTapeFrame
