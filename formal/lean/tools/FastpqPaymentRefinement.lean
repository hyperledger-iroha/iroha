import FastpqPaymentAccounting

/-! Success refinement for an entire signed record. Equality of the
successful child results and stores suffices. A failed child may stop
in the middle of a reservation, so its store need not agree with that
of an evaluator which tests all the resource guards at once. -/
namespace Fastpq.Security.PaymentRefinement
open TransactionFields
open FieldDebit (Tls)
open PaymentChildren (Budget Compound)
open PaymentWalk (ops)
open NoritoProof (Bytes)
set_option maxHeartbeats 1200000
set_option maxRecDepth 12288
noncomputable section

structure Extends (f g : Services Bytes) : Prop where
  child : ∀ k ptr bs s x, (f.decode k ptr bs s).1 = some x →
    g.decode k ptr bs s = f.decode k ptr bs s
  empty : g.empty = f.empty
  zero : g.archivedZero = f.archivedZero
  construct : g.construct = f.construct
  attach : g.bindAttachments = f.bindAttachments

variable {f g : Services Bytes} {c : Cursor Bytes} {r : Record} {k : Role}

private theorem decoded (sim : Extends f g) {b s x}
    (ok : (decode f newExact k b s).1 = .ok x) :
    decode g newExact k b s = decode f newExact k b s := by
  have same (t : Tls)
      (pass : consume newExact b (f.decode k b.ptr b.bytes t).1 = .ok x) :
      g.decode k b.ptr b.bytes t = f.decode k b.ptr b.bytes t := by
    cases h : (f.decode k b.ptr b.bytes t).1 with
    | none => rw [h] at pass;contradiction
    | some v => exact sim.child _ _ _ _ _ h
  by_cases codecK : codec k = true
  · simp only [decode,codecK,↓reduceIte] at ok ⊢
    rw [same s ok]
  by_cases empty : b.bytes.isEmpty = true
  · simp only [decode,codecK,empty,Bool.false_eq_true,↓reduceIte,sim.zero,sim.empty]
  simp only [decode,codecK,empty,Bool.false_eq_true,↓reduceIte] at ok ⊢
  rw [same _ ok]

private theorem fieldOk (sim : Extends f g)
    (ok : (field methodRead newExact f r k c).failed = none) :
    field methodRead newExact g r k c = field methodRead newExact f r k c := by
  unfold field at ok ⊢
  cases t : takeField methodRead r c.offset c.tls with
  | mk value charged =>
    rw [t] at ok
    cases value with
    | error => contradiction
    | ok b =>
      simp only at ok ⊢
      cases h : (decode f newExact k b charged).1 with
      | error => rw [h] at ok;contradiction
      | ok x => rw [decoded sim h,h]

