import FastpqTransactionSpans

/-! Invert a successful compact SignedTransaction walk. Each recorded body
comes from the charged read at that offset. The value attached to a role
is the return of its child on that body. The payload uses the recursive
decoder on the same bytes and TLS frame. As in TransactionFields, the
unchanged codecs are parameters. archivedZero is the projection of
norito::core::archived_payload_size::<T>() == 0. -/

namespace Fastpq.Security.TransactionBodies
open FieldDebit TransactionFields
open NoritoProof (Bytes)
set_option maxHeartbeats 900000
set_option maxRecDepth 8192
noncomputable section

variable {α : Type}

structure Event (α : Type) where
  start : Nat
  body : Body
  value : α
  before : Tls
  charged : Tls
  after : Tls

structure Trace (α : Type) where
  sig : Event α
  pay : Event α
  multi : Event α
  wit : Event α

def SliceCall (ops : Services α) (role : Role) (e : Event α) : Prop :=
  ∃ out, ops.decode role e.body.ptr e.body.bytes (enter e.charged e.body) =
      (some (e.value,e.body.bytes.length),out) ∧
    e.after = leave e.charged { out with
      payload := mark e.body.ptr e.body.bytes.length out.payload }

/-- The reader obtains the live budget at the start of this field. The
child sees the resulting counters, including the charge for its body. -/
structure Decoded (ops : Services α) (r : Record) (role : Role) (e : Event α) : Prop where
  taken : takeField methodRead r e.start e.before = ⟨.ok e.body,e.charged⟩
  child : decode (nested current ops) newExact role e.body e.charged = (.ok e.value,e.after)

structure Ordered (ops : Services α) (r : Record) (s : Tls) (t : Trace α) : Prop where
  sig : Decoded ops r .signature t.sig
  pay : Decoded ops r .payload t.pay
  multi : Decoded ops r .multisig t.multi
  wit : Decoded ops r .witness t.wit
  start : t.sig.start = 0
  offPay : t.pay.start = t.sig.body.stop
  offMulti : t.multi.start = t.pay.body.stop
  offWit : t.wit.start = t.multi.body.stop
  done : t.wit.body.stop = r.bytes.length
  first : t.sig.before = s
  guard : t.pay.before = { t.sig.after with selected := some (sanitize r.flags) }
  afterPay : t.multi.before = t.pay.after
  afterMulti : t.wit.before = t.multi.after

structure Realized (ops : Services α) (ptr : Nat) (bs : Bytes) (s : Tls) (t : Trace α) : Prop where
  ordered : Ordered ops (record ptr bs s) s t
  envelope : CompactFields.read 4 bs =
    some [t.sig.body.bytes,t.pay.body.bytes,t.multi.body.bytes,t.wit.body.bytes]
  signature : ops.decode .signature t.sig.body.ptr t.sig.body.bytes t.sig.charged =
    (some (t.sig.value,t.sig.body.bytes.length),t.sig.after)
  multisig : ops.archivedZero .multisig = false → SliceCall ops .multisig t.multi
  witness : ops.archivedZero .witness = false → SliceCall ops .witness t.wit
  nonempty : t.pay.body.bytes ≠ []
  inner_compact : (enter t.pay.charged t.pay.body).effective &&& 2 != 0
  inner_ok : (payload current ops t.pay.body.ptr t.pay.body.bytes
    (enter t.pay.charged t.pay.body)).failed = none
  consumed : (payload current ops t.pay.body.ptr t.pay.body.bytes
    (enter t.pay.charged t.pay.body)).offset = t.pay.body.bytes.length
  made : t.pay.value = ops.construct (payload current ops t.pay.body.ptr t.pay.body.bytes
    (enter t.pay.charged t.pay.body)).values
  parts : ∃ xs, CompactFields.read 9 t.pay.body.bytes = some xs
  values : (signed current ops ptr bs s).values =
    [(.signature,t.sig.value),(.payload,t.pay.value),(.multisig,t.multi.value),(.witness,t.wit.value)]
  attempted : (signed current ops ptr bs s).attempted =
    [(.signature,t.sig.start),(.payload,t.pay.start),(.multisig,t.multi.start),(.witness,t.wit.start)]

