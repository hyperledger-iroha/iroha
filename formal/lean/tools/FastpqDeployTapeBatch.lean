import FastpqDeployTapeInputs

/-! Replay the promotions of a complete tape in order. A promotion
collects five successful decoder runs from the original record or the
retired asset. Each run includes its retained attempts. The control
schedule and nonnumeric fields come from the enclosing walk.
DeployTapePushes.delivered also covers subsequent cached callbacks. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::struct EffectDestination {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::let mut effect = field
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::effects.push_reserved(effect.value);
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::ledger.push_reserved(effect.custody);
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::custody.parser = None;
namespace Fastpq.Security.DeployTapeBatch
open DeployTapePushes (Callback Pending Output Paired run moveOut)
open DeployTapePairs (Destination filled complete fresh)
open DeployTapeInputs (Filled Schedule slots)
open DeployTapeDeposit (Outputs charges)
open DeployTapeAllocate (Supply Issued)
open DeployTapePools (Recovered)
open DeployArchiveRecord (Limits Context)
open DeployArchiveRead (Full Tape)
open FundedTape (Effect)
open NoritoProof (Bytes)
set_option maxHeartbeats 780000
set_option maxRecDepth 12288

def promote (raw : Bytes) (plan : Schedule) (i j : Nat) (e : Effect) :
    Destination → Destination × Bool := fun old =>
  match e.op with
  | .retire a => ({retired := some a},true)
  | _ =>
    match DeployTapePairs.gather
        (fun k => DeployTapeInputs.decode raw i j k (plan i j k)) with
    | none => (old,false)
    | some x => (filled e x,true)

/-- Only fresh branches are taken during the promotion pass. Cached
checks use the same source bytes and do not change the paired values. -/
def callback (raw : Bytes) (plan : Schedule) (i j : Nat) (e : Effect) : Callback :=
  ⟨j,e,promote raw plan i j e,true,fun k =>
    DeployTapeInputs.last ((DeployTapeInputs.field raw i j k).getD []) (plan i j k),true⟩

def pass (raw : Bytes) (plan : Schedule) (i : Nat) (t : Tape) :=
  t.effects.zipIdx.map fun p => callback raw plan i p.2 p.1

def result (raw : Bytes) (plan : Schedule) (i : Nat) (t : Tape) : Output :=
  moveOut (run t.effects.length DeployTapePushes.empty (pass raw plan i t)).1

variable {P : Type} [DecidableEq P] {c : Context P} {u : Supply}
  {r : Full} {lim : Limits} {g : Issued u r lim} {os : Outputs} {t : Tape}
  {raw : Bytes} {budget i j : Nat} {stable : Bool} {e : Effect} {plan : Schedule}

theorem assembled (done : Filled u r os raw plan) (hit : r.tapes[i]? = some t)
    (row : t.effects[j]? = some e) (old : Destination) :
    promote raw plan i j e old = (filled e (slots u os i j e),true) := by
  have gather (on : DeployTapePrefix.base e.op < 440) :
      DeployTapePairs.gather (fun k => DeployTapeInputs.decode raw i j k (plan i j k)) =
        some (slots u os i j e) := by
    have eq : (fun k => DeployTapeInputs.decode raw i j k (plan i j k)) =
        (fun k => some (slots u os i j e k)) := funext fun k => done i t hit j e row k on
    rw [eq,DeployTapePairs.gathered]
  cases tag : e.op with
  | retire => simp only [promote,tag,filled]
  | transfer | mint | burn =>
    have on : DeployTapePrefix.base e.op < 440 := by simp [tag,DeployTapePrefix.base,DeployTapePrefix.width]
    simp only [promote,tag,gather on]

def rows (u : Supply) (os : Outputs) (i : Nat) (t : Tape) :=
  t.effects.zipIdx.map fun p => complete p.1 (slots u os i p.2 p.1)

theorem sequence (done : Filled u r os raw plan) (hit : r.tapes[i]? = some t)
    (n : Nat) (es : List Effect)
    (suffix : ∀ j e, es[j]? = some e → t.effects[n+j]? = some e)
    (room : n + es.length ≤ t.effects.length)
    {s : Pending} {prior : List DeployTapePairs.Row}
    (pair : Paired t.effects.length s prior) (count : s.effects.length = n) :
    (run t.effects.length s ((es.zipIdx n).map fun p => callback raw plan i p.2 p.1)).2 =
      (es.zipIdx n).map fun p => complete p.1 (slots u os i p.2 p.1) := by
  induction es generalizing n s prior with
  | nil => rfl
  | cons a tail ih =>
    have first : t.effects[n]? = some a := suffix 0 a rfl
    have next : ∀ j e, tail[j]? = some e → t.effects[n+1+j]? = some e := by
      intro j e seen
      rw [show n+1+j = n+(j+1) by omega]
      exact suffix (j+1) e seen
    rw [List.length_cons] at room
    let one := complete a (slots u os i n a)
    have space : s.effects.length < t.effects.length := by omega
    have pushed : DeployTapePushes.step t.effects.length s (callback raw plan i n a) =
        DeployTapePushes.push s one fresh :=
      DeployTapePushes.inserted (x := slots u os i n a) pair count.symm space
        (assembled done hit first s.current)
    have continueRun := ih (n+1) next (by omega)
      (DeployTapePushes.append pair space one fresh)
      (by simp [DeployTapePushes.push,count])
    simp only [List.zipIdx_cons,List.map_cons,run,pushed,continueRun]
    rfl

theorem paired (done : Filled u r os raw plan) (hit : r.tapes[i]? = some t) :
    result raw plan i t =
      ⟨(rows u os i t).map DeployTapePairs.Row.effect,
       (rows u os i t).map DeployTapePushes.retired⟩ := by
  have all : (run t.effects.length DeployTapePushes.empty (pass raw plan i t)).2 =
      rows u os i t := sequence done hit 0 t.effects
        (by intro j e h;simpa using h) (by simp) (DeployTapePushes.initial _) rfl
  have h := DeployTapePushes.history (DeployTapePushes.initial t.effects.length)
    (pass raw plan i t)
  rw [all,List.nil_append] at h
  exact DeployTapePushes.moved h

theorem delivered (ok : Recovered c g os budget raw stable)
    (done : Filled u r os raw plan) (hit : r.tapes[i]? = some t) (row : t.effects[j]? = some e) :
    (result raw plan i t).effects[j]? = some e ∧
    (result raw plan i t).ledger[j]? = some ⟨none,charges u os i j e⟩ := by
  have eq := DeployTapePushes.value (DeployTapeInputs.inputs ok done hit row)
  have idx : t.effects.zipIdx[j]? = some (e,j) := by simp [List.getElem?_zipIdx,row]
  rw [paired done hit]
  simp only [rows,List.getElem?_map,idx,Option.map_some,eq,DeployTapePushes.retired]
  exact ⟨True.intro,rfl⟩

#print axioms assembled
#print axioms sequence
#print axioms paired
#print axioms delivered
end Fastpq.Security.DeployTapeBatch
