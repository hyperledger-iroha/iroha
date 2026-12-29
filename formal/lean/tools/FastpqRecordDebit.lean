import FastpqPaymentWalk

/-! Residual counters for an arbitrary successful sequence of record
fields. Body lengths are debited before child costs. Flags, payload
access marks and the nested borrow do not select a new owner. -/
namespace Fastpq.Security.RecordDebit
open NoritoProof (Bytes)
open FieldDebit (Tls)
open TransactionFields
open NoritoScope (Usage remaining)
open SignatureCharge (balances)
open PaymentWalk (ops childState)
set_option maxHeartbeats 1300000
set_option maxRecDepth 12288
noncomputable section

structure Bill where
  elems : Nat
  bytes : Nat

instance : Add Bill := ⟨fun u v => ⟨u.elems + v.elems,u.bytes + v.bytes⟩⟩
instance : Zero Bill := ⟨⟨0,0⟩⟩

def applyBill (c : Bill) (b : Usage) := remaining b ⟨0,0,c.elems,c.bytes,0⟩

def Paid (s t : Tls) (c : Bill) :=
  t.active.ids = s.active.ids ∧ balances t = (balances s).map (applyBill c)

variable {s t u : Tls} {a b : Bill}

theorem zero (s : Tls) : Paid s s 0 := by
  change _ ∧ _ = List.map id _
  exact ⟨rfl,(List.map_id _).symm⟩

theorem join (first : Paid s t a) (last : Paid t u b) : Paid s u (a+b) := by
  refine ⟨last.1.trans first.1,?_⟩
  rw [last.2,first.2,List.map_map]
  apply congrArg (List.map · (balances s))
  funext k
  simp only [Function.comp_apply,applyBill,remaining,Nat.sub_sub]
  rfl

private theorem length {ptr flags bs n width}
    (ok : (methodRead s ptr flags bs).reply = .ok n width) :
    Paid s (afterRead s (methodRead s ptr flags bs)) ⟨0,n⟩ := by
  have h := FieldDebit.current64 s ptr flags bs
  change FieldDebit.observe s.active.ids (methodRead s ptr flags bs) = _ at h
  simp only [FieldDebit.observe,ok,FieldDebit.expected] at h
  split at h
  · cases h
  · rename_i l m _
    split at h
    · simp only [FieldDebit.debitReply] at h
      split at h
      · rename_i paid
        obtain ⟨eq,_,out⟩ := Prod.mk.inj h |>.imp_right Prod.mk.inj
        cases eq
        exact ⟨rfl,out.trans (NoritoScope.Order.balances .bytes _ _ paid)⟩
      · cases h
    · cases h

theorem taken {r off body} (ok : takeField methodRead r off s = ⟨.ok body,t⟩) :
    Paid s t ⟨0,body.bytes.length⟩ := by
  unfold takeField at ok
  split at ok
  · cases key : (methodRead s (r.base+off) r.flags (r.bytes.drop off)).reply with
    | ok n hdr =>
      simp only [key,Taken.mk.injEq] at ok
      obtain ⟨len,_,_⟩ := bodyLength _ _ _ _ _ ok.1
      rw [← ok.2,len]
      exact length key
    | _ => simp [key] at ok
  · simp at ok

abbrev Prices := Role → Bytes → Bill

def charges (p : Prices) : List (Role × Bytes) → Bill
  | [] => 0
  | (k,x)::xs => (⟨0,x.length⟩ + p k x) + charges p xs

variable {i : PaymentChildren.Budget} {p : Prices} {r : Record}
  {c : Cursor Bytes} {k : Role}

def Tariff (i : PaymentChildren.Budget) (p : Prices) :=
  ∀ k ∈ payloadOrder, ∀ ptr bs s t,
    PaymentChildren.child i k ptr bs s = (some bs.length,t) → Paid s t (p k bs)

private theorem decoded (price : Tariff i p) (mem : k ∈ payloadOrder) {body x}
    (pass : decode (ops i) newExact k body s = (.ok x,t)) :
    x = body.bytes ∧ Paid s t (p k body.bytes) := by
  have neq : k ≠ .signature := by intro eq;subst k;simp [payloadOrder] at mem
  have value := PayloadValues.child_value (ChargedPayment.preserves (PaymentChildren.inputs i))
    mem (congrArg Prod.fst pass)
  refine ⟨value,?_⟩
  have aux (z : Tls) {y} (eq : consume newExact body ((ops i).decode k body.ptr body.bytes z).1 = .ok y) :
      Paid z ((ops i).decode k body.ptr body.bytes z).2 (p k body.bytes) := by
    cases get : (ops i).decode k body.ptr body.bytes z with
    | mk res out =>
      rw [get] at eq
      cases res with
      | none => contradiction
      | some pair =>
        obtain ⟨v,n⟩ := pair
        have found := (ChargedPayment.projected (i := PaymentChildren.inputs i) neq get).2
        by_cases same : n = body.bytes.length
        · rw [same] at found
          exact price k mem _ _ _ _ found
        · simp [consume,newExact,same] at eq
  unfold decode at pass
  split at pass
  · obtain ⟨ok,rfl⟩ := Prod.mk.inj pass
    exact aux _ ok
  · split at pass
    · have no : (ops i).archivedZero k = false := rfl
      simp [no] at pass
    · obtain ⟨ok,rfl⟩ := Prod.mk.inj pass
      rw [ok]
      exact aux _ ok

