import FastpqLedgerReveal

/-! Decode the canonical compact records written by sealed commitment
execution. The pre-block view is a map on UTF-8 StatePath bytes. Missing
keys, refused reads, invalid canonical records and successful reads have
separate branches. The reveal gate consumes only the payload fields.
TODO: refine the read view to native storage, account for resource
refusals, and prove the Rust codec and StatePath implementation. The
canonical reader here specifies the writer's layout. The low-level
Norito reader also handles other explicitly advertised storage layouts. -/

-- Rust: crates/iroha_core/src/tx.rs::struct PendingSealedTransactionCommitment
-- Rust: crates/iroha_core/src/tx.rs::fn sealed_commitment_state_key(
-- Rust: crates/iroha_core/src/tx.rs::fn pending_sealed_record(
-- Rust: crates/iroha_core/src/tx.rs::pub(crate) fn authenticated_signed_replay_alias(
-- Rust: crates/iroha_model_base/src/state_path.rs::fn validate_str(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub struct SealedTransactionCommitmentPayload
namespace Fastpq.Security.SealedRecord
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open TransactionAuth (Account)
open LedgerReveal (Record Lookup Encoding)
open CompactFields (pack read read_iff fixed fixed_iff optional optional_none optional_some width Sized)
open DecoderRefinement (writeLE)
open TransferWire (account accountOK readAccount read_account)
set_option maxRecDepth 8192
set_option maxHeartbeats 650000

def stem := "sealed_tx_commitment_".toUTF8.data.toList

def digit (n : Nat) : UInt8 := (if n < 10 then 48+n else 87+n).toUInt8

def pair (b : UInt8) := [digit (b.toNat/16),digit (b.toNat%16)]

def key (k : Hash) := stem ++ k.toList.flatMap pair

def permitted (b : UInt8) : Prop :=
  33 ≤ b.toNat ∧ b.toNat ≤ 126 ∧ b.toNat ≠ 64 ∧ b.toNat ≠ 35 ∧ b.toNat ≠ 36

instance (b) : Decidable (permitted b) := by unfold permitted; infer_instance

private theorem digit_ok {n} (lt : n < 16) : permitted (digit n) := by
  unfold digit permitted
  split <;> simp only [Nat.toUInt8, UInt8.toNat_ofNat'] <;> omega

private theorem digit_eq {m n : Nat} (hm : m < 16) (hn : n < 16)
    (eq : digit m = digit n) : m = n := by
  have h := congrArg UInt8.toNat eq
  unfold digit at h
  split at h <;> split at h <;> simp only [Nat.toUInt8, UInt8.toNat_ofNat'] at h <;> omega

private theorem hex_eq {xs ys : Bytes} (h : xs.flatMap pair = ys.flatMap pair) : xs = ys := by
  induction xs generalizing ys with
  | nil => cases ys <;> simp_all [pair]
  | cons a xs ih =>
    cases ys with
    | nil => simp [pair] at h
    | cons b ys =>
      simp only [List.flatMap_cons,pair,List.cons_append,List.nil_append,List.cons.injEq] at h
      have ha := a.toNat_lt
      have hb := b.toNat_lt
      have q := digit_eq (m := a.toNat/16) (n := b.toNat/16) (by omega) (by omega) h.1
      have r := digit_eq (m := a.toNat%16) (n := b.toNat%16) (by omega) (by omega) h.2.1
      have eq : a = b := UInt8.toNat_inj.mp (by omega)
      rw [eq,ih h.2.2]

theorem key_injective {a b : Hash} (eq : key a = key b) : a = b :=
  Vector.toList_inj.mp (hex_eq (List.append_cancel_left eq))

theorem path (k : Hash) : (key k).length = 85 ∧
    0 < (key k).length ∧ (key k).length ≤ 16*1024 ∧ ∀ b ∈ key k, permitted b := by
  have count (xs : Bytes) : (xs.flatMap pair).length = 2 * xs.length := by
    induction xs with
    | nil => rfl
    | cons a xs ih =>
      rw [List.flatMap_cons,List.length_append,ih,List.length_cons]
      change 2 + 2 * xs.length = _
      omega
  have len : (key k).length = 85 := by
    rw [key,List.length_append,count,Vector.length_toList]
    rfl
  refine ⟨len,by omega,by omega,?_⟩
  intro b mem
  rcases List.mem_append.mp mem with head|tail
  · have first : stem.all (fun v => decide (permitted v)) = true := by decide
    exact of_decide_eq_true (List.all_eq_true.mp first _ head)
  · obtain ⟨x,_,part⟩ := List.mem_flatMap.mp tail
    have bound := x.toNat_lt
    simp only [pair,List.mem_cons,List.not_mem_nil,or_false] at part
    rcases part with rfl|rfl <;> exact digit_ok (by omega)

structure Pending where
  network : Hash
  authority : Account
  commitment : Hash
  afterHeight : UInt64
  deadline : UInt64
  nonce : Option UInt64
  height : UInt64
  index : UInt64
  deriving DecidableEq

def payload (p : Pending) : Record :=
  ⟨p.network,p.authority,p.afterHeight,p.deadline,p.commitment⟩

def Valid (p : Pending) :=
  p.network[31].toNat % 2 = 1 ∧ accountOK p.authority ∧
    p.commitment[31].toNat % 2 = 1 ∧ p.nonce ≠ some 0

instance (p) : Decidable (Valid p) := by unfold Valid; infer_instance

def schema : Bytes := [34,80,39,60,165,124,117,42,151,213,62,178,137,203,124,91]

def num (x : UInt64) := writeLE 8 x.toNat

def parts (p : Pending) : List Bytes :=
  [p.network.toList,account p.authority,p.commitment.toList,num p.afterHeight,
    num p.deadline,FeeWire.optionBytes 8 (p.nonce.map UInt64.toNat)]

def fields (p : Pending) := [pack (parts p),num p.height,num p.index]

def encode (p : Pending) := StatementBinding.frame schema (pack (fields p))

def inspect (raw : Bytes) : Option Pending := do
  let [body,blockHeight,index] ← read 3 (raw.drop 40) | none
  let [network,auth,k,first,last,nonce] ← read 6 body | none
  let lo ← fixed 8 first
  let hi ← fixed 8 last
  let value ← optional 8 nonce
  let h ← fixed 8 blockHeight
  let i ← fixed 8 index
  return ⟨TransferWire.fixed 32 network,readAccount auth,TransferWire.fixed 32 k,
    lo.toUInt64,hi.toUInt64,value.map UInt64.ofNat,h.toUInt64,i.toUInt64⟩

def decode (raw : Bytes) : Option Pending := do
  let p ← inspect raw
  if Valid p ∧ raw = encode p then some p else none

private theorem num_exact (x : UInt64) : fixed 8 (num x) = some x.toNat :=
  fixed_iff.mpr ⟨x.toNat_lt,rfl⟩

private theorem opt_exact (x : Option UInt64) (nz : x ≠ some 0) :
    optional 8 (FeeWire.optionBytes 8 (x.map UInt64.toNat)) = some (x.map UInt64.toNat) := by
  cases x with
  | none => rfl
  | some v =>
    have ne : v.toNat ≠ 0 := fun eq => nz (congrArg some (UInt64.toNat_inj.mp eq))
    exact (optional_some (by decide)).mpr ⟨by omega,v.toNat_lt,rfl⟩

private theorem body_size (p : Pending) :
    (pack (parts p)).length = if p.nonce.isSome then 154 else 145 := by
  unfold parts
  cases p.nonce <;>
    simp only [pack,List.flatMap_cons,List.flatMap_nil,List.length_append,CompactFields.wrap,
      Vector.length_toList,account,num,width,Option.map_none,Option.map_some,
      FeeWire.optionBytes,List.length_cons,List.length_nil] <;> rfl

theorem frame_size (p : Pending) :
    (encode p).length = if p.nonce.isSome then 214 else 205 := by
  simp only [encode,StatementBinding.frame,StatementBinding.header,List.length_append,width]
  rw [fields,pack,List.flatMap_cons,List.flatMap_cons,List.flatMap_cons,List.flatMap_nil]
  simp only [CompactFields.wrap,List.length_append,body_size,num,width]
  split <;> rfl

private theorem outer (p : Pending) : read 3 ((encode p).drop 40) = some (fields p) := by
  have len : (StatementBinding.header schema (pack (fields p))).length = 40 := by
    simp only [StatementBinding.header,List.length_append,width];rfl
  have skip := List.drop_left (l₁ := StatementBinding.header schema (pack (fields p)))
    (l₂ := pack (fields p))
  rw [len] at skip
  rw [encode,StatementBinding.frame,skip]
  apply read_iff.mpr
  refine ⟨rfl,?_,rfl⟩
  simp only [fields,Sized,List.forall_mem_cons,
    num,width,body_size]
  split <;> simp

private theorem inner (p : Pending) : read 6 (pack (parts p)) = some (parts p) := by
  apply read_iff.mpr
  refine ⟨rfl,?_,rfl⟩
  unfold parts
  cases p.nonce <;>
    simp [Sized,account,num,width,FeeWire.optionBytes,CompactFields.wrap] <;> decide

theorem roundtrip {p : Pending} (ok : Valid p) : inspect (encode p) = some p := by
  have body := inner p
  have header := outer p
  unfold fields at header
  unfold parts at body header
  simp only [inspect,header,bind,Option.bind_some,body,num_exact,opt_exact _ ok.2.2.2,
    TransferWire.fixed_eq,read_account]
  cases h : p.nonce <;> simp [pure] <;> rw [← h]

theorem exact {raw : Bytes} {p : Pending} : decode raw = some p ↔ Valid p ∧ raw = encode p := by
  constructor
  · intro h
    obtain ⟨y,_,out⟩ := Option.bind_eq_some_iff.mp h
    split at out
    · cases out;assumption
    · contradiction
  · rintro ⟨ok,rfl⟩
    simp [decode,roundtrip ok,ok]

theorem injective {a b : Pending} (ha : Valid a) (hb : Valid b)
    (h : encode a = encode b) : a = b :=
  Option.some.inj ((roundtrip ha).symm.trans ((congrArg inspect h).trans (roundtrip hb)))

abbrev World := Bytes → Option Bytes

/-- Read the value at the requested commitment in the pre-block view.
A refusal can occur only when bytes are present. The encoding outcome
is consulted later, after authentication reaches the recomputation. -/
def lookup (world : World) (commitment : Hash) (permit : Bool) (mode : Encoding) : Lookup :=
  match world (key commitment) with
  | none => .missing
  | some raw =>
    if permit then
      match decode raw with
      | none => .deferred
      | some p => .found (payload p) mode
    else .deferred

variable {world : World} {k : Hash} {permit : Bool} {mode : Encoding}

theorem missing :
    lookup world k permit mode = .missing ↔ world (key k) = none := by
  cases readAt : world (key k) with
  | none => simp [lookup,readAt]
  | some raw => cases permit <;> cases read : decode raw <;> simp [lookup,readAt,read]

theorem deferred :
    lookup world k permit mode = .deferred ↔
    ∃ raw, world (key k) = some raw ∧ (permit = false ∨ decode raw = none) := by
  cases readAt : world (key k) with
  | none => simp [lookup,readAt]
  | some raw => cases permit <;> cases read : decode raw <;> simp [lookup,readAt,read]

theorem found {r : Record} {outcome : Encoding} :
    lookup world k permit mode = .found r outcome ↔
      permit = true ∧ mode = outcome ∧
      ∃ p, world (key k) = some (encode p) ∧ Valid p ∧ payload p = r := by
  constructor
  · intro hit
    unfold lookup at hit
    split at hit
    · contradiction
    · rename_i raw readAt
      split at hit
      · rename_i permitted
        split at hit
        · contradiction
        · rename_i p parsed
          obtain ⟨ok,rfl⟩ := exact.mp parsed
          cases hit
          exact ⟨permitted,rfl,p,readAt,ok,rfl⟩
      · contradiction
  · rintro ⟨rfl,rfl,p,h,ok,rfl⟩
    simp only [lookup,h,↓reduceIte,exact.mpr ⟨ok,rfl⟩]

def store (w : World) (p : Pending) : World :=
  fun path => if path = key p.commitment then some (encode p) else w path

theorem recovered (p : Pending) (ok : Valid p) :
    lookup (store world p) p.commitment true mode = .found (payload p) mode :=
  found.mpr ⟨rfl,rfl,p,by simp [store],ok,rfl⟩

theorem separate (p : Pending) (neq : k ≠ p.commitment) :
    lookup (store world p) k permit mode = lookup world k permit mode := by
  have apart : key k ≠ key p.commitment := fun h => neq (key_injective h)
  simp [lookup,store,apart]

/-- Recover the precise record that authorized an alias. A valid reveal
uses the sender's network and authority and the stored commitment at the
derived key, with both height bounds inclusive. -/
theorem alias_iff (x : LedgerReveal.Input) (height : UInt64) (aliasHash : Hash) :
    (LedgerReveal.project x height (lookup world x.commitment permit mode)).bind
        LedgerHistory.aliasKey = some aliasHash ↔
    ∃ e fields p, SignedWire.decode x.wire = some e ∧
      PayloadWire.parse e.payload = some fields ∧
      world (key x.commitment) = some (encode p) ∧ Valid p ∧
      permit = true ∧ mode = .ready ∧ p.afterHeight ≤ height ∧ height ≤ p.deadline ∧
      fields.network = p.network ∧ fields.authority = p.authority ∧
      LedgerReveal.compute p.network x.wire x.salt p.deadline = p.commitment ∧
      p.commitment = x.commitment ∧ LedgerHistory.signed e.payload = aliasHash := by
  rw [LedgerReveal.alias_iff]
  constructor
  · rintro ⟨e,fields,r,wire,content,record,eligible,hash,c,alias⟩
    obtain ⟨allowed,enc,p,prior,valid,rfl⟩ := found.mp record
    exact ⟨e,fields,p,wire,content,prior,valid,allowed,enc,eligible.1,eligible.2.1,
      eligible.2.2.1,eligible.2.2.2,hash,c,alias⟩
  · rintro ⟨e,fields,p,wire,content,prior,valid,allowed,enc,lo,hi,net,auth,hash,c,alias⟩
    exact ⟨e,fields,payload p,wire,content,found.mpr ⟨allowed,enc,p,prior,valid,rfl⟩,
      ⟨lo,hi,net,auth⟩,hash,c,alias⟩

end Fastpq.Security.SealedRecord
