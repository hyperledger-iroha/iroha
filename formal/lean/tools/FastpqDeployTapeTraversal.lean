import FastpqDeployTapeBatch

/-! One attempted traversal of a prepared effect sequence. After the
sequence work reservation and span reads, the callback's first error
returns its updated destination and prevents every following callback.
The retained prefix can be used on a later traversal. A successful
fresh pass through the indexed rows appends exactly one pair per index.

The statements concern the callback loop. Sequence preparation, work
admission and the source identity check occur in the enclosing reader. -/

-- Rust: crates/norito/src/core/prepared_sequence.rs::pub fn decode_elements<T, E>(
-- Rust: crates/norito/src/core/prepared_sequence.rs::for (index, span) in self.spans.iter().enumerate() {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::prepared.decode_elements::<FastpqExecutionEffectV1, Error>(|index, field| {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::effects.push_reserved(effect.value);
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::ledger.push_reserved(effect.custody);
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::self.phase = TapePhase::Complete;
namespace Fastpq.Security.DeployTapeTraversal
open DeployTapePushes (Pending Callback Paired step run empty)
open DeployTapePairs (complete fresh)
open DeployTapeBatch (pass result callback assembled)
open DeployTapeInputs (Filled Schedule slots)
open DeployTapeAllocate (Supply)
open DeployTapeDeposit (Outputs)
open DeployArchiveRead (Full Tape)
open FundedTape (Effect)
open NoritoProof (Bytes)
set_option maxHeartbeats 500000
set_option maxRecDepth 8192

def visit (cap : Nat) : Pending → List Callback → Pending × Bool
  | s, [] => (s,true)
  | s, a :: rest =>
    let reply := step cap s a
    if reply.success then visit cap reply.state rest else (reply.state,false)

/-- Only results reached by this attempt contribute to the append log. -/
def additions (cap : Nat) : Pending → List Callback → List DeployTapePairs.Row
  | _, [] => []
  | s, a :: rest =>
    let reply := step cap s a
    reply.added ++ if reply.success then additions cap reply.state rest else []

variable {cap : Nat} {s : Pending} {a : Callback} {callbacks : List Callback}
  {rows : List DeployTapePairs.Row} {u : Supply} {r : Full} {os : Outputs} {raw : Bytes}
  {plan : Schedule} {i : Nat} {t : Tape}

theorem stopped (no : (step cap s a).success = false) (rest : List Callback) :
    visit cap s (a :: rest) = ((step cap s a).state,false) ∧
    additions cap s (a :: rest) = (step cap s a).added := by
  simp [visit,additions,no]

theorem success (ok : (visit cap s callbacks).2 = true) :
    (visit cap s callbacks).1 = (run cap s callbacks).1 := by
  induction callbacks generalizing s with
  | nil => rfl
  | cons a rest ih =>
    cases yes : (step cap s a).success with
    | false =>
      rw [(stopped yes rest).1] at ok
      contradiction
    | true =>
      simp only [visit,yes,↓reduceIte] at ok ⊢
      exact ih ok

/-- A failed callback may retain a partial destination or refresh a
cached parser. The completed effect and charge arrays still agree. -/
theorem paired (h : Paired cap s rows) (callbacks : List Callback) :
    Paired cap (visit cap s callbacks).1 (rows ++ additions cap s callbacks) := by
  induction callbacks generalizing s rows with
  | nil => simpa only [visit,additions,List.append_nil] using h
  | cons a rest ih =>
    have next := DeployTapePushes.retain h a
    cases yes : (step cap s a).success with
    | false =>
      rw [(stopped yes rest).1,(stopped yes rest).2]
      exact next
    | true =>
      have tail := ih next
      rw [List.append_assoc] at tail
      simp only [visit,additions,yes,↓reduceIte]
      exact tail

/-- A success at the append position cannot have used the cached arm. -/
theorem grows (atEnd : a.index = s.effects.length) (ok : (step cap s a).success = true) :
    (step cap s a).state.effects.length = s.effects.length + 1 := by
  simp only [step,atEnd,↓reduceIte] at ok ⊢
  split at ok
  · contradiction
  · rename_i valid
    split at ok
    · rename_i room
      simp only [valid,room,↓reduceIte,DeployTapePushes.create] at ok ⊢
      split at ok
      · rename_i accepted
        split at ok
        · contradiction
        · simp only [accepted,↓reduceIte,DeployTapePushes.push,List.length_append,
            List.length_cons,List.length_nil]
      · contradiction
    · contradiction

theorem count (es : List Effect) (n : Nat) (start : s.effects.length = n)
    (ok : (visit cap s ((es.zipIdx n).map fun p => callback raw plan i p.2 p.1)).2 = true) :
    (visit cap s ((es.zipIdx n).map fun p => callback raw plan i p.2 p.1)).1.effects.length =
      n + es.length := by
  induction es generalizing n s with
  | nil => exact start
  | cons a rest ih =>
    simp only [List.zipIdx_cons,List.map_cons,visit] at ok ⊢
    cases yes : (step cap s (callback raw plan i n a)).success with
    | false => simp [yes] at ok
    | true =>
      simp only [yes,↓reduceIte] at ok ⊢
      have len := grows (a := callback raw plan i n a) start.symm yes
      rw [start] at len
      rw [ih (n+1) len ok,List.length_cons]
      omega

theorem full (ok : (visit t.effects.length empty (pass raw plan i t)).2 = true) :
    (result raw plan i t).effects.length = t.effects.length := by
  have all := count (s := empty) t.effects 0 rfl ok
  rw [Nat.zero_add] at all
  change (run t.effects.length empty (pass raw plan i t)).1.effects.length = _
  rw [← success ok]
  exact all

private theorem suffix (done : Filled u r os raw plan) (hit : r.tapes[i]? = some t)
    (n : Nat) (es : List Effect)
    (seen : ∀ j e, es[j]? = some e → t.effects[n+j]? = some e)
    (room : n + es.length ≤ t.effects.length)
    (pair : Paired t.effects.length s rows) (start : s.effects.length = n) :
    (visit t.effects.length s ((es.zipIdx n).map fun p => callback raw plan i p.2 p.1)).2 =
      true := by
  induction es generalizing n s rows with
  | nil => rfl
  | cons a rest ih =>
    have first : t.effects[n]? = some a := seen 0 a rfl
    have later : ∀ j e, rest[j]? = some e → t.effects[n+1+j]? = some e := by
      intro j e row
      rw [show n+1+j = n+(j+1) by omega]
      exact seen (j+1) e row
    rw [List.length_cons] at room
    have space : s.effects.length < t.effects.length := by omega
    let row := complete a (slots u os i n a)
    have pushed : step t.effects.length s (callback raw plan i n a) =
        DeployTapePushes.push s row fresh :=
      DeployTapePushes.inserted (x := slots u os i n a) pair start.symm space
        (assembled done hit first s.current)
    have next := ih (n+1) later (by omega) (DeployTapePushes.append pair space row fresh)
      (by simp [DeployTapePushes.push,start])
    simp only [List.zipIdx_cons,List.map_cons,visit,pushed]
    exact next

theorem ofFilled (done : Filled u r os raw plan) (hit : r.tapes[i]? = some t) :
    (visit t.effects.length empty (pass raw plan i t)).2 = true :=
  suffix done hit 0 t.effects (by intro j e h;simpa using h) (by simp)
    (DeployTapePushes.initial _) rfl

#print axioms stopped
#print axioms success
#print axioms paired
#print axioms grows
#print axioms count
#print axioms full
#print axioms ofFilled
end Fastpq.Security.DeployTapeTraversal
