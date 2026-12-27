import Sumeragi.HybridAccounting

/-!
# Timeout message reuse in the isolated paired verifier

The BLS verifier groups entries by reported view before encoding. The
paired adapter finds a checked message by its seat key. Prove the byte
counts at that boundary and identify the first matching message. Assumes
unique committee keys for the lookup result only. No claim about the
adapter's compiled code or the cost of its maps and allocations.
-/

namespace Sumeragi.HybridGroups

open CompiledVerifierProgram (Verifier committeeQ)
open CompiledTcVerifierProgram (TcEntry Groups groupPush scan verifyTc MultiAggregate tmoGroups)
open TmoEncoderProgram (tmoBytes)
open HybridAccounting (timeoutBytes timeoutTotal highs)

private def byKey (w : Option UInt64 → Nat) (g : Groups) :=
  (g.map (fun p => p.2.length * w p.1)).sum

private def once (w : Option UInt64 → Nat) (g : Groups) :=
  (g.map (fun p => w p.1)).sum

private theorem pushCost (w : Option UInt64 → Nat) (g : Groups) (k : Option UInt64) (pk : Nat) :
    byKey w (groupPush g k pk) = byKey w g + w k ∧
    once w (groupPush g k pk) ≤ once w g + w k := by
  induction g with
  | nil => simp [groupPush, byKey, once]
  | cons p g ih =>
    rcases p with ⟨x, keys⟩
    unfold groupPush
    split
    · subst x
      simp [byKey, once, Nat.add_mul] <;> omega
    · split <;> simp [byKey, once] at ih ⊢ <;> omega

