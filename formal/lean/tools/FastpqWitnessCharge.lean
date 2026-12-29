import FastpqSignatureCharge
import FastpqSignedFields

/-! Compact minor-zero AuthorityWitness::Single, including the generated
prefix decoder and the enclosing exact-length check. An algorithm tag in
0..12 reaches the key field. The final selection keeps Ed25519 and a
32-byte key. Multisig processing and key validation are separate.

The input is a representable borrowed slice on a 64-bit host. Its live
synchronous counters have no interfering writes. The caller supplies the
nesting admission test and the allocator response. We omit diagnostic
construction, panic handling and deallocation on a rejected return. -/

-- Rust: crates/iroha_data_model/src/account/witness.rs::pub enum AuthorityWitness {
-- Rust: crates/iroha_crypto/src/algorithm.rs::pub enum Algorithm {
-- Rust: crates/norito_derive/src/binary_decode.rs::pub(super) fn derive_enum_deserialize(
-- Rust: crates/norito/src/core.rs::fn read_enum_tag_at(
-- Rust: crates/norito/src/core.rs::fn decode_context_field_into(
-- Rust: crates/norito/src/core.rs::fn finish_context_fields_at(
-- Rust: crates/norito/src/core.rs::pub fn decode_vec_from_slice_serial<
-- Rust: crates/norito/src/core/byte_sequence.rs::pub(super) fn decode_raw_byte_sequence(
-- Rust: crates/norito/src/core/collection.rs::impl<T> DecodeCollection<T> for Vec<T> {
namespace Fastpq.Security.WitnessCharge
open FieldDebit TransactionFields Fastpq.Security.Runtime
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 750000
set_option maxRecDepth 8192

/-- A concrete depth guard when scope.depth is the current absolute depth
and each cell stores its layer's relative nesting limit. -/
def depthOK (base : Address → Nat) (s : Tls) : Bool :=
  let d := s.thread.scope.depth+1
  decide (d < 2^64) && s.active.ids.all (fun i =>
    decide (d - base i ≤ (s.thread.store i).depth))

theorem depth_exact (base : Address → Nat) (s : Tls) :
    depthOK base s = true ↔ s.thread.scope.depth+1 < 2^64 ∧
      ∀ i ∈ s.active.ids, s.thread.scope.depth+1 ≤
        min (2^64-1) (base i + (s.thread.store i).depth) := by
  simp only [depthOK,Bool.and_eq_true,decide_eq_true_eq,List.all_eq_true]
  constructor
  · rintro ⟨h,ok⟩
    exact ⟨h,fun i hi => by have := ok i hi; omega⟩
  · rintro ⟨h,ok⟩
    exact ⟨h,fun i hi => by have := ok i hi; omega⟩

def touch (ptr used : Nat) (s : Tls) := {s with payload := mark ptr used s.payload}

def tag (ptr : Nat) (s : Tls) (bs : Bytes) : Option Nat × Tls :=
  match CompactFields.fixed 4 (bs.take 4) with
  | none => (none,s)
  | some n => (some n,touch ptr 4 s)

theorem tag_ok {ptr s bs n} (ok : (tag ptr s bs).1 = some n) :
    bs = writeLE 4 n ++ bs.drop 4 ∧ (tag ptr s bs).2 = touch ptr 4 s := by
  unfold tag at ok ⊢
  cases h : CompactFields.fixed 4 (bs.take 4) with
  | none => simp [h] at ok
  | some v =>
    simp only [h,Option.some.injEq] at ok
    subst v
    rw [← (CompactFields.fixed_iff.mp h).2,List.take_append_drop]
    exact ⟨rfl,rfl⟩

/-- Unlike the outer TransactionFields record, derived enum members
borrow their bodies after inspecting a prefix. Only the prefix updates
payload access. Width and extent checks precede the depth guard. -/
def borrow (ptr : Nat) (s : Tls) (bs : Bytes) : Option (Body × Bytes) × Tls :=
  match groups 10 false bs with
  | none => (none,s)
  | some (n,w) =>
    let t := touch ptr w s
    if n ≤ SignatureCharge.limit s ∧ w+n < 2^64 ∧ w+n ≤ bs.length then
      (some (⟨ptr+w,(bs.drop w).take n,w+n⟩,bs.drop (w+n)),t)
    else (none,t)

theorem borrowed {ptr s bs b tail} (ok : (borrow ptr s bs).1 = some (b,tail)) :
    bs = CompactFields.wrap b.bytes ++ tail ∧ b.bytes.length ≤ SignatureCharge.limit s ∧
    b.stop ≤ bs.length ∧ b.stop < 2^64 ∧
    (borrow ptr s bs).2.thread = s.thread ∧ (borrow ptr s bs).2.start = s.start := by
  unfold borrow at ok ⊢
  cases h : groups 10 false bs with
  | none => simp [h] at ok
  | some a =>
    obtain ⟨n,w⟩ := a
    simp only [h] at ok
    split at ok
    · rename_i good
      simp only [good,Option.some.injEq,Prod.mk.injEq] at ok ⊢
      obtain ⟨rfl,rfl⟩ := ok
      obtain ⟨_,_,canonical⟩ := TransactionSpans.minimal 10 false bs n w h
      have size : ((bs.drop w).take n).length = n := by
        rw [List.length_take,List.length_drop]; omega
      refine ⟨?_,by rw [size]; exact good.1,good.2.2,good.2.1,rfl,rfl⟩
      rw [CompactFields.wrap,size,List.append_assoc,← List.drop_drop,List.take_append_drop]
      exact canonical
    · contradiction

abbrev Codec (α : Type) := Body → Tls → Option α × Tls

def descend (s : Tls) (b : Body) : Tls :=
  { enter s b with thread := {s.thread with
    scope := {s.thread.scope with depth := s.thread.scope.depth+1}} }

def ascend (s out : Tls) : Tls :=
  { leave s out with thread := {out.thread with scope := s.thread.scope}, start := s.start }

def member {α : Type} (depth : Tls → Bool) (decode : Codec α)
    (ptr : Nat) (s : Tls) (bs : Bytes) : Option (α × Nat × Bytes) × Tls :=
  let r := borrow ptr s bs
  match r.1 with
  | none => (none,r.2)
  | some (b,tail) =>
    if depth r.2 && decide (r.2.thread.scope.depth+1 < 2^64) && !b.bytes.isEmpty then
      let v := decode b (descend r.2 b)
      (v.1.map (fun x => (x,ptr+b.stop,tail)),ascend r.2 v.2)
    else (none,r.2)

theorem member_ok {α : Type} {depth} {decode : Codec α} {ptr s bs x next tail}
    (ok : (member depth decode ptr s bs).1 = some (x,next,tail)) :
    ∃ b t, bs = CompactFields.wrap b.bytes ++ tail ∧ b.bytes.length ≤ SignatureCharge.limit s ∧
      (decode b t).1 = some x ∧ t.thread.store = s.thread.store ∧ t.active = s.active ∧
      (member depth decode ptr s bs).2.thread.store = (decode b t).2.thread.store ∧
      (member depth decode ptr s bs).2.active = s.active := by
  simp only [member] at ok ⊢
  cases h : (borrow ptr s bs).1 with
  | none => simp [h] at ok
  | some a =>
    obtain ⟨b,rest⟩ := a
    simp only [h] at ok
    split at ok
    · rename_i go
      simp only [go,↓reduceIte,Option.map_eq_some_iff,Prod.mk.injEq] at ok ⊢
      obtain ⟨_,dec,rfl,_,rfl⟩ := ok
      obtain ⟨bytes,len,_,_,thread,start⟩ := borrowed h
      have active : (borrow ptr s bs).2.active = s.active := by
        rw [Tls.active,thread,start];rfl
      have same := congrArg Thread.store thread
      exact ⟨b,descend (borrow ptr s bs).2 b,bytes,len,dec,same,active,rfl,active⟩
    · contradiction

def algorithm : Codec Nat := fun b s =>
  let h := tag b.ptr s b.bytes
  (h.1.filter (fun n => decide (n ≤ 12 ∧ b.bytes.length = 4)),h.2)

theorem algorithm_ok {b s n} (ok : (algorithm b s).1 = some n) :
    b.bytes = writeLE 4 n ∧ (algorithm b s).2.thread = s.thread := by
  obtain ⟨tagged,valid⟩ := Option.filter_eq_some_iff.mp ok
  have ⟨_,len⟩ := of_decide_eq_true valid
  obtain ⟨bytes,seen⟩ := tag_ok tagged
  rw [List.drop_eq_nil_of_le (by omega),List.append_nil] at bytes
  exact ⟨bytes,by simp only [algorithm,seen,touch]⟩

/-- The raw Vec first pays one metadata byte per element with the count.
Only a reachable extent incurs the second debit for Vec storage. -/
def backing (s : Tls) (n : Nat) :=
  Runtime.reserve .bytes n (SignatureCharge.charge s n).2 s.active.ids

def afterCount (s : Tls) (n : Nat) :=
  (SignatureCharge.balances s).map (fun b => NoritoScope.remaining b (SignatureCharge.usage n))

theorem backing_exact (s : Tls) (n : Nat) (fit : n < 2^64)
    (counted : (SignatureCharge.charge s n).1 = true) :
    Runtime.project s.active.ids (backing s n) =
      NoritoScope.Order.debit .bytes n (afterCount s n) := by
  rw [backing,Runtime.reserve_exact _ _ _ s.active.ids (layers_nodup _ _),
    SignatureCharge.paid s n fit counted]
  rfl

theorem backing_refusal (s : Tls) (n : Nat) (fit : n < 2^64)
    (counted : (SignatureCharge.charge s n).1 = true)
    (before after : List NoritoScope.Usage) (b : NoritoScope.Usage)
    (owners : afterCount s n = before ++ b :: after)
    (enough : ∀ a ∈ before, n ≤ a.bytes) (short : b.bytes < n) :
    Runtime.project s.active.ids (backing s n) =
      (false,before.map (NoritoScope.Order.spend .bytes n) ++ b :: after) := by
  rw [backing_exact s n fit counted,owners]
  exact NoritoScope.Order.refusal .bytes n before b after enough short

theorem backing_paid (s : Tls) (n : Nat) (fit : n < 2^64)
    (counted : (SignatureCharge.charge s n).1 = true) (paid : (backing s n).1 = true) :
    snapshot (backing s n).2 s.active.ids =
      (SignatureCharge.balances s).map (fun b => NoritoScope.remaining b ⟨n,0,n,n+n,0⟩) := by
  have eq := backing_exact s n fit counted
  have ok := (congrArg Prod.fst eq).symm.trans paid
  have done := NoritoScope.Order.balances .bytes n (afterCount s n) ok
  have result := (congrArg Prod.snd eq).trans done
  simpa only [Runtime.project,afterCount,List.map_map,Function.comp_def,NoritoScope.remaining,
    NoritoScope.Order.spend,NoritoScope.Order.setLeft,NoritoScope.Order.left,
    SignatureCharge.usage,Nat.sub_sub] using result

def vector (grant : Nat → Bool) : Codec Bytes := fun b s =>
  match CompactFields.fixed 8 (b.bytes.take 8) with
  | none => (none,s)
  | some n =>
    let t := SignatureCharge.counted b.ptr s n
    if (SignatureCharge.charge s n).1 && decide (n ≤ b.bytes.length-8) then
      let r := backing s n
      let u := {t with thread := { t.thread with store := r.2 }}
      if r.1 && Vec.allocate grant n 1 then
        let out := touch b.ptr (8+n) u
        (if (b.bytes.drop 8).length = n then some (b.bytes.drop 8) else none,out)
      else (none,u)
    else (none,t)

/-- A short raw body leaves the sequence charges intact and never
enters the storage walk. The same holds when the sequence itself fails. -/
theorem before_storage (grant : Nat → Bool) (b : Body) (s : Tls) (n : Nat)
    (head : CompactFields.fixed 8 (b.bytes.take 8) = some n)
    (stop : (SignatureCharge.charge s n).1 = false ∨ b.bytes.length-8 < n) :
    vector grant b s = (none,SignatureCharge.counted b.ptr s n) := by
  simp only [vector,head,Bool.and_eq_true,decide_eq_true_eq]
  split
  · rename_i go
    rcases stop with h|h
    · simp [h] at go
    · exact False.elim (Nat.not_le.mpr h go.2)
  · rfl

/-- Storage refusal and a null allocation both retain every prior
successful update, differing in how far the storage walk progressed. -/
theorem storage_failure (grant : Nat → Bool) (b : Body) (s : Tls) (n : Nat)
    (head : CompactFields.fixed 8 (b.bytes.take 8) = some n)
    (counted : (SignatureCharge.charge s n).1 = true)
    (room : n ≤ b.bytes.length-8)
    (stop : (backing s n).1 = false ∨ Vec.allocate grant n 1 = false) :
    (vector grant b s).1 = none ∧
      (vector grant b s).2.thread.store = (backing s n).2 := by
  have no : ((backing s n).1 && Vec.allocate grant n 1) = false := by
    rcases stop with h|h <;> simp [h]
  simp [vector,head,counted,room,no]

theorem vector_ok {grant b s key} (ok : (vector grant b s).1 = some key) :
    b.bytes = writeLE 8 key.length ++ key ∧
    (SignatureCharge.charge s key.length).1 = true ∧ (backing s key.length).1 = true ∧
    Vec.allocate grant key.length 1 = true ∧
    (vector grant b s).2.thread.store = (backing s key.length).2 := by
  simp only [vector] at ok ⊢
  cases head : CompactFields.fixed 8 (b.bytes.take 8) with
  | none => simp [head] at ok
  | some n =>
    simp only [head] at ok
    split at ok
    · rename_i admitted
      split at ok
      · rename_i allocated
        simp only [admitted,allocated,↓reduceIte] at ok ⊢
        split at ok
        · rename_i size
          cases ok
          rw [size]
          refine ⟨?_,(Bool.and_eq_true ..).mp admitted |>.1,
            (Bool.and_eq_true ..).mp allocated |>.1,(Bool.and_eq_true ..).mp allocated |>.2,rfl⟩
          rw [← (CompactFields.fixed_iff.mp head).2,List.take_append_drop]
        · contradiction
      · contradiction
    · contradiction

def single (ptr : Nat) (s : Tls) (grant : Nat → Bool) (depth : Tls → Bool)
    (raw : Bytes) : Option Bytes × Tls :=
  let h := tag ptr s raw
  if h.1 = some 0 then
    let a := member depth algorithm (ptr+4) h.2 (raw.drop 4)
    match a.1 with
    | none => (none,a.2)
    | some (alg,next,bs) =>
      let k := member depth (vector grant) next a.2 bs
      let value := k.1.bind fun (key,_,tail) =>
        if tail = [] ∧ alg = 0 ∧ key.length = 32 then some key else none
      (value,k.2)
  else (none,h.2)

/-- The derived enum prefix decoder enters a fresh payload. Its caller
requires exact consumption before exposing the selected payment key. -/
def readAt (ptr : Nat) (s : Tls) (grant : Nat → Bool) (depth : Tls → Bool)
    (raw : Bytes) : Option Bytes × Tls :=
  let r := single ptr (enter s ⟨ptr,raw,raw.length⟩) grant depth raw
  (r.1,leave s r.2)

theorem single_ok {ptr s grant depth raw key}
    (ok : (single ptr s grant depth raw).1 = some key) :
    SignedFields.witness raw = some key ∧ grant 32 = true ∧
    (SignatureCharge.charge s 32).1 = true ∧ (backing s 32).1 = true ∧
    (single ptr s grant depth raw).2.thread.store = (backing s 32).2 := by
  simp only [single] at ok ⊢
  split at ok
  · rename_i first
    obtain ⟨outer,tagged⟩ := tag_ok first
    simp only [first,↓reduceIte,tagged] at ok ⊢
    cases a : (member depth algorithm (ptr+4) (touch ptr 4 s) (raw.drop 4)).1 with
    | none => simp [a] at ok
    | some triple =>
      obtain ⟨alg,next,bs⟩ := triple
      simp only [a] at ok
      obtain ⟨⟨k,_,tail⟩,read,done⟩ := Option.bind_eq_some_iff.mp ok
      dsimp only at done
      split at done
      · rename_i valid
        obtain ⟨rfl,rfl,size⟩ := valid
        cases done
        obtain ⟨b,t,left,_,dec,st,active,store,owners⟩ := member_ok a
        obtain ⟨algBytes,unchanged⟩ := algorithm_ok dec
        obtain ⟨v,u,right,_,loaded,before,chain,after,_⟩ := member_ok read
        obtain ⟨vecBytes,charged,paid,allocated,last⟩ := vector_ok loaded
        rw [size] at vecBytes charged paid allocated last
        have same : u.thread.store = s.thread.store := before.trans
          (store.trans ((congrArg Thread.store unchanged).trans st))
        have ids : u.active = s.active := chain.trans owners
        have eq : SignatureCharge.charge u 32 = SignatureCharge.charge s 32 := by
          rw [SignatureCharge.charge,SignatureCharge.charge,same,ids]
        have equal : backing u 32 = backing s 32 := by rw [backing,backing,eq,ids]
        rw [eq] at charged
        rw [equal] at paid last
        refine ⟨SignedFields.witness_iff.mpr ⟨size,?_⟩,allocated,charged,paid,after.trans last⟩
        rw [algBytes] at left
        rw [vecBytes, List.append_nil] at right
        rw [left,right] at outer
        simpa only [SignedFields.keyBody,size,CompactFields.pack,List.flatMap_cons,List.flatMap_nil,
          List.append_nil,List.append_assoc] using outer
      · contradiction
  · contradiction

theorem acceptedAt {ptr s grant depth raw key}
    (ok : (readAt ptr s grant depth raw).1 = some key) :
    SignedFields.witness raw = some key := (single_ok ok).1

theorem accepted_balances {ptr s grant depth raw key}
    (ok : (readAt ptr s grant depth raw).1 = some key) :
    grant 32 = true ∧ snapshot (readAt ptr s grant depth raw).2.thread.store s.active.ids =
      (SignatureCharge.balances s).map (fun b => NoritoScope.remaining b ⟨32,0,32,64,0⟩) := by
  have ⟨_,allocated,counted,paid,store⟩ := single_ok ok
  have last : (readAt ptr s grant depth raw).2.thread.store = (backing s 32).2 := store
  rw [last]
  exact ⟨allocated,backing_paid s 32 (by decide) counted paid⟩

end Fastpq.Security.WitnessCharge