private theorem fieldPaid (price : Tariff i p) (mem : k ∈ payloadOrder)
    (ok : (field methodRead newExact (ops i) r k c).failed = none) :
    let next := field methodRead newExact (ops i) r k c
    ∃ x, next.values = c.values ++ [(k,x)] ∧ Paid c.tls next.tls (⟨0,x.length⟩ + p k x) := by
  unfold field at ok ⊢
  cases h : takeField methodRead r c.offset c.tls with
  | mk val state =>
    rw [h] at ok
    cases val with
    | error => contradiction
    | ok body =>
      simp only at ok ⊢
      cases dec : decode (ops i) newExact k body state with
      | mk v out =>
        rw [dec] at ok
        cases v with
        | error => contradiction
        | ok x =>
          obtain ⟨value,child⟩ := decoded price mem dec
          subst x
          exact ⟨_,rfl,join (taken h) child⟩

private theorem stepPaid (price : Tariff i p) (mem : k ∈ payloadOrder)
    (ok : (step methodRead newExact (ops i) r c k).failed = none) :
    let next := step methodRead newExact (ops i) r c k
    ∃ x, next.values = c.values ++ [(k,x)] ∧ Paid c.tls next.tls (⟨0,x.length⟩ + p k x) := by
  cases live : c.failed with
  | some err => simp [step,live] at ok
  | none =>
    by_cases special : k = .instructions
    · let u := { c with tls := { c.tls with selected := some (sanitize r.flags) }, failed := none }
      have g : (field methodRead newExact (ops i) r k u).failed = none := by
        simpa only [u,step,live,Option.isSome_none,Bool.false_eq_true,
          ↓reduceIte,special,layout] using ok
      simp only [step,live,Option.isSome_none,Bool.false_eq_true,↓reduceIte,
        show (k = .instructions) = True by simp [special],layout]
      exact fieldPaid (c := u) (r := r) price mem g
    · simp only [step,live,Option.isSome_none,Bool.false_eq_true,↓reduceIte,special] at ok ⊢
      exact fieldPaid price mem ok

theorem walk (price : Tariff i p) {roles : List Role} (mem : ∀ k ∈ roles, k ∈ payloadOrder)
    (ok : (current (ops i) r roles c).failed = none) :
    let final := current (ops i) r roles c
    ∃ xs, final.values = c.values ++ xs ∧ Paid c.tls final.tls (charges p xs) := by
  induction roles generalizing c with
  | nil => exact ⟨[],(List.append_nil _).symm,zero _⟩
  | cons k ks ih =>
    let n := step methodRead newExact (ops i) r c k
    have yes : (current (ops i) r ks n).failed = none := ok
    have live : n.failed = none := by
      cases good : n.failed with
      | none => rfl
      | some err =>
        rw [stopped _ _ _ _ (by simp [good])] at yes
        exact good.symm.trans yes
    obtain ⟨x,before,first⟩ := stepPaid price (mem k (by simp)) live
    obtain ⟨xs,after,rest⟩ := ih (fun a h => mem a (List.mem_cons_of_mem _ h)) yes
    refine ⟨(k,x)::xs,?_,join first rest⟩
    change (current (ops i) r ks n).values = _
    change n.values = _ at before
    rw [after,before,List.append_assoc]
    rfl

theorem payloadPaid (price : Tariff i p) {ptr bs}
    (ok : (payload current (ops i) ptr bs s).failed = none) :
    let out := payload current (ops i) ptr bs s
    Paid s out.tls (charges p out.values) := by
  let recd := record ptr bs s
  let last := current (ops i) recd payloadOrder (PaymentWalk.start s)
  let c := layout recd.flags (current (ops i) recd payloadOrder) {tls := s}
  have pay (a : Cursor Bytes) (pass : (bindPayload (ops i) (finish recd a)).failed = none) :
      a.failed = none ∧ (bindPayload (ops i) (finish recd a)).values = a.values ∧
      balances (bindPayload (ops i) (finish recd a)).tls = balances a.tls ∧
      (bindPayload (ops i) (finish recd a)).tls.active.ids = a.tls.active.ids := by
    cases live : a.failed with
    | some err => simp [bindPayload,finish,live] at pass
    | none =>
      by_cases done : a.offset = recd.bytes.length
      · simp only [bindPayload,finish,live,done,Option.isSome_none,Bool.false_eq_true,↓reduceIte]
        exact ⟨True.intro,True.intro,rfl,rfl⟩
      · simp [bindPayload,finish,live,done] at pass
  obtain ⟨live,same,paid,ids⟩ := pay c ok
  have alive : last.failed = none := live
  obtain ⟨xs,vals,bill⟩ := walk price (fun _ h => h) alive
  change last.values = xs at vals
  change Paid s (bindPayload (ops i) (finish recd c)).tls
    (charges p (bindPayload (ops i) (finish recd c)).values)
  rw [same]
  change c.values = xs at vals
  rw [vals]
  exact ⟨ids.trans bill.1,paid.trans bill.2⟩

end
end Fastpq.Security.RecordDebit
