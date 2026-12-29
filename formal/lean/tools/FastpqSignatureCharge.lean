import FastpqSignatureCursor

/-! Synchronous, 64-bit, minor-0 compact signature decoding. The enclosing
payload supplies the compact layout, a representable slice and live TLS.
Counters have no interfering writes during the two ordered walks. The grant
is the result of the exact zeroed allocation for a nonempty destination.
We observe returned bytes, counters and payload access, omitting diagnostic
construction and any final access mark by an enclosing archive reader. -/

-- Rust: crates/norito/src/core.rs::pub fn read_seq_len_slice(
-- Rust: crates/norito/src/core.rs::fn read_raw_seq_len_slice(
-- Rust: crates/norito/src/core.rs::fn enforce_decode_sequence_length(
-- Rust: crates/norito/src/core.rs::fn reserve_allocation_in(
-- Rust: crates/iroha_crypto/src/signature/mod.rs::pub(crate) fn signature_payload_geometry(
-- Rust: crates/iroha_crypto/src/signature/mod.rs::fn allocate_signature_payload_exact(
-- Rust: crates/iroha_crypto/src/signature/mod.rs::fn decode_signature_payload_unpacked(
-- Rust: crates/iroha_crypto/src/signature/mod.rs::fn visit_signature_payload_elements(
-- Rust: crates/norito/src/core/byte_sequence.rs::pub fn inspect_framed_byte_elements(
namespace Fastpq.Security.SignatureCharge
open FieldDebit Fastpq.Security.Runtime NoritoScope NoritoScope.Order
open NoritoProof (Bytes)
set_option maxHeartbeats 600000
set_option maxRecDepth 8192

private theorem takeThen {p : Prop} [Decidable p] {α : Type} {x y : α} (h : p) :
    (if p then x else y) = x := by simp [h]

private theorem takeElse {p : Prop} [Decidable p] {α : Type} {x y : α} (h : ¬p) :
    (if p then x else y) = y := by simp [h]

def ceiling (st : Store) : List Address → Nat
  | [] => 2^64-1
  | i::is => min (st i).sequence (ceiling st is)

private theorem minimum (st : Store) (ids : List Address) (n : Nat) (fit : n < 2^64) :
    n ≤ ceiling st ids ↔ ∀ i ∈ ids, n ≤ (st i).sequence := by
  induction ids with
  | nil => simp [ceiling]; omega
  | cons i ids ih => simp [ceiling,Nat.le_min,ih]

private theorem members (a : Active) (i : Address) :
    i ∈ a.ids ↔ i ∈ visible a.chain := by
  rw [Active.ids,layers_exact,Runtime.ordered,List.mem_append,or_comm,← List.mem_append,
    List.take_append_drop]

def usage (n : Nat) : Usage := ⟨n,0,n,n,0⟩

/-- The cached minimum is over the unrotated visible owners. After it
passes, first debit all element counters and then one byte per element.
A refused walk returns the current store, preserving the paid prefix. -/
def charge (s : Tls) (n : Nat) : Bool × Store :=
  if n ≤ ceiling s.thread.store (visible s.active.chain) then
    let elem := Runtime.reserve .elements n s.thread.store s.active.ids
    if elem.1 then Runtime.reserve .bytes n elem.2 s.active.ids else elem
  else (false,s.thread.store)

def balances (s : Tls) := snapshot s.thread.store s.active.ids

theorem ceiling_exact (s : Tls) (n : Nat) (fit : n < 2^64) :
    n ≤ ceiling s.thread.store (visible s.active.chain) ↔
      (balances s).all (fun b => decide (admit (usage n) b)) = true := by
  simp [minimum _ _ _ fit,balances,snapshot,List.all_eq_true,
    admit,usage,view,members]

theorem ceiling_refusal (s : Tls) (n : Nat)
    (tooMany : ceiling s.thread.store (visible s.active.chain) < n) :
    charge s n = (false,s.thread.store) := by
  rw [charge,takeElse (Nat.not_le.mpr tooMany)]

/-- Equality includes the complete residual list, even on refusal. -/
theorem charge_exact (s : Tls) (n : Nat) (fit : n < 2^64) :
    Runtime.project s.active.ids (charge s n) = Order.event (usage n) (balances s) := by
  have unique : s.active.ids.Nodup := layers_nodup _ _
  have elem := reserve_exact .elements n s.thread.store s.active.ids unique
  by_cases valid : n ≤ ceiling s.thread.store (visible s.active.chain)
  · rw [charge,takeThen valid,Order.event,takeThen ((ceiling_exact s n fit).mp valid)]
    simp only [balances,usage,← elem,Runtime.project]
    split
    · exact reserve_exact .bytes n _ _ unique
    · rfl
  · rw [charge,takeElse valid,Order.event,takeElse (mt (ceiling_exact s n fit).mpr valid)]
    rfl

theorem success (s : Tls) (n : Nat) (fit : n < 2^64) :
    (charge s n).1 = true ↔ ∀ i ∈ visible s.active.chain,
      n ≤ (s.thread.store i).sequence ∧ n ≤ (s.thread.store i).elements.free ∧
      n ≤ (s.thread.store i).bytes.free := by
  have eq := congrArg Option.isSome ((congrArg Order.result (charge_exact s n fit)).trans
    (event_exact (usage n) (balances s)))
  have same : (charge s n).1 = (balances s).all (fits (usage n)) := by
    unfold Order.result Runtime.project at eq
    split at eq <;> split at eq <;> simp_all
  rw [same]
  simp [balances,snapshot,List.all_eq_true,view,fits_exact,usage,members]

theorem paid (s : Tls) (n : Nat) (fit : n < 2^64) (ok : (charge s n).1 = true) :
    snapshot (charge s n).2 s.active.ids = (balances s).map (fun b => remaining b (usage n)) := by
  have eq := (congrArg Order.result (charge_exact s n fit)).trans (event_exact (usage n) (balances s))
  simp only [Order.result,Runtime.project,ok,↓reduceIte] at eq
  split at eq
  · exact Option.some.inj eq
  · contradiction

theorem element_refusal (s : Tls) (n : Nat) (fit : n < 2^64)
    (valid : n ≤ ceiling s.thread.store (visible s.active.chain))
    (before after : List Usage) (b : Usage) (owners : balances s = before ++ b :: after)
    (enough : ∀ a ∈ before, n ≤ a.elements) (short : b.elements < n) :
    Runtime.project s.active.ids (charge s n) =
      (false,before.map (spend .elements n) ++ b :: after) := by
  rw [charge_exact s n fit,Order.event,takeThen ((ceiling_exact s n fit).mp valid)]
  rw [owners,show (usage n).elements = n from rfl,Order.refusal .elements n before b after enough short]
  rfl

theorem byte_refusal (s : Tls) (n : Nat) (fit : n < 2^64)
    (valid : n ≤ ceiling s.thread.store (visible s.active.chain))
    (elements : ∀ a ∈ balances s, n ≤ a.elements)
    (before after : List Usage) (b : Usage)
    (owners : (balances s).map (spend .elements n) = before ++ b :: after)
    (enough : ∀ a ∈ before, n ≤ a.bytes) (short : b.bytes < n) :
    Runtime.project s.active.ids (charge s n) =
      (false,before.map (spend .bytes n) ++ b :: after) := by
  have done := (passes .elements n (balances s)).mpr elements
  rw [charge_exact s n fit,Order.event,takeThen ((ceiling_exact s n fit).mp valid)]
  simp only [usage,done,↓reduceIte,Order.balances _ _ _ done,owners]
  exact Order.refusal .bytes n before b after enough short

private theorem field_unchanged (k : Counter) (n : Nat) (st : Store)
    (ids : List Address) (i : Address) : ((Runtime.reserve k n st ids).2 i).field = (st i).field := by
  induction ids generalizing st with
  | nil => rfl
  | cons j ids ih =>
    rw [Runtime.reserve]
    split
    · rfl
    · rw [ih,write]
      split
      · subst j; cases k <;> rfl
      · rfl

def limit (s : Tls) := tightest s.thread.store (visible s.active.chain)

def counted (ptr : Nat) (s : Tls) (n : Nat) : Tls :=
  { s with payload := mark ptr 8 s.payload, thread := { s.thread with store := (charge s n).2 } }

theorem same_limit (ptr : Nat) (s : Tls) (n : Nat) :
    limit (counted ptr s n) = limit s := by
  have same (i : Address) : ((charge s n).2 i).field = (s.thread.store i).field := by
    unfold charge
    split
    · dsimp only
      split
      · rw [field_unchanged,field_unchanged]
      · exact field_unchanged _ _ _ _ _
    · rfl
  change tightest (charge s n).2 (visible s.active.chain) = tightest s.thread.store _
  induction visible s.active.chain with
  | nil => rfl
  | cons i is ih => rw [tightest,tightest,same,ih]

/-- In the ordered path a decoded length marks its prefix even if the
field ceiling or the subsequent byte access fails. A successful next
element advances exactly two bytes by SignatureCursor.next_iff. -/
def sequential (limit : Nat) : Nat → Nat → Bytes → Option Payload → Option Bytes × Option Payload
  | 0, _, bs, p => (if bs = [] then some [] else none,p)
  | k+1, ptr, bs, p =>
    let seen := match groups 10 false bs with
      | none => p
      | some (_,used) => mark ptr used p
    match SignatureCursor.next limit bs with
    | none => (none,seen)
    | some (b,tail) =>
      let out := sequential limit k (ptr+2) tail seen
      (out.1.map (b :: ·),out.2)

theorem sequential_eq (limit n ptr : Nat) (bs : Bytes) (p : Option Payload) :
    (sequential limit n ptr bs p).1 = SignatureCursor.ordered limit n bs := by
  induction n generalizing ptr bs p with
  | zero => rfl
  | succ n ih =>
    rw [sequential,SignatureCursor.ordered]
    cases h : SignatureCursor.next limit bs with
    | none => rfl
    | some v =>
      obtain ⟨b,tail⟩ := v
      simp only [ih,bind,Option.bind_some]
      cases SignatureCursor.ordered limit n tail <;> rfl

def copy (limit n ptr : Nat) (bs : Bytes) (p : Option Payload) :=
  match SignatureCursor.inspect limit n bs with
  | some xs => (some xs,if n = 0 then p else mark (ptr+(bs.length-2)) 1 p)
  | none => sequential limit n ptr bs p

theorem copy_eq (limit n ptr : Nat) (bs : Bytes) (p : Option Payload) :
    (copy limit n ptr bs p).1 = SignatureCursor.visit limit n bs := by
  unfold copy SignatureCursor.visit
  cases SignatureCursor.inspect limit n bs with
  | some => rfl
  | none => exact sequential_eq _ _ _ _ _

/-- The count debit covers the u8 destination. The physical allocation
is a separate, exact request after geometry. Zero uses the empty box. -/
def allowed (grant : Nat → Bool) (n : Nat) : Bool :=
  if n = 0 then true else if n < 2^63 then grant n else false

theorem allowed_iff (grant : Nat → Bool) (n : Nat) :
    allowed grant n = true ↔ n = 0 ∨ (n < 2^63 ∧ grant n = true) := by
  unfold allowed
  split <;> simp_all

def readAt (ptr : Nat) (s : Tls) (grant : Nat → Bool) (raw : Bytes) : Option Bytes × Tls :=
  match CompactFields.fixed 8 (raw.take 8) with
  | none => (none,s)
  | some n =>
    let t := counted ptr s n
    if (charge s n).1 && decide (n ≤ raw.length - 8) && allowed grant n then
      let v := copy (limit t) n (ptr+8) (raw.drop 8) t.payload
      (v.1.filter SignatureCursor.present,{ t with payload := v.2 })
    else (none,t)

def read (s : Tls) (grant : Nat → Bool) (raw : Bytes) : Option Bytes × Tls :=
  readAt ((s.payload.map Payload.base).getD 0) s grant raw

theorem truncated (ptr : Nat) (s : Tls) (grant : Nat → Bool) (raw : Bytes)
    (short : raw.length < 8) : readAt ptr s grant raw = (none,s) := by
  have h : (raw.take 8).length ≠ 8 := by rw [List.length_take]; omega
  simp only [readAt,CompactFields.fixed,takeElse h]

/-- After reading the count there is no further counter debit, including
when geometry, storage, framing, or the nonzero test subsequently fails. -/
theorem store_after (ptr : Nat) (s : Tls) (grant : Nat → Bool) (raw : Bytes) (n : Nat)
    (head : CompactFields.fixed 8 (raw.take 8) = some n) :
    (readAt ptr s grant raw).2.thread.store = (charge s n).2 := by
  rw [readAt,head]
  dsimp only
  split <;> rfl

theorem early (ptr : Nat) (s : Tls) (grant : Nat → Bool) (raw : Bytes) (n : Nat)
    (head : CompactFields.fixed 8 (raw.take 8) = some n)
    (stop : (charge s n).1 = false ∨ raw.length - 8 < n ∨
      (n ≠ 0 ∧ (2^63 ≤ n ∨ grant n = false))) :
    readAt ptr s grant raw = (none,counted ptr s n) := by
  rw [readAt,head]
  simp only [Bool.and_eq_true,decide_eq_true_eq,allowed_iff]
  split
  · rename_i go
    rcases stop with refused|short|⟨pos,bad⟩
    · simp [refused] at go
    · exact False.elim (Nat.not_le.mpr short go.1.2)
    · obtain ⟨small,yes⟩ := go.2.resolve_left pos
      rcases bad with big|no
      · omega
      · simp [no] at yes
  · rfl

theorem output (ptr : Nat) (s : Tls) (grant : Nat → Bool) (raw : Bytes) :
    (readAt ptr s grant raw).1 =
      match CompactFields.fixed 8 (raw.take 8) with
      | none => none
      | some n => if (charge s n).1 then SignatureCursor.unpack (limit s) grant raw else none := by
  cases head : CompactFields.fixed 8 (raw.take 8) with
  | none => simp only [readAt,head]
  | some n =>
    simp only [readAt,head,SignatureCursor.unpack,List.length_drop,bind,Option.bind_some,
      Bool.and_eq_true,decide_eq_true_eq,allowed_iff,same_limit]
    by_cases ok : (charge s n).1 = true
    · simp only [ok,true_and,↓reduceIte]
      split
      · rw [copy_eq]
        cases SignatureCursor.visit (limit s) n (raw.drop 8) <;> rfl
      · rfl
    · simp [ok]

theorem acceptedAt {ptr : Nat} {s : Tls} {grant : Nat → Bool} {raw sig : Bytes}
    (ok : (readAt ptr s grant raw).1 = some sig) :
    SignatureCursor.unpack (tightest s.thread.store (visible s.active.chain)) grant raw = some sig := by
  rw [output] at ok
  split at ok
  · contradiction
  · split at ok
    · exact ok
    · contradiction

theorem accepted {s : Tls} {grant : Nat → Bool} {raw sig : Bytes}
    (ok : (read s grant raw).1 = some sig) :
    SignatureCursor.unpack (tightest s.thread.store (visible s.active.chain)) grant raw = some sig :=
  acceptedAt ok

private theorem shape {field : Nat} {grant : Nat → Bool} {raw sig : Bytes}
    (ok : SignatureCursor.unpack field grant raw = some sig) :
    CompactFields.fixed 8 (raw.take 8) = some sig.length ∧ raw.drop 8 = SignedWire.pairs sig := by
  obtain ⟨_,small,_,_,rfl⟩ := SignatureCursor.unpack_iff.mp ok
  have size := CompactFields.width 8 sig.length
  unfold SignatureCursor.sequence
  constructor
  · refine CompactFields.fixed_iff.mpr ⟨by omega,?_⟩
    conv => lhs; arg 1; rw [← size]
    exact List.take_left
  · conv => lhs; arg 1; rw [← size]
    exact List.drop_left

theorem readAt_iff {ptr : Nat} {s : Tls} {grant : Nat → Bool} {raw sig : Bytes} :
    (readAt ptr s grant raw).1 = some sig ↔
      SignatureCursor.unpack (limit s) grant raw = some sig ∧
      ∀ i ∈ visible s.active.chain, sig.length ≤ (s.thread.store i).sequence ∧
        sig.length ≤ (s.thread.store i).elements.free ∧ sig.length ≤ (s.thread.store i).bytes.free := by
  by_cases dec : SignatureCursor.unpack (limit s) grant raw = some sig
  · have head := (shape dec).1
    have small := (CompactFields.fixed_iff.mp head).1
    rw [output,head,← success s sig.length (by omega)]
    cases h : (charge s sig.length).1 <;> simp [dec,h]
  · exact ⟨fun h => False.elim (dec (acceptedAt h)),fun h => False.elim (dec h.1)⟩

theorem accepted_balances {ptr : Nat} {s : Tls} {grant : Nat → Bool} {raw sig : Bytes}
    (ok : (readAt ptr s grant raw).1 = some sig) :
    snapshot (readAt ptr s grant raw).2.thread.store s.active.ids =
      (balances s).map (fun b => remaining b (usage sig.length)) := by
  have ⟨dec,room⟩ := readAt_iff.mp ok
  have head := (shape dec).1
  have small := (CompactFields.fixed_iff.mp head).1
  rw [store_after ptr s grant raw sig.length head]
  exact paid s sig.length (by omega) ((success s sig.length (by omega)).mpr room)

/-- A successful compact inspection marks the final one-byte prefix.
The last data byte belongs to the caller's consumption policy. -/
theorem accepted_access {ptr : Nat} {s : Tls} {grant : Nat → Bool} {raw sig : Bytes}
    (ok : (readAt ptr s grant raw).1 = some sig) :
    (readAt ptr s grant raw).2.payload =
      mark (ptr+8+(sig.length*2-2)) 1 (mark ptr 8 s.payload) := by
  have dec := (readAt_iff.mp ok).1
  have ⟨head,tail⟩ := shape dec
  obtain ⟨present,small,_,pos,_⟩ := SignatureCursor.unpack_iff.mp dec
  have nonzero := SignatureCursor.nonempty present
  have ⟨framed,values⟩ := SignatureCursor.inspect_pairs sig
  have inspect : SignatureCursor.inspect (limit s) sig.length (raw.drop 8) = some sig := by
    rw [tail,SignatureCursor.inspect,SignatureCursor.pairs_length,takeThen ⟨by omega,rfl,pos,framed⟩,values]
  rw [readAt,head] at ok ⊢
  dsimp only at ok ⊢
  split
  · simp only [same_limit,copy,inspect,takeElse nonzero]
    rw [tail,SignatureCursor.pairs_length]
    rfl
  · rename_i no
    rw [takeElse no] at ok
    contradiction

end Fastpq.Security.SignatureCharge
