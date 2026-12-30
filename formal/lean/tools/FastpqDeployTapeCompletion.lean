import FastpqDeployTapeResolve
import FastpqDeployTapeBatch

/-! Completion of an ordered promotion pass. A callback appends at most
one pair. A failed field walk loses its opportunity to append, and no
later callback can make up the missing row in a pass with one callback
per effect. The visit schedule is an input to the field decoder. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::impl DecodeField<1, Vec<FastpqExecutionEffectV1>> for PendingFastpqEffectsDecodeV1 {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::effects.push_reserved(effect.value);
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::ledger.push_reserved(effect.custody);
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::pub fn finish(&mut self) -> Result<AllocatedFastpqEffectsV1, Error> {
namespace Fastpq.Security.DeployTapeCompletion
open DeployTapeAllocate (Supply Issued)
open DeployArchiveRead (Full Tape)
open DeployTapeBatch (pass callback result promote)
open DeployTapeInputs (Schedule decode)
open DeployTapeDeposit (Outputs)
open DeployTapePrefix (base width)
open DeployTapeRetained (Owned)
open DeployTapePairs (gather Destination)
open DeployTapePushes (Callback Pending step create cache refused push run empty history initial lengths)
open FundedTape (Effect)
open NoritoProof (Bytes)
set_option maxHeartbeats 720000
set_option maxRecDepth 12288

theorem progress (cap : Nat) (s : Pending) (a : Callback) :
    (step cap s a).added.length ≤ 1 ∧
    ((step cap s a).added.length = 1 → (a.fields s.current).2 = true) := by
  unfold step
  split
  · simp [refused]
  split
  · split
    · simp only [create]
      split
      · rename_i accepted
        split <;> simp [refused,push,accepted]
      · simp [refused]
    · simp [refused]
  split
  · rename_i e _
    rw [(cache s a e).2.2.2]
    simp
  · simp [refused]

theorem coverage (cap : Nat) (s : Pending) (as : List Callback) :
    (run cap s as).2.length ≤ as.length ∧
    ((run cap s as).2.length = as.length →
      ∀ a ∈ as, ∃ d : Destination, (a.fields d).2 = true) := by
  induction as generalizing s with
  | nil => simp [run]
  | cons a as ih =>
    obtain ⟨one,ok⟩ := progress cap s a
    obtain ⟨rest,all⟩ := ih (step cap s a).state
    simp only [run,List.length_append,List.length_cons]
    refine ⟨by omega,?_⟩
    intro count b mem
    rcases List.mem_cons.mp mem with rfl|tail
    · exact ⟨s.current,ok (by omega)⟩
    · exact all (by omega) b tail

theorem required (f : Fin 5 → Option Owned) (ok : gather f ≠ none) (k : Fin 5) :
    (f k).isSome = true := by
  obtain ⟨x,h⟩ := Option.ne_none_iff_exists'.mp ok
  obtain ⟨_,a,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨_,b,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨_,c,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨_,d,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨_,e,_⟩ := Option.bind_eq_some_iff.mp h
  have choices : k = 0 ∨ k = 1 ∨ k = 2 ∨ k = 3 ∨ k = 4 := by omega
  rcases choices with rfl|rfl|rfl|rfl|rfl <;> simp [a,b,c,d,e]

theorem active {raw : Bytes} {plan : Schedule} {i j : Nat} {e : Effect} {d : Destination}
    (ok : (promote raw plan i j e d).2 = true) (on : base e.op < 440) (k : Fin 5) :
    (decode raw i j k (plan i j k)).isSome = true := by
  apply required (fun p => decode raw i j p (plan i j p)) _ k
  intro failed
  cases tag : e.op <;> simp [tag,base,width,promote,failed] at on ok

theorem paired (raw : Bytes) (plan : Schedule) (i : Nat) (t : Tape) :
    (result raw plan i t).effects.length = (result raw plan i t).ledger.length := by
  obtain ⟨fx,ld⟩ := lengths (history (initial t.effects.length) (pass raw plan i t))
  simp only [result,DeployTapePushes.moveOut,List.length_map]
  exact fx.trans ld.symm

theorem necessary {raw : Bytes} {plan : Schedule} {i : Nat} {t : Tape}
    (count : (result raw plan i t).effects.length = t.effects.length)
    {j : Nat} {e : Effect} (row : t.effects[j]? = some e) (k : Fin 5)
    (on : base e.op < 440) : (decode raw i j k (plan i j k)).isSome = true := by
  have fx := (lengths (history (initial t.effects.length) (pass raw plan i t))).1
  rw [List.nil_append] at fx
  have len : (run t.effects.length empty (pass raw plan i t)).2.length =
      (pass raw plan i t).length := by
    rw [← fx]
    simpa only [pass,List.length_map,List.length_zipIdx,result,DeployTapePushes.moveOut] using count
  have mem : callback raw plan i j e ∈ pass raw plan i t :=
    List.mem_map.mpr ⟨(e,j),List.mk_mem_zipIdx_iff_getElem?.mpr row,rfl⟩
  obtain ⟨d,h⟩ := (coverage _ _ _).2 len _ mem
  exact active (d := d) h on k

theorem exactCount {u : Supply} {r : Full} {raw : Bytes} {plan : Schedule}
    {lim : DeployArchiveRecord.Limits} {g : Issued u r lim} {os : Outputs}
    {hist : DeployTapeLifetimes.Heap} (steps : DeployTapeDeposit.History g os hist) :
    (∀ i t, r.tapes[i]? = some t →
      (result raw plan i t).effects.length = t.effects.length) ↔
    DeployTapeResolve.passed r raw plan = true := by
  constructor
  · intro counts
    apply DeployTapeResolve.passed_iff.mpr
    intro i t hit j e row k on
    exact necessary (counts i t hit) row k on
  · intro ok i t hit
    rw [DeployTapeBatch.paired ((DeployTapeResolve.accepted steps).mp ok) hit]
    simp [DeployTapeBatch.rows]

#print axioms progress
#print axioms coverage
#print axioms required
#print axioms active
#print axioms paired
#print axioms necessary
#print axioms exactCount
end Fastpq.Security.DeployTapeCompletion