theorem layoutOk (flags : UInt8) (read read' : Cursor Bytes → Cursor Bytes)
    (agree : ∀ c, (read c).failed = none → read' c = read c)
    (ok : (layout flags read c).failed = none) :
    layout flags read' c = layout flags read c := by
  unfold layout at ok ⊢
  split
  · rfl
  · rename_i live
    simp only [live,Bool.false_eq_true,↓reduceIte] at ok
    rw [agree _ ok]

private theorem stepOk (sim : Extends f g)
    (ok : (step methodRead newExact f r c k).failed = none) :
    step methodRead newExact g r c k = step methodRead newExact f r c k := by
  unfold step at ok ⊢
  split
  · rfl
  · rename_i live
    simp only [live,Bool.false_eq_true,↓reduceIte] at ok
    split
    · rename_i yes
      subst k
      simp only [↓reduceIte] at ok
      exact layoutOk _ _ _ (fun _ => fieldOk sim) ok
    · rename_i no
      simp only [no,↓reduceIte] at ok
      exact fieldOk sim ok

theorem walk (sim : Extends f g) (xs : List Role)
    (ok : (current f r xs c).failed = none) :
    current g r xs c = current f r xs c := by
  induction xs generalizing c with
  | nil => rfl
  | cons k ks ih =>
    let n := step methodRead newExact f r c k
    have rest : (current f r ks n).failed = none := ok
    have alive : n.failed = none := by
      cases hc : n.failed with
      | none => rfl
      | some err =>
        rw [stopped _ _ _ _ (by simp [hc]),hc] at rest
        contradiction
    change current g r ks (step methodRead newExact g r c k) = current f r ks n
    rw [stepOk sim alive]
    exact ih rest

private theorem finishOk (ok : (finish r c).failed = none) : c.failed = none := by
  cases h : c.failed with
  | none => rfl
  | some err => simp [finish,h] at ok

theorem inner (sim : Extends f g) {ptr bs s}
    (ok : (payload current f ptr bs s).failed = none) :
    payload current g ptr bs s = payload current f ptr bs s := by
  let recd := record ptr bs s
  let last := layout recd.flags (current f recd payloadOrder) {tls := s}
  have before : (finish recd last).failed = none := by
    change (bindPayload f (finish recd last)).failed = none at ok
    cases hc : (finish recd last).failed with
    | none => rfl
    | some err => simp [bindPayload,hc] at ok
  have same := layoutOk recd.flags (current f recd payloadOrder) (current g recd payloadOrder)
    (fun _ => walk sim _) (finishOk before)
  change bindPayload g (finish recd (layout recd.flags (current g recd payloadOrder) {tls := s})) =
    bindPayload f (finish recd last)
  rw [same]
  unfold last
  simp only [bindPayload,sim.attach,sim.construct]

theorem recursive (sim : Extends f g) :
    Extends (nested current f) (nested current g) := by
  refine ⟨?_,sim.empty,sim.zero,sim.construct,sim.attach⟩
  intro k ptr bs s x pass
  by_cases p : k = .payload
  · simp only [nested,p,↓reduceIte] at pass ⊢
    cases h : (payload current f ptr bs s).failed with
    | some e => simp [h] at pass
    | none => rw [inner sim h,sim.construct,h]
  · simp only [nested,p,↓reduceIte] at pass ⊢
    exact sim.child _ _ _ _ _ pass

theorem envelope (sim : Extends f g) {ptr bs s}
    (ok : (signed current f ptr bs s).failed = none) :
    signed current g ptr bs s = signed current f ptr bs s := by
  let recd := record ptr bs s
  let first := current (nested current f) recd [.signature] {tls := s}
  let tail := fun (svc : Services Bytes) (c : Cursor Bytes) => finish recd
    (current (nested current svc) recd [.payload,.multisig,.witness] c)
  have res : (layout recd.flags (tail f) first).failed = none := ok
  have live : first.failed = none := by
    cases h : first.failed with
    | none => rfl
    | some err => simp [layout,h] at res
  change layout recd.flags (tail g)
    (current (nested current g) recd [.signature] {tls := s}) = layout recd.flags (tail f) first
  rw [walk (recursive sim) _ live]
  exact layoutOk _ _ _ (fun _ p => congrArg (finish recd)
    (walk (recursive sim) _ (finishOk p))) res

/-- Refining a debit schedule is allowed to change how much work precedes
a refusal. Successful requests must agree on the entire resulting store. -/
structure Agrees (i j : Budget) : Prop where
  bases : j.bases = i.bases
  grants : j.grant = i.grant
  success : ∀ k ptr bs s t, i.effects k ptr bs s = (true,t) ↔ j.effects k ptr bs s = (true,t)

variable {i j : Budget} {ptr : Nat} {bs raw : Bytes} {s : Tls}

theorem Agrees.symm (a : Agrees i j) : Agrees j i :=
  ⟨a.bases.symm,a.grants.symm,fun k p b u t => (a.success k p b u t).symm⟩

open PaymentChildren (child consumeBody compound inputs decoder)

private theorem compound_ok (a : Agrees i j) {role : Compound} {n}
    (ok : (compound i role ptr bs s).1 = some n) :
    compound j role ptr bs s = compound i role ptr bs s := by
  cases p : i.effects role ptr bs s with
  | mk yes t =>
    cases yes with
    | false => simp [compound,p,consumeBody] at ok
    | true => simp only [compound,p,(a.success _ _ _ _ _).mp p]

private theorem child_ok (a : Agrees i j) {n}
    (ok : (child i k ptr bs s).1 = some n) :
    child j k ptr bs s = child i k ptr bs s := by
  cases k <;> simp only [child,a.bases,a.grants] <;> exact compound_ok a ok

theorem Agrees.extend (a : Agrees i j) : Extends (ops i) (ops j) := by
  refine ⟨?_,rfl,rfl,rfl,rfl⟩
  intro role p b u x ok
  by_cases sig : role = .signature
  · subst role
    have hb := a.bases
    have hg := a.grants
    cases i
    cases j
    cases hb
    cases hg
    rfl
  simp only [ops,inputs,ChargedPayment.services,sig,↓reduceIte] at ok ⊢
  obtain ⟨n,ok,_⟩ := Option.bind_eq_some_iff.mp ok
  rw [child_ok a ok]

theorem parsed (a : Agrees i j) {e}
    (pass : ChargedPayment.envelope (decoder i ptr s) raw = some e) :
    ChargedPayment.envelope (decoder j ptr s) raw = some e ∧
    signed current (ops j) (ptr+1) (raw.drop 1) s =
      signed current (ops i) (ptr+1) (raw.drop 1) s := by
  change ChargedPayment.parse (inputs i) ptr s raw = some e at pass
  change ChargedPayment.parse (inputs j) ptr s raw = some e ∧ _
  unfold ChargedPayment.parse at pass ⊢
  split at pass
  · rename_i body
    split at pass
    · rename_i flags
      dsimp only at pass
      split at pass
      · rename_i done
        have same := envelope a.extend (ptr := ptr+1) (bs := body) (s := s)
          (Option.isNone_iff_eq_none.mp done)
        refine ⟨?_,same⟩
        unfold ops at same
        simp only [flags,↓reduceIte,same,done,pass]
      · contradiction
    · contradiction
  · contradiction

theorem readable (a : Agrees i j) :
    ChargedSelection.Readable (decoder i ptr s) raw ↔
      ChargedSelection.Readable (decoder j ptr s) raw :=
  ⟨fun ⟨e,h⟩ => ⟨e,(parsed a h).1⟩,fun ⟨e,h⟩ => ⟨e,(parsed a.symm h).1⟩⟩

open FieldRealization FixedAirInputs

theorem decision {σ : Type} (v : Verifier.Profile Base Extension) (p : Bytes)
    (h : StatementVerifier.Program) (code : RustLib.Failure → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) (q : IteratorExecution.Request) (calls : Oracle.Table)
    (a : Agrees i j) :
    ChargedSelection.execute v p h code f (decoder i ptr s) q calls =
      ChargedSelection.execute v p h code f (decoder j ptr s) q calls := by
  apply Option.ext
  intro result
  rw [ChargedSelection.exact_gate,ChargedSelection.exact_gate,readable a]

end
end Fastpq.Security.PaymentRefinement