private theorem scanCost (w : Option UInt64 → Nat) {members : List Nat} {view : UInt64}
    {prev : Option Nat} {g g' : Groups} {es : List TcEntry}
    (ok : scan members view prev g es = .ok g') :
    let total := (es.map (fun e => w e.hq)).sum
    byKey w g' = byKey w g + total ∧ once w g' ≤ once w g + total := by
  induction es generalizing g prev with
  | nil =>
    simp [scan] at ok
    simp [ok]
  | cons e es ih =>
    unfold scan at ok
    split at ok
    · cases ok
    split at ok
    · cases ok
    next pk _ =>
      split at ok
      · cases ok
      have base := pushCost w g e.hq pk
      have rest := ih ok
      simp only [List.map_cons, List.sum_cons]
      omega

private theorem ones {α : Type} (es : List α) : (es.map (fun _ => 1)).sum = es.length := by
  induction es <;> simp_all [Nat.add_comm]

/-- The message groups of this successful multi-verification contain
exactly q keys. Charging once per group never exceeds charging by seat. -/
theorem charges {v : Verifier} {bls : RouteCertificate.Aggregate} {multi : MultiAggregate}
    {tc : CompiledTcVerifierProgram.TimeoutCert}
    (ok : verifyTc v bls multi tmoBytes tc = .ok ()) :
    let q := committeeQ v.members.length
    let total := 102 * q + 8 * highs tc.entries
    ∃ g, scan v.members tc.view none [] tc.entries = .ok g ∧
      let msgs := tmoGroups tmoBytes tc g
      multi msgs tc.aggSig = true ∧ msgs.length ≤ q ∧
      (msgs.map (fun p => p.1.length)).sum = q ∧
      (msgs.map (fun p => p.1.length * p.2.length)).sum = total ∧
      (msgs.map (fun p => p.2.length)).sum ≤ total := by
  obtain ⟨_, _, _, size, g, checked, _, success⟩ :=
    CompiledTcVerifier.verifyTcInner_ok (b:=true) ok
  have key := scanCost (fun _ => 1) checked
  have msg := scanCost (fun k => (tmoBytes
    ⟨tc.instanceId, tc.epoch, tc.epochContext, tc.height, tc.view, k⟩).length) checked
  have total := timeoutTotal tc tc.entries
  rw [size] at total
  simp only [byKey, once, List.map_nil, List.sum_nil, Nat.zero_add,
    Nat.mul_one, ones, size] at key msg
  dsimp only
  refine ⟨g, checked, success, ?_⟩
  simp only [tmoGroups, List.length_map, List.map_map, Function.comp_def]
  exact ⟨key.2, key.1, msg.1.trans total, Nat.le_trans msg.2 (Nat.le_of_eq total)⟩

private def AllKeys (P : Option UInt64 → Nat → Prop) (g : Groups) : Prop :=
  ∀ p ∈ g, ∀ k ∈ p.2, P p.1 k

private theorem pushAll {P : Option UInt64 → Nat → Prop} {g : Groups}
    {x : Option UInt64} {pk : Nat} (before : AllKeys P g) (here : P x pk) :
    AllKeys P (groupPush g x pk) := by
  induction g with
  | nil => simpa [AllKeys, groupPush]
  | cons p g ih =>
    rcases p with ⟨y, keys⟩
    simp [AllKeys] at before ih
    unfold groupPush
    split
    · subst y
      simp [AllKeys]
      refine ⟨?_, before.2⟩
      rintro k (mem | rfl)
      · exact before.1 k mem
      · exact here
    · split
      · simpa [AllKeys, here] using before
      · simp [AllKeys]
        exact ⟨before.1, ih before.2⟩

private theorem scanAll {P : Option UInt64 → Nat → Prop} {members : List Nat} {view : UInt64}
    {prev : Option Nat} {g g' : Groups} {es : List TcEntry}
    (ok : scan members view prev g es = .ok g') (before : AllKeys P g)
    (each : ∀ e ∈ es, ∀ pk, members[e.signer]? = some pk → P e.hq pk) :
    AllKeys P g' := by
  induction es generalizing g prev with
  | nil => simp [scan] at ok; exact ok ▸ before
  | cons e es ih =>
    unfold scan at ok
    split at ok
    · cases ok
    split at ok
    · cases ok
    next pk hpk =>
      split at ok
      · cases ok
      exact ih ok (pushAll before (each e (List.mem_cons_self ..) pk hpk))
        (fun e' he => each e' (List.mem_cons_of_mem _ he))

private theorem sameEntry {es : List TcEntry} {e f : TcEntry}
    (ordered : es.Pairwise (fun a b => a.signer < b.signer)) (he : e ∈ es)
    (hf : f ∈ es) (same : e.signer = f.signer) : e = f := by
  obtain ⟨i, hi, rfl⟩ := List.mem_iff_getElem.mp he
  obtain ⟨j, hj, rfl⟩ := List.mem_iff_getElem.mp hf
  rcases Nat.lt_trichotomy i j with lt | eq | gt
  · exact absurd same (Nat.ne_of_lt (List.pairwise_iff_getElem.mp ordered i j hi hj lt))
  · subst j; rfl
  · exact absurd same.symm (Nat.ne_of_lt (List.pairwise_iff_getElem.mp ordered j i hj hi gt))

/-- A successful scan places a seat's key only under its signed report.
Thus searching the checked groups for the first occurrence of that key
recovers the canonical message even when many reports share a view. -/
theorem firstMessage {members : List Nat} {tc : CompiledTcVerifierProgram.TimeoutCert}
    {g : Groups} (unique : members.Nodup)
    (ok : scan members tc.view none [] tc.entries = .ok g) (e : TcEntry) (he : e ∈ tc.entries) :
    ∃ k, members[e.signer]? = some k ∧
      ((tmoGroups tmoBytes tc g).find? (fun p => decide (k ∈ p.1))).map Prod.snd =
        some (tmoBytes ⟨tc.instanceId, tc.epoch, tc.epochContext, tc.height, tc.view, e.hq⟩) := by
  obtain ⟨_, ordered, keys, _, covers, _⟩ := CompiledTcVerifier.scan_ok ok
  obtain ⟨k, hk⟩ := keys e he
  refine ⟨k, hk, ?_⟩
  have exactGroup : AllKeys (fun x y => y = k → x = e.hq) g := by
    refine scanAll ok (by simp [AllKeys]) ?_
    intro f hf y hy same
    subst y
    have lt := (List.getElem?_eq_some_iff.mp hk).1
    have eq := (List.getElem?_inj lt unique).mp (hk.trans hy.symm)
    rw [sameEntry ordered he hf eq]
  cases found : (tmoGroups tmoBytes tc g).find? (fun p => decide (k ∈ p.1)) with
  | none =>
    obtain ⟨keys, pair, member⟩ := covers e he k hk
    have inside := List.mem_map_of_mem (f := fun p : Option UInt64 × List Nat =>
      (p.2, tmoBytes ⟨tc.instanceId, tc.epoch, tc.epochContext, tc.height, tc.view, p.1⟩)) pair
    exact absurd (decide_eq_true member) (List.find?_eq_none.mp found _ inside)
  | some p =>
    have matchKey := List.find?_some found
    have member : k ∈ p.1 := of_decide_eq_true matchKey
    obtain ⟨pair, inside, rfl⟩ := List.mem_map.mp (List.mem_of_find?_eq_some found)
    simp only [Option.map_some, exactGroup pair inside k member rfl]

end Sumeragi.HybridGroups