variable {ops : Services α} {r : Record} {role : Role} {e : Event α}

theorem Decoded.charge (d : Decoded ops r role e) :
    let h := methodRead e.before (r.base+e.start) r.flags (r.bytes.drop e.start)
    ∃ hdr, h.reply = .ok e.body.bytes.length hdr ∧
      e.charged = afterRead e.before h ∧ e.body.stop = e.start+hdr+e.body.bytes.length := by
  have t := d.taken
  unfold takeField at t
  split at t
  · cases key : (methodRead e.before (r.base+e.start) r.flags (r.bytes.drop e.start)).reply with
    | ok n hdr =>
      simp only [key,Taken.mk.injEq] at t
      obtain ⟨len,stop,_⟩ := bodyLength _ _ _ _ _ t.1
      exact ⟨hdr,by rw [len]; exact key,t.2.symm,by rw [len]; exact stop⟩
    | _ => simp [key] at t
  · simp at t

private theorem consumedValue (x : Option (α × Nat)) (b : Body) (v : α)
    (ok : consume newExact b x = .ok v) : x = some (v,b.bytes.length) := by
  cases x with
  | none => contradiction
  | some p =>
    obtain ⟨y,n⟩ := p
    by_cases eq : n = b.bytes.length
    · simp [consume,newExact,eq] at ok
      rw [eq,ok]
    · simp [consume,newExact,eq] at ok

private theorem sigValue (d : Decoded ops r .signature e) :
    ops.decode .signature e.body.ptr e.body.bytes e.charged =
      (some (e.value,e.body.bytes.length),e.after) := by
  have h := d.child
  change (consume newExact e.body
      (ops.decode .signature e.body.ptr e.body.bytes e.charged).1,
      (ops.decode .signature e.body.ptr e.body.bytes e.charged).2) = _ at h
  rw [Prod.mk.injEq] at h
  exact Prod.ext (consumedValue _ _ _ h.1) h.2

private theorem sliceValue (d : Decoded ops r role e) (slice : codec role = false)
    (nonzero : ops.archivedZero role = false) :
    e.body.bytes ≠ [] ∧ SliceCall (nested current ops) role e := by
  have h := d.child
  have size : (nested current ops).archivedZero role = false := nonzero
  cases empty : e.body.bytes.isEmpty with
  | true => simp [decode,slice,empty,size] at h
  | false =>
    simp only [decode,slice,empty,Bool.false_eq_true,↓reduceIte,Prod.mk.injEq] at h
    obtain ⟨used,returned⟩ := h
    refine ⟨by intro eq; simp [eq] at empty,
      ((nested current ops).decode role e.body.ptr e.body.bytes (enter e.charged e.body)).2,
      Prod.ext (consumedValue _ _ _ used) rfl,?_⟩
    rw [used] at returned
    exact returned.symm

private theorem otherValue (d : Decoded ops r role e) (slice : codec role = false)
    (other : role ≠ .payload) (nonzero : ops.archivedZero role = false) : SliceCall ops role e := by
  have call := (sliceValue d slice nonzero).2
  simpa only [SliceCall,nested,other,↓reduceIte] using call

private theorem compactSanitize (f : UInt8) (compact : f &&& 2 != 0) :
    sanitize f &&& 2 != 0 := by
  unfold sanitize
  split
  · decide
  · rw [UInt8.and_assoc]; exact compact

private theorem compactPayload (d : Ordered ops r s t) (compact : r.flags &&& 2 != 0) :
    (enter t.pay.charged t.pay.body).effective &&& 2 != 0 := by
  obtain ⟨_,_,eq,_⟩ := d.pay.charge
  have selected : t.pay.charged.selected = some (sanitize r.flags) := by
    rw [eq]
    change t.pay.before.selected = _
    rw [d.guard]
  change sanitize t.pay.charged.effective &&& 2 != 0
  apply compactSanitize
  unfold Tls.effective
  rw [selected]
  exact compactSanitize _ compact

