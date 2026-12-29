import FastpqDeployOrdered
import FastpqTransactionSpans

/-! Ordered transfer digest from an already compared BlockPayload. The
second compact field is a sequence with a fixed eight-byte count. Each
member is an unversioned entrypoint. Only this field must end exactly.
All other bytes after it are outside the ordered commitment.

This is the 64-bit result projection after the unmetered root, no prepaid
validation and COMPACT_LEN checks. The prefix reader includes the tenth
group and minimality tests. The root has no active debit layers.
TODO: connect the root checks and the borrowed payload to the complete
linked proposal comparison, including its registry and TLS observations. -/

-- Rust: crates/iroha_data_model/src/block/output_proposal.rs::fn ordered_transfer_digest(
-- Rust: crates/iroha_data_model/src/isi/mod.rs::pub(crate) fn read_aos_field<'a>(
-- Rust: crates/norito/src/core.rs::pub fn read_len_from_slice_with_flags(
-- Rust: crates/norito/src/core.rs::fn read_raw_seq_len_slice(
-- Rust: crates/norito/src/core.rs::pub fn read_seq_len_slice(
namespace Fastpq.Security.DeployCompared
open NoritoProof (Bytes digits)
open DecoderRefinement (writeLE)
open CompactFields (wrap pack sequence fixed)
open DeployOrdered (cap cost size digest domain writes commit)
open SourceAdmission (Hash)
open FieldDebit (readPrefix Tls)
open TransactionFields (takeField methodRead)
set_option maxHeartbeats 700000
set_option maxRecDepth 8192
noncomputable section

/-- Read one compact member from the remaining slice. -/
def readAos (raw : Bytes) : Option (Bytes × Bytes) := do
  let (n,hdr) ← readPrefix 2 raw
  if hdr + n ≤ raw.length then some ((raw.drop hdr).take n,raw.drop (hdr+n)) else none

theorem aos_iff {raw b rest : Bytes} :
    readAos raw = some (b,rest) ↔ b.length < 2^64 ∧ raw = wrap b ++ rest := by
  constructor
  · intro ok
    obtain ⟨⟨n,hdr⟩,parsed,used⟩ := Option.bind_eq_some_iff.mp ok
    have bound := FieldDebit.width _ _ _ _ parsed
    have groups : FieldDebit.groups 10 false raw = some (n,hdr) := parsed
    have prefixEq := (TransactionSpans.minimal _ _ _ _ _ groups).2.2
    change (if hdr + n ≤ raw.length then some ((raw.drop hdr).take n,raw.drop (hdr+n))
              else none) = some (b,rest) at used
    split at used
    · next fits =>
      cases used
      have len : ((raw.drop hdr).take n).length = n := by
        rw [List.length_take,List.length_drop]
        omega
      refine ⟨by rw [len]; exact bound,?_⟩
      rw [wrap,len,List.append_assoc,← List.drop_drop,List.take_append_drop]
      exact prefixEq
    · contradiction
  · rintro ⟨bound,rfl⟩
    have got : readPrefix 2 (digits 10 b.length ++ (b ++ rest)) =
        some (b.length,(digits 10 b.length).length) :=
      FieldDebit.roundtrip 2 b.length (b ++ rest) bound
    rw [readAos,wrap,List.append_assoc,got]
    simp only [bind,Option.bind_some]
    rw [← List.drop_drop,List.drop_left,List.take_left,List.drop_left]
    simp [List.length_append]

/-- The charged reader projects to its actual prefix when there are no
active owners. The access watermark is independent of the returned length. -/
theorem rootRead (s : Tls) (ptr : Nat) (raw : Bytes) (root : s.active.ids = []) :
    (methodRead s ptr 2 raw).reply =
      match readPrefix 2 raw with
      | none => .lengthMismatch
      | some (n,hdr) => .ok n hdr := by
  have obs := congrArg Prod.fst (FieldDebit.current64 s ptr 2 raw)
  rw [root] at obs
  cases parsed : readPrefix 2 raw with
  | none =>
    rw [parsed] at obs
    exact obs
  | some pair =>
    obtain ⟨n,hdr⟩ := pair
    rw [parsed] at obs
    exact obs

/-- Project the offset reader, including its checked additions, onto an
unconsumed suffix. Any successful end lies within the original usize. -/
theorem cursor (s : Tls) (base off : Nat) (raw : Bytes)
    (root : s.active.ids = []) (fit : raw.length < 2^64) (start : off ≤ raw.length) :
    (match (takeField methodRead ⟨base,raw,2⟩ off s).result with
     | .ok b => some (b.bytes,raw.drop b.stop)
     | .error _ => none) = readAos (raw.drop off) := by
  simp only [takeField,start,↓reduceIte,rootRead s _ _ root,readAos]
  cases parsed : readPrefix 2 (raw.drop off) with
  | none => rfl
  | some pair =>
    obtain ⟨n,hdr⟩ := pair
    simp only [TransactionFields.extent,bind,Option.bind_some,List.length_drop,List.drop_drop]
    by_cases done : hdr + n ≤ raw.length - off
    · have low : ¬ off + hdr ≥ 2^64 := by omega
      have high : ¬ off + hdr + n ≥ 2^64 := by omega
      have valid : off + hdr + n ≤ raw.length := by omega
      simp only [done,low,high,valid,↓reduceIte]
      rw [Nat.add_assoc]
    · have bad : ¬ off + hdr + n ≤ raw.length := by omega
      simp [done,bad]

/-- Return the exact chunks sent to the hash writer in each iteration.
The remaining budget measures versioned bodies, excluding count and lengths. -/
def members : Nat → Nat → Bytes → Option (List Bytes)
  | 0, _, raw => if raw = [] then some [] else none
  | n+1, left, raw => do
    let (b,rest) ← readAos raw
    if b ≠ [] ∧ size b < 2^64 ∧ size b ≤ left then
      let tail ← members n (left-size b) rest
      return writeLE 8 (size b) :: [1] :: b :: tail
    else none

def payload (header : Bytes) (xs : List Bytes) (tail : Bytes) : Bytes :=
  wrap header ++ (wrap (sequence xs) ++ tail)

def second (raw : Bytes) : Option Bytes := do
  let (_,rest) ← readAos raw
  let (entries,_) ← readAos rest
  return entries

/-- The count reader is fixed-width even though the surrounding fields
have compact lengths. The source slice and budget are machine words. -/
def schedule (raw : Bytes) (expected remaining : Nat) : Option (List Bytes) := do
  if raw.length < 2^64 ∧ remaining < 2^64 then
    let entries ← second raw
    let count ← fixed 8 (entries.take 8)
    if count = expected ∧ count ≤ remaining then
      let out ← members count remaining (entries.drop 8)
      return domain :: writeLE 8 count :: out
    else none
  else none

def run (raw : Bytes) (expected remaining : Nat) : Option Hash :=
  (schedule raw expected remaining).map (HashWriter.newFromChunks PaymentDigest.payment)

private theorem useLeft {p : Prop} [Decidable p] {α : Type} {x y : α} (h : p) :
    (if p then x else y) = x := by simp [h]

/-- Exact refusal and output criterion on arbitrary entry bytes. The
canonical reader accounts for every byte, including the final EOF check. -/
theorem members_iff {n left : Nat} {raw : Bytes} {out : List Bytes} (fit : left < 2^64) :
    members n left raw = some out ↔
      ∃ xs, CompactFields.read n raw = some xs ∧ cost xs ≤ left ∧
        (∀ b ∈ xs, b ≠ []) ∧ out = writes xs := by
  induction n generalizing left raw out with
  | zero =>
    constructor
    · intro h
      rw [members] at h
      split at h
      · next empty =>
        cases h
        exact ⟨[],CompactFields.read_iff.mpr ⟨rfl,by simp [CompactFields.Sized],empty⟩,
          Nat.zero_le _,by simp,rfl⟩
      · contradiction
    · rintro ⟨xs,parsed,_,_,rfl⟩
      obtain ⟨len,_,rfl⟩ := CompactFields.read_iff.mp parsed
      cases xs with
      | nil => rfl
      | cons => contradiction
  | succ n ih =>
    rw [members]
    constructor
    · intro h
      obtain ⟨⟨b,rest⟩,parsed,next⟩ := Option.bind_eq_some_iff.mp h
      obtain ⟨small,rfl⟩ := aos_iff.mp parsed
      dsimp only at next
      split at next
      · next allowed =>
        obtain ⟨tail,tailRead,same⟩ := Option.bind_eq_some_iff.mp next
        obtain ⟨xs,ok,charged,nonempty,rfl⟩ := (ih (by omega)).mp tailRead
        obtain ⟨len,sizes,rfl⟩ := CompactFields.read_iff.mp ok
        cases same
        refine ⟨b::xs,CompactFields.read_iff.mpr ⟨?_,?_,rfl⟩,?_,?_,rfl⟩
        · rw [List.length_cons,len]
        · exact List.forall_mem_cons.mpr ⟨small,sizes⟩
        · change size b + cost xs ≤ left
          omega
        · exact List.forall_mem_cons.mpr ⟨allowed.1,nonempty⟩
      · contradiction
    · rintro ⟨xs,parsed,charged,nonempty,rfl⟩
      obtain ⟨len,sizes,rfl⟩ := CompactFields.read_iff.mp parsed
      cases xs with
      | nil => contradiction
      | cons b xs =>
        have length := Nat.succ.inj len
        have short := sizes b (List.mem_cons_self ..)
        have read : readAos (pack (b::xs)) = some (b,pack xs) :=
          aos_iff.mpr ⟨short,rfl⟩
        change size b + cost xs ≤ left at charged
        obtain ⟨nz,rest⟩ := List.forall_mem_cons.mp nonempty
        have valid : b ≠ [] ∧ size b < 2^64 ∧ size b ≤ left := by
          exact ⟨nz,by omega,by omega⟩
        have next : members n (left-size b) (pack xs) = some (writes xs) :=
          (ih (by omega)).mpr ⟨xs,CompactFields.read_iff.mpr
            ⟨length,fun x hx => sizes x (List.mem_cons_of_mem b hx),rfl⟩,by omega,rest,rfl⟩
        simp only [read,bind,Option.bind_some]
        rw [useLeft valid,next,Option.bind_some]
        rfl

/-- Independently parse the second field with the canonical compact sequence reader. -/
def unpack (raw : Bytes) := (second raw).bind CompactFields.elements

theorem scheduled {raw : Bytes} {expected remaining : Nat} {result : List Bytes} :
    schedule raw expected remaining = some result ↔
      raw.length < 2^64 ∧ remaining < 2^64 ∧
      ∃ xs, unpack raw = some xs ∧ xs.length = expected ∧ cost xs ≤ remaining ∧
        (∀ b ∈ xs, b ≠ []) ∧ DeployOrdered.chunks xs = result := by
  unfold schedule
  constructor
  · intro ok
    split at ok
    · next fit =>
      obtain ⟨entries,sectionOk,rest⟩ := Option.bind_eq_some_iff.mp ok
      obtain ⟨count,countOk,member⟩ := Option.bind_eq_some_iff.mp rest
      split at member
      · next counted =>
        obtain ⟨chunks,body,hash⟩ := Option.bind_eq_some_iff.mp member
        obtain ⟨xs,read,costOk,nonempty,rfl⟩ := (members_iff fit.2).mp body
        have length := (CompactFields.read_iff.mp read).1
        have parsed : unpack raw = some xs := by
          simp only [unpack,sectionOk,Option.bind_some,CompactFields.elements,
            countOk,bind,read]
        refine ⟨fit.1,fit.2,xs,parsed,length.trans counted.1,costOk,nonempty,?_⟩
        cases hash
        rw [← length]
        rfl
      · contradiction
    · contradiction
  · rintro ⟨width,fit,xs,parse,length,paid,nonempty,rfl⟩
    obtain ⟨entries,sectionOk,read⟩ := Option.bind_eq_some_iff.mp parse
    obtain ⟨count,countOk,body⟩ := Option.bind_eq_some_iff.mp read
    have len := (CompactFields.read_iff.mp body).1
    have counted : count = expected ∧ count ≤ remaining :=
      ⟨len.symm.trans length,by rw [← len]; exact Nat.le_trans (DeployOrdered.nonempty xs) paid⟩
    have mem : members count remaining (entries.drop 8) = some (writes xs) :=
      (members_iff fit).mpr ⟨xs,body,paid,nonempty,rfl⟩
    rw [useLeft (And.intro width fit)]
    simp only [sectionOk,bind,Option.bind_some,countOk]
    rw [useLeft counted,mem,Option.bind_some]
    rw [← len]
    rfl

theorem success {raw : Bytes} {expected remaining : Nat} {result : Hash} :
    run raw expected remaining = some result ↔
      raw.length < 2^64 ∧ remaining < 2^64 ∧
      ∃ xs, unpack raw = some xs ∧ xs.length = expected ∧ cost xs ≤ remaining ∧
        (∀ b ∈ xs, b ≠ []) ∧ digest xs = result := by
  rw [run,Option.map_eq_some_iff]
  constructor
  · rintro ⟨chunks,read,hash⟩
    obtain ⟨fit,budget,xs,parse,length,paid,nonempty,rfl⟩ := scheduled.mp read
    rw [HashWriter.marked] at hash
    exact ⟨fit,budget,xs,parse,length,paid,nonempty,hash⟩
  · rintro ⟨fit,budget,xs,parse,length,paid,nonempty,hash⟩
    refine ⟨DeployOrdered.chunks xs,scheduled.mpr
      ⟨fit,budget,xs,parse,length,paid,nonempty,rfl⟩,?_⟩
    rw [HashWriter.marked]
    exact hash

theorem second_payload {header tail : Bytes} {xs : List Bytes}
    (fit : (payload header xs tail).length < 2^64) :
    second (payload header xs tail) = some (sequence xs) := by
  have h : header.length < 2^64 := by
    simp only [payload,wrap,List.length_append] at fit
    omega
  have q : (sequence xs).length < 2^64 := by
    simp only [payload,wrap,List.length_append] at fit
    omega
  have first : readAos (payload header xs tail) =
      some (header,wrap (sequence xs) ++ tail) := aos_iff.mpr ⟨h,rfl⟩
  have next : readAos (wrap (sequence xs) ++ tail) =
      some (sequence xs,tail) := aos_iff.mpr ⟨q,rfl⟩
  simp only [second,first,bind,Option.bind_some,next]
  rfl

private theorem packedLength {xs : List Bytes} {x : Bytes} (mem : x ∈ xs) :
    x.length ≤ (pack xs).length := by
  induction xs with
  | nil => contradiction
  | cons b bs ih =>
    change x.length ≤ (wrap b ++ pack bs).length
    rw [wrap,List.length_append,List.length_append]
    cases List.mem_cons.mp mem with
    | inl eq => subst b; omega
    | inr h => have := ih h; omega

theorem recover {header tail : Bytes} {xs : List Bytes}
    (fit : (payload header xs tail).length < 2^64) :
    unpack (payload header xs tail) = some xs := by
  rw [unpack,second_payload fit,Option.bind_some]
  have small : (pack xs).length < 2^64 := by
    simp only [payload,wrap,sequence,List.length_append] at fit
    omega
  exact CompactFields.elements_iff.mpr
    ⟨Nat.lt_of_le_of_lt (CompactFields.count_le xs) small,
      fun _ mem => Nat.lt_of_le_of_lt (packedLength mem) small,rfl⟩

/-- No conditions on the header's contents or the following fields.
Those bytes belong to the prior comparison. -/
theorem exact {header tail : Bytes} {xs : List Bytes} {expected remaining : Nat} {result : Hash} :
    run (payload header xs tail) expected remaining = some result ↔
      (payload header xs tail).length < 2^64 ∧ remaining < 2^64 ∧
      xs.length = expected ∧ cost xs ≤ remaining ∧
      (∀ b ∈ xs, b ≠ []) ∧ digest xs = result := by
  rw [success]
  constructor
  · rintro ⟨fit,budget,ys,decoded,rest⟩
    rw [recover fit] at decoded
    cases decoded
    exact ⟨fit,budget,rest⟩
  · rintro ⟨fit,budget,rest⟩
    exact ⟨fit,budget,xs,recover fit,rest⟩

theorem agrees {header tail xs expected result}
    (ok : run (payload header xs tail) expected cap = some result) :
    commit xs xs = some result := by
  obtain ⟨_,_,_,paid,_,rfl⟩ := exact.mp ok
  rw [DeployOrdered.immutable,useLeft paid]

/-- A successful comparison on arbitrary bytes identifies a canonically
framed sequence of the required count. The immutable two-pass writer on
these exact bare bodies returns the observed hash. -/
theorem origin {raw : Bytes} {expected : Nat} {result : Hash}
    (ok : run raw expected cap = some result) :
    ∃ header xs tail, raw = payload header xs tail ∧ xs.length = expected ∧
      commit xs xs = some result := by
  obtain ⟨_,_,xs,parsed,count,_,_,_⟩ := success.mp ok
  obtain ⟨entries,field,seq⟩ := Option.bind_eq_some_iff.mp parsed
  obtain ⟨⟨header,rest⟩,first,last⟩ := Option.bind_eq_some_iff.mp field
  obtain ⟨⟨body,tail⟩,next,same⟩ := Option.bind_eq_some_iff.mp last
  change some body = some entries at same
  cases same
  have eq : raw = payload header xs tail := by
    rw [(aos_iff.mp first).2,(aos_iff.mp next).2,(CompactFields.elements_iff.mp seq).2.2]
    rfl
  rw [eq] at ok
  exact ⟨header,xs,tail,eq,count,agrees ok⟩

private theorem packExact {xs ys : List Bytes} {extra : Bytes}
    (sx : CompactFields.Sized xs) (sy : CompactFields.Sized ys)
    (len : xs.length = ys.length) (rest : pack xs ++ extra = pack ys) :
    extra = [] := by
  induction xs generalizing ys with
  | nil =>
    cases ys with
    | nil => exact rest
    | cons => contradiction
  | cons x xs ih =>
    cases ys with
    | nil => contradiction
    | cons y ys =>
      change (wrap x ++ pack xs) ++ extra = wrap y ++ pack ys at rest
      rw [List.append_assoc] at rest
      have hx : readAos (wrap x ++ (pack xs ++ extra)) = some (x,pack xs ++ extra) :=
        aos_iff.mpr ⟨sx x (List.mem_cons_self ..),rfl⟩
      have hy : readAos (wrap y ++ pack ys) = some (y,pack ys) :=
        aos_iff.mpr ⟨sy y (List.mem_cons_self ..),rfl⟩
      rw [rest,hy] at hx
      exact ih (ys:=ys) (fun z hz => sx z (List.mem_cons_of_mem x hz))
        (fun z hz => sy z (List.mem_cons_of_mem y hz)) (Nat.succ.inj len)
        (Prod.mk.inj (Option.some.inj hx)).2.symm

/-- Any extra bytes after the declared entries invalidate the sequence,
even if they encode another valid field. -/
theorem trailing (header tail extra : Bytes) (xs : List Bytes) (expected remaining : Nat)
    (more : extra ≠ []) :
    run (wrap header ++ (wrap (sequence xs ++ extra) ++ tail)) expected remaining = none := by
  let raw := wrap header ++ (wrap (sequence xs ++ extra) ++ tail)
  change run raw expected remaining = none
  cases eq : run raw expected remaining with
  | none => rfl
  | some result =>
    obtain ⟨fit,_,ys,decoded,_⟩ := success.mp eq
    have h : header.length < 2^64 := by
      simp only [raw,wrap,List.length_append] at fit
      omega
    have q : (sequence xs ++ extra).length < 2^64 := by
      simp only [raw,wrap,List.length_append] at fit
      rw [List.length_append]
      omega
    have first : readAos raw =
        some (header,wrap (sequence xs ++ extra) ++ tail) := aos_iff.mpr ⟨h,rfl⟩
    have next : readAos (wrap (sequence xs ++ extra) ++ tail) =
        some (sequence xs ++ extra,tail) := aos_iff.mpr ⟨q,rfl⟩
    have sectionOk : second raw = some (sequence xs ++ extra) := by
      simp only [second,first,bind,Option.bind_some,next]
      rfl
    rw [unpack,sectionOk,Option.bind_some] at decoded
    obtain ⟨bounded,sizesY,same⟩ := CompactFields.elements_iff.mp decoded
    have small : (pack xs).length < 2^64 := by
      simp only [sequence,List.length_append] at q
      omega
    have sizesX : CompactFields.Sized xs :=
      fun _ mem => Nat.lt_of_le_of_lt (packedLength mem) small
    have short : xs.length < 2^64 :=
      Nat.lt_of_le_of_lt (CompactFields.count_le xs) small
    rw [sequence,sequence,List.append_assoc] at same
    obtain ⟨count,rest⟩ := List.append_inj same (by simp only [CompactFields.width])
    have lengths : xs.length = ys.length := by
      have val := congrArg DecoderRefinement.little count
      rw [CompactFields.little_write 8 _ short,CompactFields.little_write 8 _ bounded] at val
      exact val
    exact (more (packExact sizesX sizesY lengths rest)).elim

#print axioms aos_iff
#print axioms rootRead
#print axioms cursor
#print axioms useLeft
#print axioms members_iff
#print axioms scheduled
#print axioms success
#print axioms second_payload
#print axioms packedLength
#print axioms recover
#print axioms exact
#print axioms agrees
#print axioms origin
#print axioms packExact
#print axioms trailing

end
end Fastpq.Security.DeployCompared
