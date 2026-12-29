import FastpqTransactionBodies

/-! Recover each original field from the payload's own charged walk.
The induction invariant tracks the role order, the encodable body sizes
and the suffix at the live cursor. The child hypotheses describe byte
projections only. They do not assert that the enclosing payload is
canonical, that the read succeeds or that the values reconstruct it. -/

namespace Fastpq.Security.PayloadValues
open FieldDebit TransactionFields
open NoritoProof (Bytes)
set_option maxHeartbeats 800000
set_option maxRecDepth 8192
noncomputable section

structure Preserves (ops : Services Bytes) : Prop where
  construct : ∀ values, ops.construct values = CompactFields.pack (values.map Prod.snd)
  child : ∀ role ∈ payloadOrder, ∀ ptr bs s x used out,
    ops.decode role ptr bs s = (some (x,used),out) → x = bs
  empty : ∀ role ∈ payloadOrder, ops.archivedZero role = true → ∀ s x out,
    ops.empty role s = (some x,out) → x = []

variable {ops : Services Bytes} {r : Record} {role : Role} {b : Body}
  {s : Tls} {x : Bytes} {c : Cursor Bytes} {seen : List Role}

private theorem ordinary (p : Preserves ops) (member : role ∈ payloadOrder)
    (ok : consume newExact b (ops.decode role b.ptr b.bytes s).1 = .ok x) :
    x = b.bytes := by
  cases call : ops.decode role b.ptr b.bytes s with
  | mk value out =>
    cases value with
    | none => simp [call,consume] at ok
    | some pair =>
      obtain ⟨y,used⟩ := pair
      have exactBody := p.child role member _ _ _ _ _ _ call
      by_cases eq : used = b.bytes.length
      · simp [call,consume,newExact,eq] at ok
        exact ok.symm.trans exactBody
      · simp [call,consume,newExact,eq] at ok

theorem child_value (p : Preserves ops) (member : role ∈ payloadOrder)
    (ok : (decode ops newExact role b s).1 = .ok x) : x = b.bytes := by
  cases code : codec role with
  | true =>
    apply ordinary (s := s) p member
    simpa only [decode,code,↓reduceIte] using ok
  | false =>
    cases empty : b.bytes.isEmpty with
    | false =>
      apply ordinary (s := enter s b) p member
      simpa only [decode,code,empty,Bool.false_eq_true,↓reduceIte] using ok
    | true =>
      cases zero : ops.archivedZero role with
      | false => simp [decode,code,empty,zero] at ok
      | true =>
        cases call : ops.empty role s with
        | mk value out =>
          cases value with
          | none => simp [decode,code,empty,zero,call,Option.elim] at ok
          | some y =>
            simp [decode,code,empty,zero,call,Option.elim] at ok
            have bodyNil : b.bytes = [] := by simpa using empty
            exact ok.symm.trans ((p.empty role member zero _ _ _ call).trans bodyNil.symm)

private structure Covered (r : Record) (seen : List Role) (c : Cursor Bytes) : Prop where
  order : c.values.map Prod.fst = seen
  sized : CompactFields.Sized (c.values.map Prod.snd)
  bytes : r.bytes = CompactFields.pack (c.values.map Prod.snd) ++ r.bytes.drop c.offset

private theorem fieldCover (p : Preserves ops) (compact : r.flags &&& 2 != 0)
    (member : role ∈ payloadOrder) (prior : Covered r seen c)
    (ok : (field methodRead newExact ops r role c).failed = none) :
    Covered r (seen ++ [role]) (field methodRead newExact ops r role c) := by
  unfold field at ok ⊢
  cases read : (takeField methodRead r c.offset c.tls).result with
  | error err => simp [read] at ok
  | ok body =>
    simp only [read] at ok ⊢
    cases call : (decode ops newExact role body (takeField methodRead r c.offset c.tls).tls).1 with
    | error err => simp [call] at ok
    | ok v =>
      have eq := child_value p member call
      obtain ⟨small,_,suffix⟩ := TransactionSpans.body compact read
      constructor
      · simp only [List.map_append,List.map_cons,List.map_nil,prior.order]
      · simp only [List.map_append,List.map_cons,List.map_nil,eq]
        intro raw mem
        rcases List.mem_append.mp mem with old|last
        · exact prior.sized raw old
        · have : raw = body.bytes := by simpa using last
          exact this.symm ▸ small
      · simp only [List.map_append,List.map_cons,List.map_nil,eq,CompactFields.pack,
          List.flatMap_append,List.flatMap_cons,List.flatMap_nil,List.append_nil,List.append_assoc]
        exact prior.bytes.trans (congrArg (CompactFields.pack (c.values.map Prod.snd) ++ ·) suffix)