private theorem innerValue (d : Decoded ops r .payload e)
    (nonzero : ops.archivedZero .payload = false) :
    let p := payload current ops e.body.ptr e.body.bytes (enter e.charged e.body)
    e.body.bytes ≠ [] ∧ p.failed = none ∧ p.offset = e.body.bytes.length ∧
      e.value = ops.construct p.values := by
  obtain ⟨present,out,child,_⟩ := sliceValue d rfl nonzero
  let p := payload current ops e.body.ptr e.body.bytes (enter e.charged e.body)
  change ((if p.failed.isSome then none else some (ops.construct p.values,p.offset)),p.tls) =
    (some (e.value,e.body.bytes.length),out) at child
  cases good : p.failed with
  | some err => simp [good] at child
  | none =>
    simp only [good,Option.isSome_none,Bool.false_eq_true,↓reduceIte,Prod.mk.injEq,
      Option.some.injEq] at child
    exact ⟨present,good,child.1.2,child.1.1.symm⟩

private theorem raw (d : Ordered ops r s t) (compact : r.flags &&& 2 != 0) :
    CompactFields.read 4 r.bytes =
      some [t.sig.body.bytes,t.pay.body.bytes,t.multi.body.bytes,t.wit.body.bytes] := by
  have piece {role : Role} {e : Event α} (h : Decoded ops r role e) :=
    TransactionSpans.body (r := r) (off := e.start) (s := e.before) (b := e.body)
      compact (congrArg Taken.result h.taken)
  obtain ⟨a,_,sa⟩ := piece d.sig
  obtain ⟨b,_,sb⟩ := piece d.pay
  obtain ⟨c,_,sc⟩ := piece d.multi
  obtain ⟨f,_,sf⟩ := piece d.wit
  refine CompactFields.read_iff.mpr ⟨rfl,?_,?_⟩
  · simp [CompactFields.Sized,a,b,c,f]
  · rw [d.start,List.drop_zero,← d.offPay,sb,← d.offMulti,sc,← d.offWit,sf,
      d.done,List.drop_length] at sa
    exact sa

private structure Link (ops : Services α) (r : Record) (c out : Cursor α)
    (role : Role) (e : Event α) : Prop where
  event : Decoded ops r role e
  start : e.start = c.offset
  before : e.before = c.tls
  stop : out.offset = e.body.stop
  after : out.tls = e.after
  attempts : out.attempted = c.attempted ++ [(role,e.start)]
  values : out.values = c.values ++ [(role,e.value)]

private theorem invert {c out : Cursor α} (plain : role ≠ .instructions)
    (stepEq : out = step methodRead newExact (nested current ops) r c role)
    (ok : out.failed = none) : ∃ e, Link ops r c out role e := by
  rw [stepEq] at ok
  cases live : c.failed with
  | some err => simp [step,live] at ok
  | none =>
    have action : out = field methodRead newExact (nested current ops) r role c := by
      rw [stepEq]
      simp only [step,live,Option.isSome_none,Bool.false_eq_true,↓reduceIte,plain]
    have good := action.symm.trans stepEq
    rw [← good] at ok
    cases read : takeField methodRead r c.offset c.tls with
    | mk result charged =>
      cases result with
      | error err => simp [field,read] at ok
      | ok b =>
        cases call : decode (nested current ops) newExact role b charged with
        | mk value post =>
          cases value with
          | error err => simp [field,read,call] at ok
          | ok v =>
            refine ⟨⟨c.offset,b,v,c.tls,charged,post⟩,
              ⟨read,call⟩,rfl,rfl,?_,?_,?_,?_⟩ <;>
              simp only [action,field,read,call]

private def select (f : UInt8) (c : Cursor α) : Cursor α :=
  { c with tls := { c.tls with selected := some (sanitize f) } }

private theorem opened (f : UInt8) (body : Cursor α → Cursor α) (c : Cursor α)
    (ok : (layout f body c).failed = none) :
    c.failed = none ∧ (body (select f c)).failed = none ∧
      (layout f body c).values = (body (select f c)).values ∧
      (layout f body c).attempted = (body (select f c)).attempted := by
  cases live : c.failed with
  | some err => simp [layout,live] at ok
  | none =>
    have run : layout f body c = { body (select f c) with
        tls := { (body (select f c)).tls with selected := c.tls.selected } } := by
      unfold layout
      split
      · rename_i bad; simp [live] at bad
      · rfl
    rw [run] at ok ⊢
    exact ⟨rfl,ok,rfl,rfl⟩

