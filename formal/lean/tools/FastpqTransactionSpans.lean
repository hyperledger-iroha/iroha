import FastpqTransactionFields

/-! Successful charged prefix reads give a unique compact encoding.
Recover the actual field bytes in the admitted slice, including the
offset at which the next field starts. -/
namespace Fastpq.Security.TransactionSpans
open FieldDebit TransactionFields
open NoritoProof (Bytes digits)
set_option maxHeartbeats 900000
set_option maxRecDepth 8192

theorem minimal (k : Nat) (later : Bool) (bs : Bytes) (n size : Nat)
    (ok : groups k later bs = some (n,size)) :
    (later = true → 0 < n) ∧ size = (digits k n).length ∧ bs = digits k n ++ bs.drop size := by
  induction k generalizing later bs n size with
  | zero => contradiction
  | succ k ih =>
    cases bs with
    | nil => contradiction
    | cons b bs =>
      rw [groups] at ok
      split at ok
      · rename_i byte
        split at ok
        · contradiction
        · rename_i valid
          cases ok
          rw [digits]
          simp only [byte,↓reduceIte]
          exact ⟨fun eq => Nat.pos_of_ne_zero (fun bad => valid (.inl ⟨eq,bad⟩)),
            rfl,by simp⟩
      · rename_i high
        obtain ⟨⟨q,u⟩,next,same⟩ := Option.map_eq_some_iff.mp ok
        cases same
        obtain ⟨more,length,rest⟩ := ih true bs q u next
        have pos := more rfl
        have := b.toNat_lt
        have large : ¬ b.toNat-128+128*q < 128 := by omega
        have part : (b.toNat-128+128*q)/128 = q := by omega
        have rem : 128+(b.toNat-128+128*q)%128 = b.toNat := by omega
        rw [digits]
        simp only [large,↓reduceIte,rem,part]
        refine ⟨by omega,?_,?_⟩
        · simp only [List.length_cons];omega
        · rw [Nat.add_comm 1, List.drop_succ_cons,List.cons_append,List.cons.injEq]
          exact ⟨by simp,rest⟩

theorem encoded_prefix {s : Tls} {ptr n used : Nat} {flags : UInt8} {bs : Bytes}
    (compact : flags &&& 2 != 0)
    (ok : (methodRead s ptr flags bs).reply = .ok n used) :
    n < 2^64 ∧ used = (digits 10 n).length ∧ bs = digits 10 n ++ bs.drop used := by
  unfold methodRead charged at ok
  cases read : readPrefix flags bs with
  | none => simp [read] at ok
  | some pair =>
    obtain ⟨m,k⟩ := pair
    simp only [read] at ok
    split at ok
    · unfold FieldDebit.finish at ok
      split at ok
      · split at ok
        · cases ok
          have bound := FieldDebit.width _ _ _ _ read
          simp only [readPrefix,compact,↓reduceIte] at read
          exact ⟨bound,(minimal _ _ _ _ _ read).2⟩
        · contradiction
      · contradiction
    · contradiction

theorem body {r : Record} {off : Nat} {s : Tls} {b : Body}
    (compact : r.flags &&& 2 != 0)
    (ok : (takeField methodRead r off s).result = .ok b) :
    b.bytes.length < 2^64 ∧ b.stop ≤ r.bytes.length ∧
      r.bytes.drop off = CompactFields.wrap b.bytes ++ r.bytes.drop b.stop := by
  unfold takeField at ok
  split at ok
  · cases key : (methodRead s (r.base+off) r.flags (r.bytes.drop off)).reply with
    | ok n hdr =>
      simp only [key] at ok
      change extent r off hdr n = .ok b at ok
      obtain ⟨fit,_,eq⟩ := encoded_prefix compact key
      obtain ⟨len,_,_⟩ := bodyLength _ _ _ _ _ ok
      refine ⟨by omega,?_,?_⟩
      · simp only [extent] at ok
        split at ok
        · contradiction
        split at ok
        · contradiction
        split at ok
        · cases ok;assumption
        · contradiction
      · rw [CompactFields.wrap,len,List.append_assoc,eq]
        simp only [extent] at ok
        split at ok
        · contradiction
        split at ok
        · contradiction
        split at ok
        · cases ok
          rw [List.drop_drop]
          have splitBytes := List.take_append_drop n (r.bytes.drop (off+hdr))
          rw [List.drop_drop] at splitBytes
          exact congrArg (digits 10 n ++ ·) splitBytes.symm
        · contradiction
    | _ => simp [key] at ok
  · contradiction