private theorem one (p : Preserves ops) (compact : r.flags &&& 2 != 0)
    (member : role ∈ payloadOrder) (prior : Covered r seen c)
    (ok : (step methodRead newExact ops r c role).failed = none) :
    Covered r (seen ++ [role]) (step methodRead newExact ops r c role) := by
  cases live : c.failed with
  | some err => simp [step,live] at ok
  | none =>
    by_cases special : role = .instructions
    · let inside := { c with failed := none, tls := { c.tls with selected := some (sanitize r.flags) } }
      have initial : Covered r seen inside := ⟨prior.order,prior.sized,prior.bytes⟩
      simp only [step,live,Option.isSome_none,Bool.false_eq_true,↓reduceIte,special,layout] at ok ⊢
      have result := fieldCover p compact (role := .instructions) (special ▸ member) initial ok
      exact ⟨result.order,result.sized,result.bytes⟩
    · simp only [step,live,Option.isSome_none,Bool.false_eq_true,↓reduceIte,special] at ok ⊢
      exact fieldCover p compact member ⟨prior.order,prior.sized,prior.bytes⟩ ok

private theorem covered (p : Preserves ops) (compact : r.flags &&& 2 != 0)
    (roles : List Role) (subset : ∀ role ∈ roles, role ∈ payloadOrder)
    (prior : Covered r seen c) (ok : (current ops r roles c).failed = none) :
    Covered r (seen ++ roles) (current ops r roles c) := by
  induction roles generalizing seen c with
  | nil => rw [List.append_nil]; exact prior
  | cons role roles ih =>
    let mid := step methodRead newExact ops r c role
    change (current ops r roles mid).failed = none at ok
    have live : mid.failed = none := by
      cases err : mid.failed with
      | none => rfl
      | some e =>
        rw [stopped ops r roles mid (by simp [err]),err] at ok
        contradiction
    have middle := one p compact (subset role (by simp)) prior live
    have result := ih (fun t ht => subset t (List.mem_cons_of_mem _ ht)) middle ok
    rw [List.append_assoc,List.singleton_append] at result
    exact result

private theorem terminal (r : Record) (c : Cursor Bytes)
    (ok : (bindPayload ops (TransactionFields.finish r c)).failed = none) :
    c.failed = none ∧ c.offset = r.bytes.length ∧
      (bindPayload ops (TransactionFields.finish r c)).values = c.values := by
  cases live : c.failed with
  | some e => simp [bindPayload,TransactionFields.finish,live] at ok
  | none =>
    by_cases done : c.offset = r.bytes.length
    · simp [bindPayload,TransactionFields.finish,live,done]
    · simp [bindPayload,TransactionFields.finish,live,done] at ok

variable {ptr : Nat} {bs : Bytes}

/-- Every role is present exactly where the record decoder returned it.
The nine read bodies are the actual child values, in the same order. -/
theorem payload_fields (preserve : Preserves ops) (compact : s.effective &&& 2 != 0)
    (ok : (payload current ops ptr bs s).failed = none) :
    let fields := (payload current ops ptr bs s).values
    fields.map Prod.fst = payloadOrder ∧
      CompactFields.read 9 bs = some (fields.map Prod.snd) := by
  let r := record ptr bs s
  let start : Cursor Bytes := { tls := { s with selected := some (sanitize r.flags) } }
  let out := current ops r payloadOrder start
  have final := terminal (ops := ops) r (layout r.flags (current ops r payloadOrder) {tls := s}) ok
  have live : out.failed = none := final.1
  have done : out.offset = bs.length := final.2.1
  have vals : (payload current ops ptr bs s).values = out.values := final.2.2
  have initial : Covered r [] start :=
    ⟨rfl,by simp [start,CompactFields.Sized],by simp [start,CompactFields.pack]⟩
  have cover : Covered r payloadOrder out :=
    covered preserve compact payloadOrder (fun _ member => member) initial live
  have raw : bs = CompactFields.pack (out.values.map Prod.snd) ++ bs.drop out.offset := cover.bytes
  rw [done,List.drop_length,List.append_nil] at raw
  have size : (out.values.map Prod.snd).length = 9 := by
    rw [List.length_map,← List.length_map (f := Prod.fst),cover.order]
    rfl
  dsimp only
  rw [vals]
  exact ⟨cover.order,CompactFields.read_iff.mpr ⟨size,cover.sized,raw⟩⟩

theorem payload_value (preserve : Preserves ops) (compact : s.effective &&& 2 != 0)
    (ok : (payload current ops ptr bs s).failed = none) :
    ops.construct (payload current ops ptr bs s).values = bs := by
  rw [preserve.construct]
  exact (CompactFields.read_iff.mp (payload_fields preserve compact ok).2).2.2.symm

/-- The envelope's payload value is the byte slice passed to its nested
payload decoder. No second parse or independent choice of children. -/
theorem pay_value {t : TransactionBodies.Trace Bytes}
    (real : TransactionBodies.Realized ops ptr bs s t)
    (preserve : Preserves ops) : t.pay.value = t.pay.body.bytes :=
  real.made.trans (payload_value preserve real.inner_compact real.inner_ok)

end
end Fastpq.Security.PayloadValues