private theorem finished (r : Record) (c : Cursor α)
    (ok : (TransactionFields.finish r c).failed = none) :
    c.failed = none ∧ c.offset = r.bytes.length ∧
      (TransactionFields.finish r c).values = c.values ∧
      (TransactionFields.finish r c).attempted = c.attempted := by
  cases live : c.failed with
  | some err => simp [TransactionFields.finish,live] at ok
  | none =>
    by_cases eq : c.offset = r.bytes.length
    · simp [TransactionFields.finish,live,eq]
    · simp [TransactionFields.finish,live,eq] at ok

private theorem prior (ops : Services α) (r : Record) (c : Cursor α) (role : Role)
    (ok : (step methodRead newExact ops r c role).failed = none) : c.failed = none := by
  cases live : c.failed with
  | some err => simp [step,live] at ok
  | none => rfl

/-- The compact record is the concatenation of the four exact children
observed in the successful computation. The inner payload cannot use the
zero-sized archive branch. Its fields and constructed value are the ones
passed back to the envelope. -/
theorem signed_exact {ptr : Nat} {bs : Bytes} {s : Tls}
    (compact : s.effective &&& 2 != 0)
    (nonzero : ops.archivedZero .payload = false)
    (ok : (signed current ops ptr bs s).failed = none) :
    ∃ t : Trace α, Realized ops ptr bs s t := by
  let recd := record ptr bs s
  let service := nested current ops
  let start : Cursor α := { tls := s }
  let run := step methodRead newExact service recd
  let first := run start .signature
  let guarded := select recd.flags first
  let p := run guarded .payload
  let m := run p .multisig
  let w := run m .witness
  let tail := fun c => TransactionFields.finish recd
    (current service recd [.payload,.multisig,.witness] c)
  have inside := opened recd.flags tail first ok
  have last := finished recd w inside.2.1
  have multiOk := prior service recd m .witness last.1
  have payOk := prior service recd p .multisig multiOk
  obtain ⟨sig,hs⟩ := invert (ops := ops) (r := recd) (c := start)
    (role := .signature) (by decide) rfl inside.1
  obtain ⟨pay,hp⟩ := invert (ops := ops) (r := recd) (c := guarded)
    (role := .payload) (by decide) rfl payOk
  obtain ⟨multi,hm⟩ := invert (ops := ops) (r := recd) (c := p)
    (role := .multisig) (by decide) rfl multiOk
  obtain ⟨wit,hw⟩ := invert (ops := ops) (r := recd) (c := m)
    (role := .witness) (by decide) rfl last.1
  let t : Trace α := ⟨sig,pay,multi,wit⟩
  have guardTls : guarded.tls = { sig.after with selected := some (sanitize recd.flags) } :=
    congrArg (fun tls : Tls => { tls with selected := some (sanitize recd.flags) }) hs.after
  have order : Ordered ops recd s t :=
    ⟨hs.event,hp.event,hm.event,hw.event,hs.start,hp.start.trans hs.stop,
      hm.start.trans hp.stop,hw.start.trans hm.stop,hw.stop.symm.trans last.2.1,hs.before,
      hp.before.trans guardTls,hm.before.trans hp.after,hw.before.trans hm.after⟩
  have layoutOk := compactPayload order compact
  obtain ⟨present,good,size,made⟩ := innerValue order.pay nonzero
  refine ⟨t,order,raw order compact,sigValue order.sig,
    otherValue order.multi rfl (by decide),otherValue order.wit rfl (by decide),
    present,layoutOk,good,size,made,TransactionSpans.payload_fields layoutOk good,?_,?_⟩
  · have result : (signed current ops ptr bs s).values = w.values :=
      inside.2.2.1.trans last.2.2.1
    have sigVals : guarded.values = [(.signature,sig.value)] := hs.values
    rw [result,hw.values,hm.values,hp.values,sigVals]
    rfl
  · have result : (signed current ops ptr bs s).attempted = w.attempted :=
      inside.2.2.2.trans last.2.2.2
    have sigEvents : guarded.attempted = [(.signature,sig.start)] := hs.attempts
    rw [result,hw.attempts,hm.attempts,hp.attempts,sigEvents]
    rfl

end
end Fastpq.Security.TransactionBodies