variable {α : Type} {r : Record} {ops : Services α} {c : Cursor α}

def Chunk (r : Record) (start stop : Nat) :=
  ∃ bs : Bytes, bs.length < 2^64 ∧ r.bytes.drop start = CompactFields.wrap bs ++ r.bytes.drop stop

private theorem chunk (compact : r.flags &&& 2 != 0) (role : Role)
    (ok : (field methodRead newExact ops r role c).failed = none) :
    Chunk r c.offset (field methodRead newExact ops r role c).offset := by
  unfold field at ok ⊢
  cases read : (takeField methodRead r c.offset c.tls).result with
  | error e => simp [read] at ok
  | ok b =>
    simp only [read] at ok ⊢
    cases dec : (decode ops newExact role b (takeField methodRead r c.offset c.tls).tls).1 with
    | error e => simp [dec] at ok
    | ok x =>
      simp only
      obtain ⟨size,_,bytes⟩ := body compact read
      exact ⟨b.bytes,size,bytes⟩

theorem one (compact : r.flags &&& 2 != 0) (role : Role)
    (ok : (step methodRead newExact ops r c role).failed = none) :
    Chunk r c.offset (step methodRead newExact ops r c role).offset := by
  cases live : c.failed with
  | some e => simp [step,live] at ok
  | none =>
    by_cases instr : role = .instructions
    · simp only [step,live,Option.isSome_none,Bool.false_eq_true,↓reduceIte,instr,layout] at ok ⊢
      exact chunk compact .instructions
        (ops := ops) (c := { c with failed := none, tls := { c.tls with selected := some (sanitize r.flags) } }) ok
    · simp only [step,live,Option.isSome_none,Bool.false_eq_true,↓reduceIte,instr] at ok ⊢
      exact chunk compact role ok

theorem split_record (compact : r.flags &&& 2 != 0) (roles : List Role)
    (ok : (current ops r roles c).failed = none) :
    ∃ xs : List Bytes, xs.length = roles.length ∧ CompactFields.Sized xs ∧
      r.bytes.drop c.offset = CompactFields.pack xs ++ r.bytes.drop (current ops r roles c).offset := by
  induction roles generalizing c with
  | nil => exact ⟨[],rfl,by simp [CompactFields.Sized],rfl⟩
  | cons a rest ih =>
    let mid := step methodRead newExact ops r c a
    change (current ops r rest mid).failed = none at ok
    have first : mid.failed = none := by
      cases failed : mid.failed with
      | none => rfl
      | some e =>
        rw [stopped ops r rest mid (by simp [failed]),failed] at ok
        contradiction
    obtain ⟨bs,fit,raw⟩ := one (ops := ops) (c := c) compact a first
    obtain ⟨xs,size,sized,tailBytes⟩ := ih ok
    refine ⟨bs::xs,by simp [size],?_,?_⟩
    · intro b mem
      rcases List.mem_cons.mp mem with h|h
      · exact h.symm ▸ fit
      · exact sized b h
    · change r.bytes.drop c.offset = (CompactFields.wrap bs ++ CompactFields.pack xs) ++
        r.bytes.drop (current ops r rest mid).offset
      change r.bytes.drop c.offset = CompactFields.wrap bs ++ r.bytes.drop mid.offset at raw
      rw [raw,tailBytes,List.append_assoc]

private theorem finished (ok : (TransactionFields.finish r c).failed = none) :
    c.failed = none ∧ c.offset = r.bytes.length := by
  cases live : c.failed with
  | some e => simp [TransactionFields.finish,live] at ok
  | none =>
    by_cases eq : c.offset = r.bytes.length
    · exact ⟨rfl,eq⟩
    · simp [TransactionFields.finish,live,eq] at ok

