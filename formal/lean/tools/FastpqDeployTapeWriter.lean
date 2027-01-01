import FastpqDeployArchivePayment

/-! The original archive produces SourceRef.tapes by statement position.
At each step the leaf supplies a key for the immutable binary search. An
entry index can skip arbitrarily many executed entries with no effects.
Norito rejects a short traversal even when its emitted prefix is valid.

The file theorem starts with a successful publication and recovery of
the same frame. It proves equality of the bare tape bytes before using
a decoder and derives the iterator store's repeated-key condition.
TODO: connect the frozen rows and their pool identities to the live State
allocations, and the transport policy and Kura I/O to the same file. -/

-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source.rs::impl<'a> Iterator for TapeIterator<'a> {
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source.rs::impl norito::core::SerializePayload for Tapes<'_> {
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source.rs::let projection = SourceRef {
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source/witness.rs::pub(crate) fn admit_quantity_archive(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source/witness.rs::impl AdmittedQuantityArchive {
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source/witness/original_rows.rs::pub(super) fn checked_entry(
-- Rust: crates/norito/src/core.rs::impl EntryCount {
-- Rust: crates/norito/src/core.rs::pub fn write_element_sequence<T, I>(
namespace Fastpq.Security.DeployTapeWriter
open SourceAdmission (Hash Leaf Entry)
open NoritoProof (Bytes)
open DeployArchiveRead (Tape Body Full Media bytes body)
open DeployArchiveRecord (Manifest hashTape data)
open DeployResult (Image)
open IteratorExecution (Request)
open DeploySealed (Trace)
set_option maxHeartbeats 850000
set_option maxRecDepth 16384

abbrev Archive := CapturedArchive.Archive FundedTape.Effect
abbrev Rows := CapturedArchive.Rows FundedTape.Effect

structure Writer where
  height : UInt64
  carrier : Hash
  manifest : Manifest
  pool : Nat
  rows : Option (Nat × Rows)

/-- Admission borrows the immutable original graph. On the empty path
the producer needs no retained archive and clones no row owner. -/
def archive (w : Writer) (es : List Entry) (ls : List Leaf) : Archive :=
  ⟨w.manifest.complete,ls,es,w.pool,if ls.isEmpty then none else w.rows,hashTape⟩

def find (w : Writer) (key : Hash) : Option Tape :=
  w.rows.bind fun p => CapturedArchive.search p.2 key

/-- On a failed lookup next does not advance the cursor. -/
def next (a : Archive) (i stop : Nat) : Option Tape × Nat :=
  if i = stop then (none,i)
  else match CapturedArchive.entry a i with
    | none => (none,i)
    | some (_,t) => (some t,i+1)

theorem stop (a : Archive) (i : Nat) : next a i i = (none,i) := by simp [next]

theorem step {a : Archive} {i last : Nat} {t : Tape} (inside : i < last) :
    next a i last = (some t,i+1) ↔ ∃ l, CapturedArchive.entry a i = some (l,t) := by
  cases eq : CapturedArchive.entry a i with
  | none => simp [next,Nat.ne_of_lt inside,eq]
  | some p => rcases p with ⟨l,u⟩; simp [next,Nat.ne_of_lt inside,eq]

/-- The second argument is the exact-size hint. After each accepted
field both the hint and EntryCount decrease by one. If next terminates
early, EntryCount.finish rejects the remaining positive count. -/
def gather (a : Archive) : Nat → Nat → Option (List Tape)
  | _,0 => some []
  | i,n+1 =>
    match next a i (i+n+1) with
    | (none,_) => none
    | (some t,j) => (gather a j n).map (t :: ·)

theorem gather_step (a : Archive) (i n : Nat) :
    gather a i (n+1) = (CapturedArchive.entry a i).bind fun p =>
      (gather a (i+1) n).map (p.2 :: ·) := by
  have diff : i ≠ i+n+1 := by omega
  cases eq : CapturedArchive.entry a i <;> simp [gather,next,diff,eq]

theorem full_iff (a : Archive) (i n : Nat) :
    (gather a i n).isSome = true ↔
      ∀ j, j < n → (CapturedArchive.entry a (i+j)).isSome = true := by
  induction n generalizing i with
  | zero => simp [gather]
  | succ n ih =>
    rw [gather_step]
    cases eq : CapturedArchive.entry a i with
    | none =>
      constructor
      · intro bad
        cases bad
      · intro all
        have impossible := all 0 (Nat.succ_pos _)
        rw [Nat.add_zero,eq] at impossible
        cases impossible
    | some p =>
      rw [Option.bind_some,Option.isSome_map,ih]
      constructor
      · intro all j bound
        cases j with
        | zero => rw [Nat.add_zero,eq]; rfl
        | succ j => rw [show i+j.succ = i+1+j by omega]; exact all j (by omega)
      · intro all j bound
        rw [show i+1+j = i+(j+1) by omega]
        exact all (j+1) (by omega)

theorem ordered {a : Archive} {i n : Nat} {ts : List Tape}
    (done : gather a i n = some ts) :
    ts.length = n ∧ ∀ j, j < n →
      ∃ l t, CapturedArchive.entry a (i+j) = some (l,t) ∧ ts[j]? = some t := by
  induction n generalizing i ts with
  | zero => simp [gather] at done; simp [done]
  | succ n ih =>
    rw [gather_step] at done
    obtain ⟨⟨l,t⟩,head,more⟩ := Option.bind_eq_some_iff.mp done
    obtain ⟨us,tail,rfl⟩ := Option.map_eq_some_iff.mp more
    obtain ⟨len,all⟩ := ih tail
    refine ⟨by simp [len],?_⟩
    intro j bound
    cases j with
    | zero => exact ⟨l,t,head,rfl⟩
    | succ j =>
      rw [show i+j.succ = i+1+j by omega]
      exact all j (by omega)

/-- Successful archive admission is enough to guarantee every lookup
needed by both the sizing and serialization traversals. -/
theorem traversable {a : Archive} (ok : CapturedArchive.admit a = true) :
    ∃ ts, gather a 0 a.leaves.length = some ts := by
  apply Option.isSome_iff_exists.mp
  apply (full_iff ..).mpr
  intro j bound
  obtain ⟨l,t,found⟩ := ((CapturedArchive.admit_iff a).mp ok).2 j bound
  rw [Nat.zero_add,CapturedArchive.reuse_eq a ok,found]
  rfl

def record (w : Writer) (es : List Entry) (ls : List Leaf) (ts : List Tape) : Body :=
  ⟨w.height,w.carrier,(DeployArchiveRecord.frame w.manifest).drop 40,es,ls,ts.map bytes⟩

/-- The ordinary non-byte sequence path emits an eight-byte count and
the layout-framed bare payload of each field. -/
def sequence (a : Archive) : Option Bytes :=
  (gather a 0 a.leaves.length).map fun ts =>
    DecoderRefinement.writeLE 8 a.leaves.length ++ CompactFields.pack (ts.map bytes)

def project (w : Writer) (es : List Entry) (ls : List Leaf) : Option Body :=
  let a := archive w es ls
  if CapturedArchive.admit a && decide (ls.length < 2^64) then
    (gather a 0 ls.length).map (record w es ls)
  else none

variable {w : Writer} {es : List Entry} {ls : List Leaf} {b : Body}

theorem project_iff : project w es ls = some b ↔
    CapturedArchive.admit (archive w es ls) = true ∧ ls.length < 2^64 ∧
    ∃ ts, gather (archive w es ls) 0 ls.length = some ts ∧ record w es ls ts = b := by
  simp only [project,Bool.and_eq_true,decide_eq_true_eq]
  split
  · rename_i yes
    rw [Option.map_eq_some_iff,and_iff_right yes.1,and_iff_right yes.2]
  · rename_i no
    exact ⟨fun h => (nomatch h),fun h => False.elim (no ⟨h.1,h.2.1⟩)⟩

theorem project_domain :
    (project w es ls).isSome = true ↔
    CapturedArchive.admit (archive w es ls) = true ∧ ls.length < 2^64 := by
  constructor
  · intro ok
    obtain ⟨_,run⟩ := Option.isSome_iff_exists.mp ok
    obtain ⟨admit,bound,_⟩ := project_iff.mp run
    exact ⟨admit,bound⟩
  · rintro ⟨admit,bound⟩
    obtain ⟨ts,run⟩ := traversable admit
    exact Option.isSome_iff_exists.mpr ⟨_,project_iff.mpr ⟨admit,bound,ts,run,rfl⟩⟩

theorem sequence_exact (ok : project w es ls = some b) :
    b.tapes.length = ls.length ∧
    sequence (archive w es ls) = some (CompactFields.sequence b.tapes) ∧
    (DeployArchiveWire.parts b)[5]? = some (CompactFields.sequence b.tapes) := by
  obtain ⟨_,_,ts,run,rfl⟩ := project_iff.mp ok
  have len := (ordered run).1
  refine ⟨by simp only [record,List.length_map,len],?_,rfl⟩
  change (gather (archive w es ls) 0 ls.length).map _ =
    some (CompactFields.sequence (ts.map bytes))
  rw [run,Option.map_some,CompactFields.sequence,List.length_map,len]
  rfl

theorem projected_at (ok : project w es ls = some b)
    {i : Nat} {l : Leaf} (hit : ls[i]? = some l) :
    ∃ u, CapturedArchive.entry (archive w es ls) i = some (l,u) ∧
      CapturedArchive.checkedEntry (archive w es ls) i = some (l,u) ∧
      b.tapes[i]? = some (bytes u) := by
  obtain ⟨admitted,_,ts,run,rfl⟩ := project_iff.mp ok
  obtain ⟨lt,_⟩ := List.getElem?_eq_some_iff.mp hit
  obtain ⟨y,u,chosen,atTape⟩ := (ordered run).2 i lt
  rw [Nat.zero_add] at chosen
  have atLeaf : ls[i]? = some y := ((CapturedArchive.entry_iff ..).mp chosen).1
  obtain rfl := Option.some.inj (atLeaf.symm.trans hit)
  exact ⟨u,chosen,by rw [← CapturedArchive.reuse_eq _ admitted];exact chosen,
    by simp only [record,List.getElem?_map,atTape,Option.map_some]⟩

theorem original {i : Nat} {l : Leaf} {u : Tape}
    (checked : CapturedArchive.checkedEntry (archive w es ls) i = some (l,u)) :
    find w l.entry.hash = some u ∧
    (∃ rows, w.rows = some (w.pool,rows) ∧
      CapturedArchive.search rows l.entry.hash = some u ∧ (l.entry.hash,u) ∈ rows) ∧
    es[l.entryIndex.toNat]? = some u.entry ∧ u.source = l.source ∧
    l.count.toNat = u.effects.length ∧ hashTape u = some l.digest := by
  obtain ⟨found,pool,ctx⟩ := (CapturedArchive.checked_iff ..).mp checked
  obtain ⟨hit,⟨p,rs⟩,row,search⟩ := (CapturedArchive.entry_iff ..).mp found
  rw [row,Option.map_some] at pool
  have same : p = w.pool := Option.some.inj pool
  subst p
  have nonempty : ls.isEmpty = false := by
    change ls[i]? = some l at hit
    cases ls <;> simp_all only [List.getElem?_nil,reduceCtorEq,List.isEmpty_cons]
  have kept : w.rows = some (w.pool,rs) := by
    simpa only [archive,nonempty,Bool.false_eq_true,↓reduceIte] using row
  exact ⟨by rw [find,kept,Option.bind_some];exact search,
    ⟨rs,kept,search,CapturedArchive.search_mem rs l.entry.hash u search⟩,ctx⟩

theorem bare_manifest {a b : Manifest} (ca : a.complete = true) (cb : b.complete = true)
    (eq : (DeployArchiveRecord.frame a).drop 40 = (DeployArchiveRecord.frame b).drop 40) :
    a = b := by
  unfold DeployArchiveRecord.frame at eq
  rw [DeployArchiveWire.completeBare,DeployArchiveWire.completeBare] at eq
  have all := congrArg DeployArchiveWire.projectManifest eq
  rw [DeployArchiveWire.manifestRecover,DeployArchiveWire.manifestRecover] at all
  rcases a with ⟨s,n,h,c,k,r⟩
  rcases b with ⟨s',n',h',c',k',r'⟩
  simp only at ca cb all
  cases all
  rw [ca,cb]

/-- Raw bytes and context follow from projection and recovery alone.
Equality of typed values uses the producer's canonical amount and
incarnation domain, because the model also permits arbitrary naturals. -/
structure Link (w : Writer) (r : Full) (i : Nat) (l : Leaf) (t u : Tape) : Prop where
  recovered : DeployArchiveRecord.entry (.complete r) i = some (t,l)
  producer : CapturedArchive.entry (archive w r.entries r.leaves) i = some (l,u)
  checked : CapturedArchive.checkedEntry (archive w r.entries r.leaves) i = some (l,u)
  key : find w t.entry.hash = some u
  retained : ∃ rows, w.rows = some (w.pool,rows) ∧
    CapturedArchive.search rows l.entry.hash = some u ∧ (l.entry.hash,u) ∈ rows
  statement : l.index.toNat = i
  sparse : i ≤ l.entryIndex.toNat
  executed : r.entries[l.entryIndex.toNat]? = some l.entry
  source : u.source = l.source
  identity : u.entry = l.entry
  count : l.count.toNat = u.effects.length
  digest : hashTape u = some l.digest
  payload : bytes u = bytes t
  parsed : EffectTape.read (bytes u) = some (data t)
  typed : (∀ e ∈ u.effects, FundedBinding.valid e = true) → u = t

theorem same_value {t u : Tape} {count : UInt32}
    (parsed : EffectTape.read (bytes u) = some (data t))
    (len : count.toNat = u.effects.length)
    (valid : ∀ e ∈ u.effects, FundedBinding.valid e = true) : u = t := by
  have small : u.effects.length < 2^32 := by rw [← len];exact count.toNat_lt
  have shape : EffectTape.Valid (data u) := ⟨small,valid⟩
  have same := Option.some.inj ((EffectTape.recover shape).symm.trans parsed)
  exact congrArg DeployArchiveRead.fromData same

variable {P : Type} [DecidableEq P] {c : DeployArchiveRecord.Context P}
  {lim : DeployArchiveRecord.Limits} {file : Media} {r : Full}

theorem selected (ok : DeployArchiveRead.recover c lim file = some r)
    (written : project w r.entries r.leaves = some (body r)) {i : Nat} {l : Leaf} {t : Tape}
    (hit : DeployArchiveRecord.entry (.complete r) i = some (t,l)) :
    ∃ u, Link w r i l t u := by
  obtain ⟨readTape,readLeaf⟩ := DeployArchiveRecord.entry_iff.mp hit
  obtain ⟨u,found,checked,position⟩ := projected_at written readLeaf
  obtain ⟨lookup,row,atEntry,source,len,digest⟩ := original checked
  have accepted := DeployArchiveRead.accepted.mp ok
  obtain ⟨t',atTape,_,same,executed,idx,_,lo,_⟩ :=
    DeployArchiveRecord.selected accepted.verified readLeaf
  obtain rfl := Option.some.inj (atTape.symm.trans readTape)
  have payload : bytes u = bytes t' := by
    simp only [body,List.getElem?_map,atTape,Option.map_some,Option.some.injEq] at position
    exact position.symm
  have parsed : EffectTape.read (bytes u) = some (data t') := by
    rw [payload]
    exact EffectTape.recover ((DeployArchiveRead.decoded.mp accepted.parse).2.2.2 _
      (List.mem_of_getElem? atTape))
  exact ⟨u,hit,found,checked,by rw [same];exact lookup,row,idx,lo,executed,source,
    Option.some.inj (atEntry.symm.trans executed),len,digest,payload,parsed,
    same_value parsed len⟩

theorem lookup_member (ok : DeployArchiveRead.recover c lim file = some r)
    (written : project w r.entries r.leaves = some (body r)) {t : Tape}
    (mem : t ∈ r.tapes) : ∃ u, find w t.entry.hash = some u ∧ bytes u = bytes t := by
  obtain ⟨i,get⟩ := List.mem_iff_getElem?.mp mem
  have len := (DeployArchiveRecord.verify_iff.mp (DeployArchiveRead.accepted.mp ok).verified).lengths
  obtain ⟨lt,_⟩ := List.getElem?_eq_some_iff.mp get
  rw [len] at lt
  have hit := DeployArchiveRecord.entry_iff.mpr ⟨get,List.getElem?_eq_getElem lt⟩
  obtain ⟨u,link⟩ := selected ok written hit
  exact ⟨u,link.key,link.payload⟩

/-- Repeated keys force agreement because the search is a deterministic
function of the same frozen rows and key. No assumption about the hash
function or even the ordering of the supplied rows is needed. -/
theorem compatible (ok : DeployArchiveRead.recover c lim file = some r)
    (written : project w r.entries r.leaves = some (body r)) :
    DeployArchiveJournal.consistent (.complete r) = true := by
  apply DeployArchiveJournal.consistent_iff.mpr
  intro a ma b mb same
  obtain ⟨u,found,left⟩ := lookup_member ok written ma
  obtain ⟨v,seen,right⟩ := lookup_member ok written mb
  rw [same,seen] at found
  cases Option.some.inj found
  exact left.symm.trans right

/-- If every archived effect is a canonical typed value, the complete
producer sequence is the recovered vector in order, including duplicates. -/
def Canonical (w : Writer) :=
  ∀ p rs, w.rows = some (p,rs) → ∀ h u, (h,u) ∈ rs →
    ∀ e ∈ u.effects, FundedBinding.valid e = true

omit [DecidableEq P] in
theorem Link.identical {i l t u} (h : Link w r i l t u) (shape : Canonical w) : u = t := by
  obtain ⟨rs,frozen,_,mem⟩ := h.retained
  exact h.typed (shape _ rs frozen _ u mem)

-- Rust: crates/iroha_primitives/src/numeric.rs::pub const MAX_MANTISSA_BITS: usize = 512;
-- Rust: crates/iroha_primitives/src/numeric.rs::pub struct Quantity(Numeric);
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::pub enum FastpqExecutionEffectKindV1 {
section
open TransferWire (written load split_append split_single untriple_eq)
open DecoderRefinement (writeLE little)
open FundedTape (Quantity Effect Values Op)
set_option exponentiation.threshold 608

/-- A Quantity has a nonnegative mantissa in the signed 512-bit
domain. Directly recover the digits and scale, even before checking
for trailing fractional zeros. -/
theorem quantity {q : Quantity} (fits : q.magnitude < 2^511) :
    EffectQuantity.read (EffectQuantity.body q) = q := by
  let d := EffectQuantity.decimal q
  have bound : 2*q.magnitude < 256^64 := by
    rw [show (256:Nat)^64 = 2 * 2^511 by decide]
    omega
  have wide := (EffectQuantity.bounds bound).2.1
  have mag : d.mantissa < 256^d.width :=
    Nat.lt_of_le_of_lt (show q.magnitude ≤ 2*q.magnitude by omega) wide
  have scale : d.scale < 256^4 :=
    Nat.lt_trans q.scale.isLt (show 29 < 256^4 by decide)
  have drop : (writeLE 4 d.width ++ writeLE d.width d.mantissa).drop 4 =
      writeLE d.width d.mantissa :=
    written 4 d.width ▸ List.drop_left (l₁ := writeLE 4 d.width) (l₂ := writeLE d.width d.mantissa)
  have read : TransferWire.readDecimal (TransferWire.decimal d) = d := by
    simp only [TransferWire.readDecimal,TransferWire.decimal,split_append,split_single,
      drop,written,load _ _ mag,load _ _ scale]
  change EffectQuantity.restore (TransferWire.readDecimal (TransferWire.decimal d)) = q
  rw [read]
  exact congrArg (Quantity.mk q.magnitude) (Fin.ext (Nat.mod_eq_of_lt q.scale.isLt))

theorem values {v : Values} (fits : FundedDecimal.Small v) :
    EffectWire.readValues (EffectWire.quantities v) = v := by
  obtain ⟨m,a,b,y,z⟩ := fits
  simp only [EffectWire.readValues,EffectWire.quantities,split_append,untriple_eq,
    quantity m,quantity a,quantity b,quantity y,quantity z]

theorem operation {op : Op} (fits : FundedDecimal.Small op.values) :
    EffectWire.readKind (EffectWire.kind op) = some op := by
  rw [EffectWire.readKind,EffectWire.untag_eq]
  cases op with
  | transfer i l j r v | mint i l v | burn i l v =>
    have eq : EffectWire.readValues (EffectWire.quantities v) = v := values fits
    simp only [Op.rank,EffectWire.payload,split_append,EffectWire.balance_eq,eq]
  | retire a => simp only [Op.rank,EffectWire.payload,FundedKey.name_recover]

theorem effect {e : Effect} (fits : FundedBinding.small e = true) :
    EffectWire.project (EffectWire.body e) = some e := by
  have ordinal := load 4 _ e.ordinal.toNat_lt
  have bounded : FundedDecimal.Small e.op.values := by
    simpa only [FundedBinding.small,FundedDecimal.Small,decide_eq_true_eq] using fits
  simp [EffectWire.project,EffectWire.body,split_append,untriple_eq,
    operation bounded,ordinal,TransferWire.fixed_eq]

theorem records {us ts : List Effect} (len : us.length = ts.length)
    (bound : ∀ e ∈ us, FundedBinding.small e = true)
    (valid : ∀ e ∈ ts, FundedBinding.valid e = true)
    (raw : EffectTape.records us = EffectTape.records ts) : us = ts := by
  induction us generalizing ts with
  | nil => cases ts <;> simp_all only [List.length_nil,List.length_cons,Nat.zero_ne_add_one]
  | cons a us ih =>
    cases ts with
    | nil => simp at len
    | cons b ts =>
      rw [EffectTape.records,EffectTape.records] at raw
      obtain ⟨head,tail⟩ := StatementBinding.split_field raw
      have projected := congrArg EffectWire.project head
      rw [effect (bound a List.mem_cons_self),
        EffectWire.project_eq (valid b List.mem_cons_self)] at projected
      have same := ih (Nat.succ.inj len)
        (fun e mem => bound e (List.mem_cons_of_mem _ mem))
        (fun e mem => valid e (List.mem_cons_of_mem _ mem)) tail
      rw [Option.some.inj projected,same]

theorem sequence_read (ts : List Effect) (fits : ts.length < 2^32) :
    little ((EffectTape.sequence ts).take 8) = ts.length ∧
    (EffectTape.sequence ts).drop 8 = EffectTape.records ts := by
  have front : (EffectTape.sequence ts).take 8 = writeLE 8 ts.length :=
    written 8 ts.length ▸ List.take_left (l₁ := writeLE 8 ts.length) (l₂ := EffectTape.records ts)
  have tail : (EffectTape.sequence ts).drop 8 = EffectTape.records ts :=
    written 8 ts.length ▸ List.drop_left (l₁ := writeLE 8 ts.length) (l₂ := EffectTape.records ts)
  exact ⟨by rw [front,load 8 _ (show ts.length < 256^8 by omega)],tail⟩

/-- The recovery check supplies canonicality on the read side. Equality
of the original values needs only representability of their mantissas. -/
theorem bounded_value {t u : Tape} (parsed : EffectTape.read (bytes u) = some (data t))
    (fits : u.effects.length < 2^32) (bound : ∀ e ∈ u.effects, FundedBinding.small e = true) :
    u = t := by
  obtain ⟨⟨small,valid⟩,raw⟩ := EffectTape.read_iff.mp parsed
  change EffectTape.body (data u) = EffectTape.body (data t) at raw
  unfold EffectTape.body at raw
  obtain ⟨context,field⟩ := StatementBinding.split_field raw
  have ctx := congrArg EffectContext.unpack context
  rw [EffectContext.recover,EffectContext.recover] at ctx
  have seq := congrArg (fun b => (TransferWire.splitField b).1) field
  simp only [split_single] at seq
  have left := sequence_read u.effects fits
  have right := sequence_read t.effects small
  change EffectTape.sequence u.effects = EffectTape.sequence t.effects at seq
  rw [seq] at left
  have same := records (left.1.symm.trans right.1) bound valid (left.2.symm.trans right.2)
  have src : u.source = t.source := congrArg Prod.fst ctx
  have ent : u.entry = t.entry := congrArg Prod.snd ctx
  change SourceAdmission.Tape.mk u.source u.entry u.effects = t
  rw [src,ent,same]

end

omit [DecidableEq P] in
theorem Link.bounded {i l t u} (h : Link w r i l t u)
    (bound : ∀ e ∈ u.effects, FundedBinding.small e = true) : u = t := by
  have fits : u.effects.length < 2^32 := by rw [← h.count];exact l.count.toNat_lt
  exact bounded_value h.parsed fits bound

def Bounded (w : Writer) :=
  ∀ p rs, w.rows = some (p,rs) → ∀ h u, (h,u) ∈ rs →
    ∀ e ∈ u.effects, FundedBinding.small e = true

theorem assembled (ok : DeployArchiveRead.recover c lim file = some r)
    (written : project w r.entries r.leaves = some (body r))
    (eqTape : ∀ i l t u, Link w r i l t u → u = t) :
    gather (archive w r.entries r.leaves) 0 r.leaves.length = some r.tapes := by
  obtain ⟨_,_,ts,run,_⟩ := project_iff.mp written
  have all := ordered run
  have len := (DeployArchiveRecord.verify_iff.mp (DeployArchiveRead.accepted.mp ok).verified).lengths
  have same : ts = r.tapes := by
    apply List.ext_getElem (all.1.trans len.symm)
    intro i hts hr
    obtain ⟨l,u,get,atU⟩ := all.2 i (by omega)
    rw [Nat.zero_add] at get
    have hit : DeployArchiveRecord.entry (.complete r) i = some (r.tapes[i],l) :=
      DeployArchiveRecord.entry_iff.mpr
        ⟨List.getElem?_eq_getElem hr,((CapturedArchive.entry_iff ..).mp get).1⟩
    obtain ⟨v,link⟩ := selected ok written hit
    have eq : u = v := (Prod.mk.inj (Option.some.inj (get.symm.trans link.producer))).2
    rw [List.getElem?_eq_getElem hts] at atU
    exact (Option.some.inj atU).trans (eq.trans (eqTape _ _ _ _ link))
  rw [run,same]

theorem exact_tapes (ok : DeployArchiveRead.recover c lim file = some r)
    (written : project w r.entries r.leaves = some (body r)) (shape : Canonical w) :
    gather (archive w r.entries r.leaves) 0 r.leaves.length = some r.tapes :=
  assembled ok written fun _ _ _ _ link => link.identical shape

theorem bounded_tapes (ok : DeployArchiveRead.recover c lim file = some r)
    (written : project w r.entries r.leaves = some (body r)) (small : Bounded w) :
    gather (archive w r.entries r.leaves) 0 r.leaves.length = some r.tapes := by
  apply assembled ok written
  intro i l t u link
  obtain ⟨rs,frozen,_,mem⟩ := link.retained
  exact link.bounded (small _ rs frozen _ u mem)

noncomputable section

/-- SourceRef has no argument for independent tape bytes. Publication
uses the successful output seal and the writer's retained original rows. -/
def publish (x : Trace) (q : Request) (key : Hash) (w : Writer) : Option (Image × Bytes) := do
  let (out,ls) ← DeploySealed.capture x q key
  let b ← project w x.journal.entries ls
  return (out,DeployArchiveWire.frame b)

structure Continuity (x : Trace) (q : Request) (key : Hash) (w : Writer) (out : Image)
    (c : DeployArchiveRecord.Context P) (lim : DeployArchiveRecord.Limits)
    (file : Media) (r : Full) : Prop where
  received : DeployArchiveRead.recover c lim file = some r
  capture : DeploySealed.capture x q key = some (out,r.leaves)
  entries : x.journal.entries = r.entries
  projected : project w r.entries r.leaves = some (body r)
  admitted : CapturedArchive.admit (archive w r.entries r.leaves) = true
  height : w.height = c.native.source.height
  carrier : w.carrier = c.native.carrier
  manifest : w.manifest = r.manifest
  consistent : DeployArchiveJournal.consistent (.complete r) = true
  selected : ∀ {i l t}, DeployArchiveRecord.entry (.complete r) i = some (t,l) →
    ∃ u, Link w r i l t u
  encoded : DeployArchivePayment.publish x q key (body r) = some (out,file.raw)

theorem continuity (ok : DeployArchiveRead.recover c lim file = some r)
    {x : Trace} {q : Request} {key : Hash} {out : Image}
    (written : publish x q key w = some (out,file.raw)) :
    Continuity x q key w out c lim file r := by
  obtain ⟨⟨y,ls⟩,run,next⟩ := Option.bind_eq_some_iff.mp written
  obtain ⟨b,projected,done⟩ := Option.bind_eq_some_iff.mp next
  change some (y,DeployArchiveWire.frame b) = some (out,file.raw) at done
  obtain ⟨rfl,raw⟩ := Prod.mk.inj (Option.some.inj done)
  have fields := (DeployArchiveRead.retained ok raw.symm).symm
  obtain ⟨admitted,_,ts,_,rfl⟩ := project_iff.mp projected
  have entries : x.journal.entries = r.entries := congrArg DeployArchiveWire.Record.entries fields
  have leaves : ls = r.leaves := congrArg DeployArchiveWire.Record.leaves fields
  have v := DeployArchiveRecord.verify_iff.mp (DeployArchiveRead.accepted.mp ok).verified
  have height : w.height = r.height := congrArg DeployArchiveWire.Record.height fields
  have carrier : w.carrier = r.carrier := congrArg DeployArchiveWire.Record.carrier fields
  have complete : w.manifest.complete = true := ((CapturedArchive.admit_iff _).mp admitted).1
  have identity := bare_manifest complete v.complete (congrArg DeployArchiveWire.Record.manifest fields)
  have projection : project w r.entries r.leaves = some (body r) := by
    rw [← entries,← leaves]
    exact projected.trans (congrArg some fields)
  rw [leaves] at run
  refine ⟨ok,run,entries,projection,(project_iff.mp projection).1,height.trans v.height,
    carrier.trans v.carrier,identity,compatible ok projection,selected ok projection,?_⟩
  have fileEq := (DeployArchiveWire.frame_iff.mp (DeployArchiveRead.canonical ok)).2
  simp only [DeployArchivePayment.publish,run,bind,Option.bind_some,entries,fileEq]
  rfl

#print axioms stop
#print axioms step
#print axioms gather_step
#print axioms full_iff
#print axioms ordered
#print axioms traversable
#print axioms project_iff
#print axioms project_domain
#print axioms sequence_exact
#print axioms projected_at
#print axioms original
#print axioms bare_manifest
#print axioms same_value
#print axioms selected
#print axioms lookup_member
#print axioms compatible
#print axioms Link.identical
#print axioms quantity
#print axioms values
#print axioms operation
#print axioms effect
#print axioms records
#print axioms sequence_read
#print axioms bounded_value
#print axioms Link.bounded
#print axioms assembled
#print axioms exact_tapes
#print axioms bounded_tapes
#print axioms continuity
end
end Fastpq.Security.DeployTapeWriter
