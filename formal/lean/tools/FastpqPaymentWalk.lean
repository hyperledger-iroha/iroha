import FastpqPaymentChildren

/-! Locate every successful payment child at the cursor reached by
running its actual predecessors. The inner instruction layout guard
selects the record flags before reading even its length prefix. -/
namespace Fastpq.Security.PaymentWalk
open NoritoProof (Bytes)
open FieldDebit (Tls)
open TransactionFields
open PaymentChildren (Budget inputs child)
open ChargedPayment (services)
set_option maxHeartbeats 1300000
set_option maxRecDepth 12288
noncomputable section

def ops (i : Budget) := services (inputs i)

def selected (r : Record) (c : Cursor Bytes) (k : Role) : Tls :=
  if k = .instructions then { c.tls with selected := some (sanitize r.flags) } else c.tls

def childState (k : Role) (b : Body) (s : Tls) :=
  if codec k then s else enter s b

def Call (i : Budget) (r : Record) (off : Nat) (s : Tls) (k : Role) (bs : Bytes) : Prop :=
  ∃ b charged out,
    takeField methodRead r off s = ⟨.ok b,charged⟩ ∧ b.bytes = bs ∧
    child i k b.ptr bs (childState k b charged) = (some bs.length,out)

def Located (i : Budget) (r : Record) (start : Cursor Bytes)
    (roles : List Role) (kv : Role × Bytes) : Prop :=
  ∃ pre rest, roles = pre ++ kv.1::rest ∧
    let c := current (ops i) r pre start
    c.failed = none ∧ Call i r c.offset (selected r c kv.1) kv.1 kv.2

variable {i : Budget} {c : Cursor Bytes} {k : Role} {r : Record} {kv : Role × Bytes}

private theorem child_ok {s : Tls} {b : Body} {x : Bytes} (mem : k ∈ payloadOrder)
    (ok : (decode (ops i) newExact k b s).1 = .ok x) :
    ∃ out, child i k b.ptr b.bytes (childState k b s) = (some b.bytes.length,out) := by
  have neq : k ≠ .signature := by intro eq;subst k;simp [payloadOrder] at mem
  have used : consume newExact b
      ((ops i).decode k b.ptr b.bytes (childState k b s)).1 = .ok x := by
    cases code : codec k with
    | true => simpa only [decode,childState,code,↓reduceIte] using ok
    | false =>
      cases empty : b.bytes.isEmpty with
      | true =>
        have size : (ops i).archivedZero k = false := rfl
        simp [decode,code,empty,size] at ok
      | false => simpa only [decode,code,empty,Bool.false_eq_true,↓reduceIte,childState] using ok
  cases get : (ops i).decode k b.ptr b.bytes (childState k b s) with
  | mk res out =>
    rw [get] at used
    cases res with
    | none => contradiction
    | some pair =>
      obtain ⟨y,n⟩ := pair
      have found := (ChargedPayment.projected (i := inputs i) neq get).2
      by_cases same : n = b.bytes.length
      · rw [same] at found
        exact ⟨out,found⟩
      · simp [consume,newExact,same] at used

private theorem field_ok (mem : k ∈ payloadOrder)
    (hit : kv ∈ (field methodRead newExact (ops i) r k c).values) :
    kv ∈ c.values ∨ (kv.1 = k ∧ Call i r c.offset c.tls k kv.2) := by
  unfold field at hit
  cases taken : takeField methodRead r c.offset c.tls with
  | mk val charged =>
    rw [taken] at hit
    cases val with
    | error => exact Or.inl hit
    | ok b =>
      cases got : (decode (ops i) newExact k b charged).1 with
      | error => simp [got] at hit; exact Or.inl hit
      | ok x =>
        have val := PayloadValues.child_value (ChargedPayment.preserves (inputs i)) mem got
        obtain ⟨out,pass⟩ := child_ok mem got
        simp only [got,List.mem_append,List.mem_singleton] at hit
        rcases hit with prior|rfl
        · exact Or.inl prior
        · subst x
          exact Or.inr ⟨rfl,b,charged,out,taken,rfl,pass⟩