theorem canonical (compact : r.flags &&& 2 != 0) (roles : List Role)
    (start : c.offset = 0)
    (ok : (TransactionFields.finish r (current ops r roles c)).failed = none) :
    ∃ xs, CompactFields.read roles.length r.bytes = some xs := by
  let out := current ops r roles c
  have complete : out.failed = none ∧ out.offset = r.bytes.length := finished ok
  obtain ⟨xs,size,small,bytes⟩ := split_record (ops := ops) (c := c) compact roles complete.1
  refine ⟨xs,CompactFields.read_iff.mpr ⟨size,small,?_⟩⟩
  change r.bytes.drop c.offset = CompactFields.pack xs ++ r.bytes.drop out.offset at bytes
  simpa only [start,complete.2,List.drop_zero,List.drop_length,List.append_nil] using bytes

private theorem bound (ok : (bindPayload ops c).failed = none) : c.failed = none := by
  cases live : c.failed with
  | some e => simp [bindPayload,live] at ok
  | none => rfl

theorem payload_fields {s : Tls} {ptr : Nat} {bs : Bytes} (compact : s.effective &&& 2 != 0)
    (ok : (payload current ops ptr bs s).failed = none) :
    ∃ xs, CompactFields.read 9 bs = some xs := by
  let recd := record ptr bs s
  let start : Cursor α := { tls := { s with selected := some (sanitize recd.flags) } }
  let last := current ops recd payloadOrder start
  have endPos : last.failed = none ∧ last.offset = bs.length :=
    finished (bound (ops := ops) (c := TransactionFields.finish recd
      (layout recd.flags (current ops recd payloadOrder) {tls := s})) ok)
  apply canonical (r := recd) (ops := ops) (c := start) compact payloadOrder rfl
  change (TransactionFields.finish recd last).failed = none
  have complete : last.offset = recd.bytes.length := endPos.2
  simp [TransactionFields.finish,endPos.1,complete]

theorem signed_fields {s : Tls} {ptr : Nat} {bs : Bytes} (compact : s.effective &&& 2 != 0)
    (ok : (signed current ops ptr bs s).failed = none) :
    ∃ xs, CompactFields.read 4 bs = some xs := by
  let recd := record ptr bs s
  let service := nested current ops
  let first := current service recd [.signature] {tls := s}
  let entered := { first with tls := { first.tls with selected := some (sanitize recd.flags) } }
  let roles : List Role := [.payload,.multisig,.witness]
  let last := current service recd roles entered
  have success : first.failed = none ∧ (TransactionFields.finish recd last).failed = none := by
    change (layout recd.flags (fun c => TransactionFields.finish recd
      (current service recd roles c)) first).failed = none at ok
    cases live : first.failed with
    | some e => simp [layout,live] at ok
    | none =>
      simp only [layout,live,Option.isSome_none,Bool.false_eq_true,↓reduceIte] at ok
      refine ⟨rfl,?_⟩
      simpa only [last,entered,live] using ok
  obtain ⟨sig,small,raw⟩ := one (ops := service) (c := {tls := s}) (r := recd)
    compact .signature success.1
  change bs.drop 0 = CompactFields.wrap sig ++ bs.drop first.offset at raw
  have endPos := finished success.2
  obtain ⟨tail,count,sized,bytes⟩ := split_record (ops := service) (c := entered)
    (r := recd) compact roles endPos.1
  change bs.drop first.offset = CompactFields.pack tail ++ bs.drop last.offset at bytes
  have full : last.offset = bs.length := endPos.2
  refine ⟨sig::tail,CompactFields.read_iff.mpr ⟨by rw [List.length_cons,count]; rfl,?_,?_⟩⟩
  · intro x h
    rcases List.mem_cons.mp h with e|e
    · exact e.symm ▸ small
    · exact sized _ e
  · rw [List.drop_zero,bytes,full,List.drop_length,List.append_nil] at raw
    exact raw

end Fastpq.Security.TransactionSpans
