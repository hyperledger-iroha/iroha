import FastpqEffectTape

/-! D7 recovery from the decoded ordinary writes and the funded record.
The projection retains the whole native lane comparison. The empty path does
not read a tape archive. The complete path checks each tape against its own
leaf and the original entry at that leaf's (possibly sparse) entry index.

TODO: connect the native projection, workspace, archive I/O and allocation
observations to machine execution. The predicates describe successful reads,
not the timing of pending polls or the error reported for a failed check. -/

-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read.rs::fn poll(
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read.rs::fn verify_record(
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::fn decode_fastpq_source_manifest_frame_v1(
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted/fixed.rs::struct ManifestDestination
-- Rust: crates/iroha_data_model/src/fastpq/source_statement.rs::fn validate_fastpq_ordinary_source_statement_manifest_v1(
-- Rust: crates/iroha_data_model/src/fastpq/source_statement.rs::fn build_manifest(

namespace Fastpq.Security.DeployArchiveRecord
open SourceAdmission (Hash Source Entry Leaf Tape marked)
open CapturedWire (KV family key)
open NoritoProof (Bytes)
open DecoderRefinement (little)
open TransferWire (splitField split_append split_single fixed fixed_eq)
open ManifestCodec (codec)
set_option maxHeartbeats 1600000
set_option maxRecDepth 8192

structure Native where
  source : Source
  carrier : Hash

structure Limits where
  entries : UInt32
  statements : UInt32
  effects : Nat

structure Manifest where
  source : Source
  entries : UInt32
  inventory : Hash
  complete : Bool
  statements : UInt32
  root : Hash
  deriving DecidableEq

structure Record (A : Type) where
  height : UInt64
  carrier : Hash
  manifest : Manifest
  entries : List Entry
  leaves : List Leaf
  tapes : List (Tape A)

/-- The reader accepts only the complete-coverage variant. -/
def frame (m : Manifest) := ManifestCodec.complete m.source m.entries m.inventory m.statements m.root

def unpack (raw : Bytes) : Manifest :=
  let s := splitField (raw.drop 40)
  let net := splitField s.1
  let height := splitField net.2
  let entries := splitField s.2
  let inv := splitField entries.2
  let tag := splitField inv.2
  let count := splitField tag.2
  let root := splitField count.2
  ⟨⟨fixed 32 net.1,(little height.1).toUInt64⟩,(little entries.1).toUInt32,
    fixed 32 inv.1,true,(little count.1).toUInt32,fixed 32 root.1⟩

theorem recover (m : Manifest) (kind : m.complete = true) : unpack (frame m) = m := by
  rcases m with ⟨⟨net,time⟩,n,h,comp,k,r⟩
  change comp = true at kind
  subst comp
  simp only [unpack,frame,ManifestCodec.complete,
    EffectContext.inner (s := ManifestCodec.manifestSchema) (by decide),
    ManifestCodec.source,StatementBinding.word,StatementBinding.wide,List.append_assoc,
    split_append,split_single,fixed_eq,TransferWire.load 8 _ time.toNat_lt,
    TransferWire.load 4 _ n.toNat_lt,TransferWire.load 4 _ k.toNat_lt]
  simp [Nat.toUInt32,Nat.toUInt64]

def markings (m : Manifest) : Bool :=
  marked m.source.network && marked m.inventory && marked m.root

/-- Project the fixed decoder and subsequent Complete test onto successful
D7 values. Exact re-encoding checks the tag, field boundaries and frame. -/
def decode (raw : Bytes) : Option Manifest :=
  let m := unpack raw
  if markings m = true ∧ raw = frame m then some m else none

theorem decode_iff {raw m} : decode raw = some m ↔
    m.complete = true ∧ markings m = true ∧ raw = frame m := by
  constructor
  · simp only [decode]
    split
    · intro eq
      rw [← Option.some.inj eq]
      exact ⟨rfl,by assumption⟩
    · simp
  · rintro ⟨kind,markedOk,rfl⟩
    simp [decode,recover m kind,markedOk]

def unique (writes : List KV) : Option Bytes :=
  match family writes with
  | [(k,v)] => if k = key then some v else none
  | _ => none

theorem unique_iff {writes raw} :
    unique writes = some raw ↔ family writes = [(key,raw)] := by
  unfold unique
  cases family writes with
  | nil => simp
  | cons w tail =>
    rcases w with ⟨k,v⟩
    cases tail with
    | nil => by_cases h : k = key <;> simp [h]
    | cons => simp

def Valid (n : Native) (lim : Limits) (m : Manifest) : Prop :=
  m.source = n.source ∧ m.source.height ≠ 0 ∧ m.entries ≤ lim.entries ∧
  m.statements ≤ lim.statements ∧ m.statements ≤ m.entries ∧
  (m.entries ≠ 0 ∨ m.inventory = ManifestCodec.inventory []) ∧
  (m.statements = 0 ↔ m.root = ManifestCodec.emptyRoot)

instance (n lim m) : Decidable (Valid n lim m) := by unfold Valid; infer_instance

def select (n : Native) (lim : Limits) (writes : List KV) : Option Manifest := do
  let raw ← unique writes
  let m ← decode raw
  if Valid n lim m then some m else none

def authenticate (n : Native) (lim : Limits) (writes : List KV) (m : Manifest) :=
  decide (select n lim writes = some m)

theorem authenticate_iff {n lim writes m} : authenticate n lim writes m = true ↔
    family writes = [(key,frame m)] ∧ m.complete = true ∧ markings m = true ∧ Valid n lim m := by
  rw [authenticate,decide_eq_true_eq]
  constructor
  · intro ok
    simp only [select,bind,Option.bind_eq_some_iff] at ok
    obtain ⟨raw,u,x,d,check⟩ := ok
    split at check
    · cases check
      obtain ⟨kind,marks,rfl⟩ := decode_iff.mp d
      exact ⟨unique_iff.mp u,kind,marks,by assumption⟩
    · cases check
  · rintro ⟨w,kind,marks,v⟩
    simp [select,unique_iff.mpr w,decode_iff.mpr ⟨kind,marks,rfl⟩,v]

variable {A : Type}

def Row (digest : Tape A → Option Hash) (m : Manifest) (lim : Limits)
    (entries : List Entry) (l : Leaf) (t : Tape A) : Prop :=
  entries[l.entryIndex.toNat]? = some t.entry ∧ t.source = m.source ∧
  t.effects.length = l.count.toNat ∧ t.effects.length ≤ lim.effects ∧
  digest t = some l.digest

instance (digest : Tape A → Option Hash) (m lim entries l t) :
    Decidable (Row digest m lim entries l t) := by unfold Row; infer_instance

def rows (digest : Tape A → Option Hash) (m : Manifest) (lim : Limits)
    (entries : List Entry) (ls : List Leaf) (ts : List (Tape A)) : Bool :=
  (ls.zip ts).all fun p => decide (Row digest m lim entries p.1 p.2)

theorem rows_iff {digest : Tape A → Option Hash} {m lim entries ls ts}
    (lengths : List.length ts = List.length ls) :
    rows digest m lim entries ls ts = true ↔
      ∀ (i : Nat) (l : Leaf), ls[i]? = some l →
        ∃ t, ts[i]? = some t ∧ Row digest m lim entries l t := by
  induction ls generalizing ts with
  | nil => simp [rows]
  | cons l ls ih =>
    cases ts with
    | nil => simp at lengths
    | cons t ts =>
      simp only [List.length_cons,Nat.succ.injEq] at lengths
      change (decide (Row digest m lim entries l t) &&
        rows digest m lim entries ls ts) = true ↔ _
      rw [Bool.and_eq_true,decide_eq_true_eq,ih lengths]
      constructor
      · rintro ⟨head,tail⟩ i x hit
        cases i with
        | zero =>
          cases Option.some.inj hit
          exact ⟨t,rfl,head⟩
        | succ i => exact tail i x hit
      · intro all
        obtain ⟨y,eq,row⟩ := all 0 l rfl
        cases Option.some.inj eq
        exact ⟨row,fun i x hit => all (i+1) x hit⟩

def verify (digest : Tape A → Option Hash) (n : Native) (m : Manifest)
    (lim : Limits) (r : Record A) : Bool :=
  decide (r.height = n.source.height ∧ r.carrier = n.carrier ∧
    r.manifest = m ∧ r.tapes.length = r.leaves.length) &&
  decide (r.entries.length ≤ lim.entries.toNat ∧ r.leaves.length ≤ lim.statements.toNat ∧
    m.complete = true ∧ SourceManifest.build codec m.source r.entries r.leaves = some (frame m)) &&
  rows digest m lim r.entries r.leaves r.tapes

structure Verified (digest : Tape A → Option Hash) (n : Native) (m : Manifest)
    (lim : Limits) (r : Record A) : Prop where
  height : r.height = n.source.height
  carrier : r.carrier = n.carrier
  manifest : r.manifest = m
  lengths : r.tapes.length = r.leaves.length
  entries : r.entries.length ≤ lim.entries.toNat
  leaves : r.leaves.length ≤ lim.statements.toNat
  complete : m.complete = true
  build : SourceManifest.build codec m.source r.entries r.leaves = some (frame m)
  aligned : ∀ (i : Nat) (l : Leaf), r.leaves[i]? = some l →
    ∃ t, r.tapes[i]? = some t ∧ Row digest m lim r.entries l t

variable {digest : Tape A → Option Hash} {n : Native} {m : Manifest} {lim : Limits} {r : Record A}

theorem verify_iff : verify digest n m lim r = true ↔ Verified digest n m lim r := by
  simp only [verify,Bool.and_eq_true,decide_eq_true_eq]
  constructor
  · rintro ⟨⟨⟨height,carrier,manifest,lengths⟩,⟨es,ls,kind,build⟩⟩,pairs⟩
    exact ⟨height,carrier,manifest,lengths,es,ls,kind,build,(rows_iff lengths).mp pairs⟩
  · rintro ⟨height,carrier,manifest,lengths,es,ls,kind,build,allRows⟩
    exact ⟨⟨⟨height,carrier,manifest,lengths⟩,⟨es,ls,kind,build⟩⟩,(rows_iff lengths).mpr allRows⟩

theorem rebuilt (ok : verify digest n m lim r = true) :
    m.entries.toNat = r.entries.length ∧ m.inventory = ManifestCodec.inventory r.entries ∧
    m.statements.toNat = r.leaves.length ∧ SourceManifest.root codec r.leaves = some m.root ∧
    r.leaves.Pairwise (fun a b => a.entryIndex.toNat < b.entryIndex.toNat) := by
  obtain ⟨⟨_,fit,bound,scan⟩,tree,root,eq⟩ := ManifestCodec.exact_frame (verify_iff.mp ok).build
  obtain ⟨_,size,inv,count,hash⟩ := ManifestIdentity.complete_injective eq
  exact ⟨by rw [size,Nat.toUInt32,UInt32.toNat_ofNat',Nat.mod_eq_of_lt fit],inv,
    by rw [count,Nat.toUInt32,UInt32.toNat_ofNat',Nat.mod_eq_of_lt (by omega)],
    by rw [hash,root],SourceManifest.increasing scan⟩

theorem selected (ok : verify digest n m lim r = true)
    {i : Nat} {l : Leaf} (hit : r.leaves[i]? = some l) :
    ∃ t, r.tapes[i]? = some t ∧ t.source = m.source ∧ t.entry = l.entry ∧
      r.entries[l.entryIndex.toNat]? = some l.entry ∧ l.index.toNat = i ∧
      l.source = m.source ∧ i ≤ l.entryIndex.toNat ∧ l.entryIndex.toNat < r.entries.length ∧
      l.count ≠ 0 ∧ t.effects.length = l.count.toNat ∧ t.effects.length ≤ lim.effects ∧
      digest t = some l.digest := by
  have v := verify_iff.mp ok
  obtain ⟨t,found,lookup,source,count,limit,matched⟩ := v.aligned i l hit
  obtain ⟨src,idx,lt,pos,entry,le⟩ := (SourceManifest.selected v.build hit).1
  exact ⟨t,found,source,Option.some.inj (lookup.symm.trans entry),entry,idx,src,le,lt,
    pos,count,limit,matched⟩

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::fn execution_effects_digest_v1(
def data (t : Tape FundedTape.Effect) : EffectTape.Data := ⟨(t.source,t.entry),t.effects⟩

def hashTape (t : Tape FundedTape.Effect) : Option Hash := EffectTape.digest (data t)

theorem hashTape_iff {t : Tape FundedTape.Effect} {h : Hash} :
    hashTape t = some h ↔
    EffectJournal.Contiguous 0 t.effects ∧ t.effects.length < 2^32 ∧
    EffectJournal.source EffectWire.frame (EffectContext.frame (t.source,t.entry)) t.effects = h := by
  let ctx := EffectContext.frame (t.source,t.entry)
  let run := EffectJournal.build EffectWire.frame ctx t.effects
  have iffRun : run.isSome = true ↔
      EffectJournal.Contiguous 0 t.effects ∧ t.effects.length < 2^32 := by
    unfold run
    rw [EffectJournal.build,EffectJournal.succeeds]
    change EffectJournal.Contiguous 0 t.effects ∧ 0 + t.effects.length < 2^32 ↔ _
    rw [Nat.zero_add]
  change run.map EffectJournal.digest = some h ↔ _
  cases eq : run with
  | none =>
    rw [eq] at iffRun
    constructor
    · intro impossible; cases impossible
    · rintro ⟨chronology,size,_⟩
      cases iffRun.mpr ⟨chronology,size⟩
  | some j =>
    have pass := iffRun.mp (by rw [eq]; rfl)
    have scanned := EffectJournal.scanned (frame := EffectWire.frame)
      (j := EffectJournal.new ctx) (t := t.effects) eq
    obtain ⟨context,size,chain⟩ := scanned
    change j.context = ctx at context
    change j.count.toNat = 0 + t.effects.length at size
    rw [Nat.zero_add] at size
    rw [Option.map_some,Option.some.injEq,EffectJournal.digested,context,size,chain,
      and_iff_right pass.1,and_iff_right pass.2]
    rfl

-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read/decode.rs::impl FundedRecord
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::impl AllocatedFastpqEffectsV1
-- Rust: crates/iroha_allocation/src/lib.rs::impl AllocationCharge
/-- Pool identities stand for the addresses compared by Arc::ptr_eq.
Each retained parser contributes all its pending and completed charges.
Absent parsers and absent quantity slots contribute no address. -/
structure TapeOwners where
  effects : Nat
  ledger : Nat
  nested : List Nat

structure Owners where
  entries : Nat
  leaves : Nat
  tapes : Nat
  inner : List TapeOwners

def belongs (pool : Nat) (owners : Owners) (r : Record A) : Bool :=
  decide (owners.entries = pool ∧ owners.leaves = pool ∧ owners.tapes = pool ∧
    owners.inner.length = r.tapes.length) &&
  owners.inner.all fun o => decide (o.effects = pool ∧ o.ledger = pool) &&
    o.nested.all fun p => decide (p = pool)

theorem belongs_iff {pool owners} : belongs pool owners r = true ↔
    owners.entries = pool ∧ owners.leaves = pool ∧ owners.tapes = pool ∧
    owners.inner.length = r.tapes.length ∧
    ∀ o ∈ owners.inner, o.effects = pool ∧ o.ledger = pool ∧ ∀ p ∈ o.nested, p = pool := by
  simp only [belongs,Bool.and_eq_true,decide_eq_true_eq,List.all_eq_true,and_assoc]

theorem selected_owner {pool owners} (ok : belongs pool owners r = true)
    {i : Nat} {t : Tape A} (hit : r.tapes[i]? = some t) :
    ∃ o, owners.inner[i]? = some o ∧ o.effects = pool ∧ o.ledger = pool ∧
      ∀ p ∈ o.nested, p = pool := by
  obtain ⟨_,_,_,len,all⟩ := belongs_iff.mp ok
  obtain ⟨lt,_⟩ := List.getElem?_eq_some_iff.mp hit
  have bound : i < owners.inner.length := len.symm ▸ lt
  exact ⟨owners.inner[i],List.getElem?_eq_getElem bound,all _ (List.getElem_mem bound)⟩

/-- P denotes the complete path, including its commitment and all siblings.
The same list of ordinary writes feeds both from_witness and D7 selection. -/
structure Context (P : Type) where
  native : Native
  height : UInt64
  carrier : Hash
  writes : List KV
  fromWitness : List KV → Option P
  certified : P
  pool : Nat
  contextStable : Bool

structure Funded (A : Type) where
  record : Record A
  owners : Owners
  tapeStable : Bool

inductive Contents (A : Type) where
  | empty (manifest : Manifest)
  | complete (record : Record A)

def entry (contents : Contents A) (i : Nat) : Option (Tape A × Leaf) := do
  let .complete r := contents | none
  let t ← r.tapes[i]?
  let l ← r.leaves[i]?
  return (t,l)

theorem entry_iff {i : Nat} {t : Tape A} {l : Leaf} : entry (.complete r) i = some (t,l) ↔
    r.tapes[i]? = some t ∧ r.leaves[i]? = some l := by
  cases ht : r.tapes[i]? <;> cases hl : r.leaves[i]? <;> simp [entry,ht,hl]

variable {P : Type} [DecidableEq P] {c : Context P} {funded : Option (Funded A)}

def check (c : Context P) (lim : Limits) : Option Manifest :=
  if c.height = c.native.source.height ∧ c.carrier = c.native.carrier ∧
     c.fromWitness c.writes = some c.certified then
    select c.native lim c.writes
  else none

theorem check_iff : check c lim = some m ↔
    c.height = c.native.source.height ∧ c.carrier = c.native.carrier ∧
    c.fromWitness c.writes = some c.certified ∧ authenticate c.native lim c.writes m = true := by
  unfold check
  rw [authenticate,decide_eq_true_eq]
  split
  · rename_i h
    simp only [h.1,h.2.1,h.2.2,true_and]
  · rename_i no
    exact ⟨fun h => (nomatch h),fun h => False.elim (no ⟨h.1,h.2.1,h.2.2.1⟩)⟩

/-- Success projection of a completed read. A missing tape graph can still
yield the authenticated empty manifest if no statements were committed. -/
def read (digest : Tape A → Option Hash) (c : Context P) (lim : Limits)
    (funded : Option (Funded A)) : Option (Contents A) := do
  let m ← check c lim
  if m.statements = 0 then
    if c.contextStable then some (.empty m) else none
  else
    let f ← funded
    if belongs c.pool f.owners f.record && verify digest c.native m lim f.record &&
        c.contextStable && f.tapeStable then some (.complete f.record) else none

theorem empty_iff : read digest c lim funded = some (.empty m) ↔
    check c lim = some m ∧ m.statements = 0 ∧ c.contextStable = true := by
  constructor
  · intro ok
    obtain ⟨x,checked,rest⟩ := Option.bind_eq_some_iff.mp ok
    split at rest
    · split at rest
      · cases rest
        exact ⟨checked,by assumption,by assumption⟩
      · cases rest
    · obtain ⟨_,_,done⟩ := Option.bind_eq_some_iff.mp rest
      split at done <;> cases done
  · rintro ⟨checked,zero,stable⟩
    simp [read,checked,zero,stable]

theorem complete_iff : read digest c lim funded = some (.complete r) ↔
    ∃ f, funded = some f ∧ f.record = r ∧ check c lim = some r.manifest ∧
      r.manifest.statements ≠ 0 ∧ belongs c.pool f.owners r = true ∧
      verify digest c.native r.manifest lim r = true ∧
      c.contextStable = true ∧ f.tapeStable = true := by
  constructor
  · intro ok
    obtain ⟨x,checked,rest⟩ := Option.bind_eq_some_iff.mp ok
    split at rest
    · split at rest <;> cases rest
    · rename_i nonzero
      obtain ⟨f,found,done⟩ := Option.bind_eq_some_iff.mp rest
      split at done
      · rename_i pass
        cases done
        simp only [Bool.and_eq_true] at pass
        obtain ⟨⟨⟨owned,verified⟩,ctx⟩,tape⟩ := pass
        have same := (verify_iff.mp verified).manifest
        subst x
        exact ⟨f,found,rfl,checked,nonzero,owned,verified,ctx,tape⟩
      · cases done
  · rintro ⟨f,rfl,rfl,checked,nonzero,owned,verified,ctx,tape⟩
    simp [read,checked,nonzero,owned,verified,ctx,tape]

def manifest : Contents A → Manifest
  | .empty m => m
  | .complete r => r.manifest

/-- Every reported statement index is usable. No index can be read in
an empty source, even if its executed-entry count is positive. -/
theorem read_domain {x : Contents A} (ok : read digest c lim funded = some x) (i : Nat) :
    (∃ t l, entry x i = some (t,l)) ↔ i < (manifest x).statements.toNat := by
  cases x with
  | empty m =>
    obtain ⟨_,zero,_⟩ := empty_iff.mp ok
    simp [manifest,zero,entry]
  | complete r =>
    obtain ⟨_,_,_,_,_,_,verified,_⟩ := complete_iff.mp ok
    rw [manifest,(rebuilt verified).2.2.1]
    constructor
    · rintro ⟨t,l,found⟩
      obtain ⟨bound,_⟩ := List.getElem?_eq_some_iff.mp (entry_iff.mp found).2
      exact bound
    · intro bound
      have hit := List.getElem?_eq_getElem bound
      obtain ⟨t,got,_⟩ := selected verified hit
      exact ⟨t,_,entry_iff.mpr ⟨got,hit⟩⟩

/-- The indexed effect journal belongs to the original network and height.
Its location uses the statement index for both vectors, and the entry index
for the executed inventory. No digest equality is required of the caller. -/
theorem read_selected {x : Contents FundedTape.Effect} {fs : Option (Funded FundedTape.Effect)}
    (ok : read hashTape c lim fs = some x) {i : Nat} {t : Tape FundedTape.Effect} {l : Leaf}
    (hit : entry x i = some (t,l)) :
    ∃ f o, fs = some f ∧ x = .complete f.record ∧
      c.height = c.native.source.height ∧ c.carrier = c.native.carrier ∧
      c.fromWitness c.writes = some c.certified ∧
      family c.writes = [(key,frame f.record.manifest)] ∧
      Verified hashTape c.native f.record.manifest lim f.record ∧
      f.record.leaves[i]? = some l ∧ f.record.tapes[i]? = some t ∧
      f.record.entries[l.entryIndex.toNat]? = some l.entry ∧
      f.owners.inner[i]? = some o ∧ o.effects = c.pool ∧ o.ledger = c.pool ∧
      (∀ p ∈ o.nested, p = c.pool) ∧
      t.source = c.native.source ∧ l.source = c.native.source ∧ t.entry = l.entry ∧
      l.index.toNat = i ∧ i ≤ l.entryIndex.toNat ∧
      l.count ≠ 0 ∧ t.effects.length = l.count.toNat ∧
      t.effects.length ≤ lim.effects ∧ EffectJournal.Contiguous 0 t.effects ∧
      EffectJournal.source EffectWire.frame (EffectContext.frame (c.native.source,l.entry))
        t.effects = l.digest := by
  cases x with
  | empty => cases hit
  | complete r =>
    obtain ⟨f,found,rfl,checkOk,_,owned,verified,_⟩ := complete_iff.mp ok
    obtain ⟨ht,carrier,path,auth⟩ := check_iff.mp checkOk
    obtain ⟨uniqueKey,_,_,valid⟩ := authenticate_iff.mp auth
    obtain ⟨tape,leaf⟩ := entry_iff.mp hit
    obtain ⟨o,owner,effects,ledger,nested⟩ := selected_owner owned tape
    obtain ⟨u,get,src,eq,original,idx,ls,le,_,pos,count,bound,committed⟩ := selected verified leaf
    obtain rfl := Option.some.inj (get.symm.trans tape)
    obtain ⟨ordered,_,exactDigest⟩ := hashTape_iff.mp committed
    have source := src.trans valid.1
    rw [source,eq] at exactDigest
    exact ⟨f,o,found,rfl,ht,carrier,path,uniqueKey,verify_iff.mp verified,leaf,tape,
      original,owner,effects,ledger,nested,source,ls.trans valid.1,eq,idx,le,pos,count,
      bound,ordered,exactDigest⟩

#print axioms recover
#print axioms decode_iff
#print axioms unique_iff
#print axioms authenticate_iff
#print axioms rows_iff
#print axioms verify_iff
#print axioms rebuilt
#print axioms selected
#print axioms hashTape_iff
#print axioms belongs_iff
#print axioms selected_owner
#print axioms entry_iff
#print axioms check_iff
#print axioms empty_iff
#print axioms complete_iff
#print axioms read_domain
#print axioms read_selected
end Fastpq.Security.DeployArchiveRecord