private theorem one (mem : k ∈ payloadOrder)
    (hit : kv ∈ (step methodRead newExact (ops i) r c k).values) :
    kv ∈ c.values ∨ (c.failed = none ∧ kv.1 = k ∧
      Call i r c.offset (selected r c k) k kv.2) := by
  cases live : c.failed with
  | some err => exact Or.inl (by simpa [step,live] using hit)
  | none =>
    have result : kv ∈ c.values ∨ (kv.1 = k ∧
        Call i r c.offset (selected r c k) k kv.2) := by
      by_cases special : k = .instructions
      · let u := { c with tls := { c.tls with selected := some (sanitize r.flags) } }
        have next : kv ∈ (field methodRead newExact (ops i) r k u).values := by
          simpa only [u,step,live,Option.isSome_none,Bool.false_eq_true,
            ↓reduceIte,special,layout] using hit
        rw [selected,show (if k = .instructions then
          { c.tls with selected := some (sanitize r.flags) } else c.tls) = u.tls by simp [u,special]]
        exact field_ok mem next
      · simp only [step,live,Option.isSome_none,Bool.false_eq_true,
          ↓reduceIte,special,selected] at hit ⊢
        exact field_ok mem hit
    exact result.imp_right (fun p => ⟨rfl,p⟩)

theorem walk {roles : List Role} (subset : ∀ x ∈ roles, x ∈ payloadOrder)
    (hit : kv ∈ (current (ops i) r roles c).values) :
    kv ∈ c.values ∨ Located i r c roles kv := by
  induction roles generalizing c with
  | nil => exact Or.inl hit
  | cons k ks ih =>
    have later := ih (c := step methodRead newExact (ops i) r c k)
      (fun x mem => subset x (List.mem_cons_of_mem _ mem)) hit
    rcases later with early|⟨pre,rest,eq,call⟩
    · rcases one (subset k (by simp)) early with old|⟨live,eq,call⟩
      · exact Or.inl old
      · subst k
        exact Or.inr ⟨[],ks,rfl,live,call⟩
    · exact Or.inr ⟨k::pre,rest,congrArg (k::·) eq,call⟩

def start (s : Tls) : Cursor Bytes :=
  { tls := { s with selected := some (sanitize s.effective) } }

theorem fields {ptr bs s} {x : PayloadWire.Fields}
    (ok : (payload current (ops i) ptr bs s).failed = none)
    (compact : s.effective &&& 2 != 0)
    (typed : PayloadWire.parse bs = some x) (fit : bs.length < 2^64)
    (hit : kv ∈ List.zip payloadOrder (PayloadWire.parts x)) :
    Located i (record ptr bs s) (start s) payloadOrder kv := by
  let recd := record ptr bs s
  let last := current (ops i) recd payloadOrder (start s)
  have values : (payload current (ops i) ptr bs s).values = last.values := by
    have stable (u : Cursor Bytes) :
        (bindPayload (ops i) (TransactionFields.finish recd u)).values = u.values := by
      cases live : u.failed <;> by_cases done : u.offset = recd.bytes.length <;>
        simp [bindPayload,TransactionFields.finish,live,done]
    exact stable (layout recd.flags (current (ops i) recd payloadOrder) {tls := s})
  obtain ⟨order,read⟩ := PayloadValues.payload_fields (ChargedPayment.preserves (inputs i)) compact ok
  have exactParts := Option.some.inj (read.symm.trans (PayloadWire.fields typed fit).1)
  rw [← List.zip_of_prod order exactParts] at hit
  change kv ∈ (payload current (ops i) ptr bs s).values at hit
  rw [values] at hit
  exact (walk (fun _ h => h) hit).resolve_left (by simp [start])

end
end Fastpq.Security.PaymentWalk
