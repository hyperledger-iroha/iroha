import FastpqEffectContext

/-! The six compact fields of a SourceRef payload. The two fixed arrays
carry bare records. The independent arrays have separate counts. The tape
projection keeps each exact effect payload for the tape decoder.

The projection is evaluated on a normal canonical read after outer-frame
checks. An accepted reconstruction must reproduce every byte. This models
the PendingRef comparison, not the destination's allocation or retry state.
TODO: compose the live charged tape decoder and frame checks with the
original retained buffers and their source identity. -/

-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source.rs::struct SourceRef<'a> {
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read/decode.rs::macro_rules! fixed_sequence {
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read/decode.rs::struct PendingRef<'a> {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted/fixed.rs::record!(FastpqSourceExecutionEntryV1 {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted/fixed.rs::record!(FastpqOrdinarySourceStatementLeafV1 {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted/fixed.rs::record!(FastpqOrdinarySourceStatementManifestV1 {
-- Rust: crates/iroha_crypto/src/hash.rs::impl<'a> norito::core::DecodeFromSlice<'a> for Hash {
-- Rust: crates/norito/src/core.rs::pub fn write_element_sequence<T, I>(
namespace Fastpq.Security.DeployArchiveWire
open SourceAdmission (Hash Source Entry Leaf marked)
open NoritoProof (Bytes digits)
open DecoderRefinement (writeLE little)
open StatementBinding (field word wide)
open TransferWire (splitField split_append split_single fixed fixed_eq load)
open CompactFields (wrap pack sequence elements)
set_option maxHeartbeats 500000
set_option maxRecDepth 8192

structure Record where
  height : UInt64
  carrier : Hash
  manifest : Bytes
  entries : List Entry
  leaves : List Leaf
  tapes : List Bytes

def entryBody (e : Entry) := ManifestCodec.fields e

def leafBody (l : Leaf) :=
  ManifestCodec.source l.source ++ word l.index.toNat ++ word l.entryIndex.toNat ++
  word l.count.toNat ++ entryBody l.entry ++ field l.digest.toList ++ wide l.slot.toNat ++
  field l.permissionRoot.toList ++ field l.txSetHash.toList

theorem entryBare (e : Entry) : (ManifestCodec.entry e).drop 40 = entryBody e :=
  EffectContext.inner (s:=ManifestCodec.entrySchema) (by decide) _

theorem leafBare (l : Leaf) : (ManifestCodec.leaf l).drop 40 = leafBody l :=
  EffectContext.inner (s:=ManifestCodec.leafSchema) (by decide) _

theorem widths (e : Entry) (l : Leaf) :
    (entryBody e).length = (if e.route.isSome then 93 else 53) ∧
    (leafBody l).length = (if l.entry.route.isSome then 259 else 219) := by
  refine ⟨ManifestCodec.entry_fields e,?_⟩
  rw [← leafBare,List.length_drop,ManifestCodec.leaf_length]
  split <;> rfl

/-- Recover the nested network and height from the first field. -/
def sourceValue (b : Bytes) : Source :=
  let p := splitField b
  ⟨fixed 32 p.1,(little (splitField p.2).1).toUInt64⟩

theorem sourceRead (s : Source) (t : Bytes) :
    (sourceValue (splitField (ManifestCodec.source s ++ t)).1,
      (splitField (ManifestCodec.source s ++ t)).2) = (s,t) := by
  rcases s with ⟨net,height⟩
  simp only [sourceValue,ManifestCodec.source,wide,split_append,split_single,
    fixed_eq,load 8 _ height.toNat_lt]
  simp [Nat.toUInt64]

/-- The same four fields appear at the start of an entry and in the
middle of a leaf. Return the unconsumed suffix to the leaf reader. -/
def takeEntry (raw : Bytes) : Entry × Bytes :=
  let h := splitField raw
  let k := splitField h.2
  let r := splitField k.2
  let d := splitField r.2
  (⟨fixed 32 h.1,EffectContext.kind k.1,EffectContext.route r.1,
    (little (splitField d.1).1).toUInt64⟩,d.2)

theorem entryRead (e : Entry) (t : Bytes) : takeEntry (entryBody e ++ t) = (e,t) := by
  rcases e with ⟨h,k,r,d⟩
  simp only [takeEntry,entryBody,ManifestCodec.fields,word,wide,List.append_assoc,split_append,
    split_single,fixed_eq,EffectContext.kind_eq,EffectContext.route_eq,load 8 _ d.toNat_lt]
  simp [Nat.toUInt64]

def projectEntry (raw : Bytes) := (takeEntry raw).1

theorem entryRecover (e : Entry) : projectEntry (entryBody e) = e := by
  simpa only [projectEntry,List.append_nil] using congrArg Prod.fst (entryRead e [])

def takeSource (raw : Bytes) : Source × Bytes :=
  let p := splitField raw
  (sourceValue p.1,p.2)

def projectLeaf (raw : Bytes) : Leaf :=
  let s := takeSource raw
  let i := splitField s.2
  let j := splitField i.2
  let n := splitField j.2
  let e := takeEntry n.2
  let d := splitField e.2
  let slot := splitField d.2
  let p := splitField slot.2
  ⟨s.1,(little i.1).toUInt32,(little j.1).toUInt32,(little n.1).toUInt32,e.1,
    fixed 32 d.1,(little slot.1).toUInt64,fixed 32 p.1,fixed 32 (splitField p.2).1⟩

theorem takeSource_eq (s : Source) (t : Bytes) : takeSource (ManifestCodec.source s ++ t) = (s,t) :=
  sourceRead s t

theorem leafRecover (l : Leaf) : projectLeaf (leafBody l) = l := by
  rcases l with ⟨s,i,j,n,e,d,k,p,t⟩
  simp only [projectLeaf,leafBody,word,wide,List.append_assoc,takeSource_eq,
    split_append,split_single,entryRead,fixed_eq,load 4 _ i.toNat_lt,load 4 _ j.toNat_lt,
    load 4 _ n.toNat_lt,load 8 _ k.toNat_lt]
  simp [Nat.toUInt32,Nat.toUInt64]

/-- The coverage tag admits both Complete (0) and Unsupported (1).
The former is the one used by the charged payment theorem. -/
structure Manifest where
  source : Source
  total : UInt32
  inventory : Hash
  unsupported : Bool
  statements : UInt32
  root : Hash

def manifestBody (m : Manifest) :=
  ManifestCodec.source m.source ++ word m.total.toNat ++ field m.inventory.toList ++
    word (if m.unsupported then 1 else 0) ++ word m.statements.toNat ++ field m.root.toList

theorem completeBare (s : Source) (n : UInt32) (i : Hash) (k : UInt32) (r : Hash) :
    (ManifestCodec.complete s n i k r).drop 40 = manifestBody ⟨s,n,i,false,k,r⟩ :=
  EffectContext.inner (s:=ManifestCodec.manifestSchema) (by decide) _

def projectManifest (raw : Bytes) : Manifest :=
  let s := takeSource raw
  let n := splitField s.2
  let h := splitField n.2
  let c := splitField h.2
  let k := splitField c.2
  ⟨s.1,(little n.1).toUInt32,fixed 32 h.1,decide (little c.1 = 1),
    (little k.1).toUInt32,fixed 32 (splitField k.2).1⟩

theorem manifestRecover (m : Manifest) : projectManifest (manifestBody m) = m := by
  rcases m with ⟨s,n,i,u,k,r⟩
  have small : (if u then 1 else 0) < 256^4 := by cases u <;> decide
  simp only [projectManifest,manifestBody,word,List.append_assoc,takeSource_eq,split_append,
    split_single,fixed_eq,load 4 _ n.toNat_lt,load 4 _ k.toNat_lt,load 4 _ small]
  cases u <;> simp [Nat.toUInt32]

def entryOK (e : Entry) : Bool :=
  marked e.hash && match e.route with
    | none => true
    | some (_,h) => marked h

/-- Only actual Hash, HashOf and NetworkId fields carry a marker.
The digest, permission root and ordered transaction bytes are raw arrays. -/
def leafOK (l : Leaf) := marked l.source.network && entryOK l.entry

def manifestOK (b : Bytes) : Bool :=
  let m := projectManifest b
  marked m.source.network && marked m.inventory && marked m.root && decide (b = manifestBody m)

theorem manifestCheck (m : Manifest) : manifestOK (manifestBody m) = true ↔
    marked m.source.network = true ∧ marked m.inventory = true ∧ marked m.root = true := by
  simp [manifestOK,manifestRecover,and_assoc]

def parts (r : Record) : List Bytes :=
  [writeLE 8 r.height.toNat,r.carrier.toList,r.manifest,
    sequence (r.entries.map entryBody),sequence (r.leaves.map leafBody),sequence r.tapes]

def payload (r : Record) : Bytes := pack (parts r)

def Valid (r : Record) :=
  (payload r).length < 2^64 ∧ marked r.carrier = true ∧ manifestOK r.manifest = true ∧
    r.entries.all entryOK = true ∧ r.leaves.all leafOK = true

instance (r : Record) : Decidable (Valid r) := by unfold Valid; infer_instance

def project (raw : Bytes) : Option Record := do
  let [h,c,m,es,ls,ts] ← CompactFields.read 6 raw | none
  let entries ← elements es
  let leaves ← elements ls
  let tapes ← elements ts
  return ⟨(little h).toUInt64,fixed 32 c,m,entries.map projectEntry,
    leaves.map projectLeaf,tapes⟩

def read (raw : Bytes) : Option Record := do
  let r ← project raw
  if Valid r ∧ raw = payload r then some r else none

private theorem listFit {xs : List Bytes} (fit : (pack xs).length < 2^64) :
    CompactFields.Sized xs := by
  induction xs with
  | nil => simp [CompactFields.Sized]
  | cons b bs ih =>
    change (wrap b ++ pack bs).length < 2^64 at fit
    rw [wrap,List.length_append,List.length_append] at fit
    exact List.forall_mem_cons.mpr ⟨by omega,ih (by omega)⟩

theorem arrayRead {xs : List Bytes} (fit : (sequence xs).length < 2^64) :
    elements (sequence xs) = some xs := by
  have small : (pack xs).length < 2^64 := by
    rw [sequence,List.length_append] at fit
    omega
  exact CompactFields.elements_iff.mpr
    ⟨Nat.lt_of_le_of_lt (CompactFields.count_le xs) small,listFit small,rfl⟩

theorem recover {r : Record} (fit : (payload r).length < 2^64) :
    project (payload r) = some r := by
  have sizes : CompactFields.Sized (parts r) := listFit fit
  have first : CompactFields.read 6 (payload r) = some (parts r) :=
    CompactFields.read_iff.mpr ⟨rfl,sizes,rfl⟩
  have es := arrayRead (xs:=r.entries.map entryBody) (sizes _ (by simp [parts]))
  have ls := arrayRead (xs:=r.leaves.map leafBody) (sizes _ (by simp [parts]))
  have ts := arrayRead (xs:=r.tapes) (sizes _ (by simp [parts]))
  have onEntries : (r.entries.map entryBody).map projectEntry = r.entries := by
    rw [List.map_map,show projectEntry ∘ entryBody = id from funext entryRecover,List.map_id_fun]
    rfl
  have onLeaves : (r.leaves.map leafBody).map projectLeaf = r.leaves := by
    rw [List.map_map,show projectLeaf ∘ leafBody = id from funext leafRecover,List.map_id_fun]
    rfl
  simp only [project,first,parts,bind,Option.bind_some,es,ls,ts,onEntries,onLeaves,
    fixed_eq,load 8 _ r.height.toNat_lt]
  simp [Nat.toUInt64]

theorem exact {raw : Bytes} {r : Record} :
    read raw = some r ↔ Valid r ∧ raw = payload r := by
  constructor
  · intro ok
    obtain ⟨x,_,next⟩ := Option.bind_eq_some_iff.mp ok
    split at next
    · cases next; assumption
    · contradiction
  · rintro ⟨valid,rfl⟩
    simp only [read,recover valid.1,bind,Option.bind_some,valid,and_self,↓reduceIte]

theorem roundtrip {r : Record} (ok : Valid r) : read (payload r) = some r :=
  exact.mpr ⟨ok,rfl⟩

/-- Equality at this layer needs neither collision resistance nor a
comparison of digest outputs. Typed records follow from the bytes. -/
theorem unique {r s : Record} (valid : Valid r) (same : payload r = payload s) : r = s := by
  have a := recover valid.1
  rw [same,recover (r:=s) (by rw [← same];exact valid.1)] at a
  exact (Option.some.inj a).symm

/-- Limits from SourceReadLimits. The per-tape effect bound belongs to
the tape decoder. Cardinality agreement is enforced by later joins. -/
def Within (r : Record) (maxEntries maxStatements : Nat) :=
  r.entries.length ≤ maxEntries ∧ r.leaves.length ≤ maxStatements ∧
    r.tapes.length ≤ maxStatements

instance (r : Record) (maxEntries maxStatements : Nat) :
    Decidable (Within r maxEntries maxStatements) := by
  unfold Within
  infer_instance

def bounded (raw : Bytes) (maxEntries maxStatements : Nat) : Option Record := do
  let r ← read raw
  if Within r maxEntries maxStatements then some r else none

theorem bounded_iff {raw r e s} :
    bounded raw e s = some r ↔ Valid r ∧ raw = payload r ∧ Within r e s := by
  constructor
  · intro ok
    obtain ⟨x,parsed,next⟩ := Option.bind_eq_some_iff.mp ok
    split at next
    · cases next; exact ⟨(exact.mp parsed).1,(exact.mp parsed).2,by assumption⟩
    · contradiction
  · rintro ⟨valid,rfl,within⟩
    simp only [bounded,roundtrip valid,bind,Option.bind_some,within,↓reduceIte]

/-! RetainedElementSequence prepares every boundary before decoding any
element. Offsets below are relative to the beginning of the sequence.
The count prefix takes eight bytes. The member prefix is compact. -/

-- Rust: crates/norito/src/core.rs::pub struct SequenceSpan {
-- Rust: crates/norito/src/core.rs::fn visit(
-- Rust: crates/norito/src/core/prepared_sequence.rs::fn fill_charged_spans(
-- Rust: crates/norito/src/core/prepared_sequence.rs::pub fn decode_elements<T, E>(

structure Span where
  start : Nat
  stop : Nat
  deriving DecidableEq

def Span.shift (s : Span) (n : Nat) : Span := ⟨n+s.start,n+s.stop⟩

def Span.get (s : Span) (raw : Bytes) : Option Bytes :=
  if s.start ≤ s.stop ∧ s.stop ≤ raw.length then
    some ((raw.drop s.start).take (s.stop-s.start))
  else none

/-- The element visitor after the count, span allocation and logical
charges have succeeded. The second result is the final used offset. -/
def walk : Nat → Nat → Bytes → Option (List Span × Nat)
  | 0, off, _ => some ([],off)
  | n+1, off, bytes => do
    let (len,width) ← FieldDebit.readPrefix 2 bytes
    let start := off + width
    let stop := start + len
    if stop < 2^64 ∧ width + len ≤ bytes.length then
      let (rest,used) ← walk n stop (bytes.drop (width + len))
      return (⟨start,stop⟩ :: rest,used)
    else none

def prepare (raw : Bytes) : Option (List Span × Nat) := do
  let count ← CompactFields.fixed 8 (raw.take 8)
  let data := raw.drop 8
  if count ≤ data.length then walk count 8 data else none

def spans : Nat → List Bytes → List Span
  | _, [] => []
  | off, b::bs =>
    let start := off + (digits 10 b.length).length
    ⟨start,start+b.length⟩ :: spans (off+(wrap b).length) bs

private theorem yes {p : Prop} [Decidable p] {α : Type} {a b : α} (v : p) :
    (if p then a else b) = a := by simp [v]

theorem filled {xs : List Bytes} {off : Nat} (fit : off + (pack xs).length < 2^64) :
    walk xs.length off (pack xs) = some (spans off xs,off+(pack xs).length) := by
  induction xs generalizing off with
  | nil => rfl
  | cons b bs ih =>
    change off + (wrap b ++ pack bs).length < 2^64 at fit
    rw [List.length_append] at fit
    have next := ih (off:=off+(wrap b).length) (by omega)
    have width : (wrap b).length = (digits 10 b.length).length + b.length := List.length_append
    have len : b.length < 2^64 := by omega
    have p : FieldDebit.readPrefix 2 (wrap b ++ pack bs) =
        some (b.length,(digits 10 b.length).length) := by
      rw [wrap,List.append_assoc]
      exact FieldDebit.roundtrip 2 b.length (b ++ pack bs) len
    change walk (bs.length+1) off (wrap b ++ pack bs) =
      some (spans off (b::bs),off+(wrap b ++ pack bs).length)
    have stop : off + (digits 10 b.length).length + b.length = off+(wrap b).length := by omega
    have bounds : off + (digits 10 b.length).length + b.length < 2^64 ∧
        (digits 10 b.length).length + b.length ≤ (wrap b ++ pack bs).length := by
      rw [List.length_append]
      omega
    simp only [walk,p,bind,Option.bind_some]
    rw [yes bounds,stop,← width,List.drop_left,next,Option.bind_some,
      List.length_append,← Nat.add_assoc]
    rw [spans]
    rw [stop]
    rfl

theorem prepared {xs : List Bytes} (fit : (sequence xs).length < 2^64) :
    prepare (sequence xs) = some (spans 8 xs,(sequence xs).length) := by
  have width := CompactFields.width 8 xs.length
  rw [sequence,List.length_append,width] at fit
  have count := CompactFields.count_le xs
  have small : xs.length < 256^8 := by omega
  have stored : (sequence xs).take 8 = writeLE 8 xs.length := by
    rw [sequence]
    exact width ▸ List.take_left (l₁:=writeLE 8 xs.length) (l₂:=pack xs)
  have drop : (sequence xs).drop 8 = pack xs := by
    rw [sequence]
    exact width ▸ List.drop_left (l₁:=writeLE 8 xs.length) (l₂:=pack xs)
  simp only [prepare,stored,CompactFields.fixed_iff.mpr ⟨small,rfl⟩,bind,Option.bind_some]
  rw [drop,yes count,filled fit,sequence,List.length_append,width]

def before (xs : List Bytes) (i : Nat) (b : Bytes) : Bytes :=
  pack (xs.take i) ++ digits 10 b.length

def area (off : Nat) (xs : List Bytes) (i : Nat) (b : Bytes) : Span :=
  let start := off + (before xs i b).length
  ⟨start,start+b.length⟩

theorem spanIndex {xs : List Bytes} {i : Nat} {b : Bytes}
    (row : xs[i]? = some b) (off : Nat) :
    (spans off xs)[i]? = some (area off xs i b) := by
  induction xs generalizing off i with
  | nil => simp at row
  | cons x xs ih =>
    cases i with
    | zero =>
      rw [List.getElem?_cons_zero] at row
      cases row
      simp [spans,area,before,pack]
    | succ i =>
      rw [List.getElem?_cons_succ] at row
      rw [spans]
      rw [List.getElem?_cons_succ,ih row]
      simp only [area,before,List.take_succ_cons,pack,List.flatMap_cons,List.length_append,
        Nat.add_assoc]

theorem splitPack {xs : List Bytes} {i : Nat} {b : Bytes} (row : xs[i]? = some b) :
    pack xs = before xs i b ++ (b ++ pack (xs.drop (i+1))) := by
  obtain ⟨h,eq⟩ := List.getElem?_eq_some_iff.mp row
  have same := congrArg pack (List.take_append_drop i xs).symm
  rw [List.drop_eq_getElem_cons h,eq] at same
  unfold pack at same
  rw [List.flatMap_append,List.flatMap_cons] at same
  refine same.trans ?_
  simp only [before,pack,wrap,List.append_assoc]

private theorem slice (a b t : Bytes) :
    Span.get ⟨a.length,a.length+b.length⟩ (a ++ (b ++ t)) = some b := by
  simp [Span.get]

theorem sourceSpan {xs : List Bytes} {i : Nat} {b : Bytes}
    (row : xs[i]? = some b) :
    (area 8 xs i b).get (sequence xs) = some b := by
  rw [sequence,splitPack row,← List.append_assoc]
  have eq : 8 + (before xs i b).length = (writeLE 8 xs.length ++ before xs i b).length :=
    by rw [List.length_append,CompactFields.width]
  rw [area]
  rw [eq]
  exact slice _ _ _

/-- The same slice as seen from the beginning of the six-field payload. -/
def arrayBase (r : Record) (slot : Nat) (xs : List Bytes) : Nat :=
  (before (parts r) slot (sequence xs)).length

theorem originalSpan {r : Record} {slot i : Nat} {xs : List Bytes} {b : Bytes}
    (column : (parts r)[slot]? = some (sequence xs)) (row : xs[i]? = some b) :
    ((area 8 xs i b).shift (arrayBase r slot xs)).get (payload r) = some b := by
  let outer := before (parts r) slot (sequence xs)
  let inner := before xs i b
  let rest := pack ((parts r).drop (slot+1))
  have eq : payload r = (outer ++ writeLE 8 xs.length ++ inner) ++
      (b ++ (pack (xs.drop (i+1)) ++ rest)) := by
    rw [payload,splitPack column]
    change outer ++ (sequence xs ++ rest) = _
    rw [sequence,splitPack row]
    simp only [inner,List.append_assoc]
  rw [eq]
  have pos : arrayBase r slot xs + (8+(before xs i b).length) =
      (outer ++ writeLE 8 xs.length ++ inner).length := by
    simp only [List.length_append,CompactFields.width,arrayBase,outer,inner,Nat.add_assoc]
  simp only [Span.shift,area,← Nat.add_assoc] at *
  rw [pos]
  exact slice _ _ _

/-- An addressable span in both the borrowed array and the original
payload. This records both count and exact consumed length. -/
def Selected (raw : Bytes) (r : Record) (slot : Nat) (xs : List Bytes)
    (i : Nat) (b : Bytes) : Prop :=
  ∃ table : List Span, prepare (sequence xs) = some (table,(sequence xs).length) ∧
    table.length = xs.length ∧ table[i]? = some (area 8 xs i b) ∧
    (area 8 xs i b).get (sequence xs) = some b ∧
    ((area 8 xs i b).shift (arrayBase r slot xs)).get raw = some b

theorem spanCount (xs : List Bytes) (off : Nat) : (spans off xs).length = xs.length := by
  induction xs generalizing off with
  | nil => rfl
  | cons b bs ih => simp only [spans,List.length_cons,ih]

theorem selected {raw r slot xs i b}
    (ok : read raw = some r) (column : (parts r)[slot]? = some (sequence xs))
    (row : xs[i]? = some b) : Selected raw r slot xs i b := by
  obtain ⟨valid,rfl⟩ := exact.mp ok
  have fit := listFit (xs:=parts r) valid.1 _ (List.mem_of_getElem? column)
  exact ⟨spans 8 xs,prepared fit,spanCount _ _,spanIndex row _,sourceSpan row,
    originalSpan column row⟩

theorem entrySpan {raw r i e} (ok : read raw = some r) (row : r.entries[i]? = some e) :
    Selected raw r 3 (r.entries.map entryBody) i (entryBody e) :=
  selected ok rfl (by rw [List.getElem?_map,row];rfl)

theorem leafSpan {raw r i l} (ok : read raw = some r) (row : r.leaves[i]? = some l) :
    Selected raw r 4 (r.leaves.map leafBody) i (leafBody l) :=
  selected ok rfl (by rw [List.getElem?_map,row];rfl)

theorem tapeSpan {raw r i b} (ok : read raw = some r) (row : r.tapes[i]? = some b) :
    Selected raw r 5 r.tapes i b := selected ok rfl row

theorem entryMarked {raw r e} {i : Nat} (ok : read raw = some r) (row : r.entries[i]? = some e) :
    entryOK e = true :=
  List.all_eq_true.mp (exact.mp ok).1.2.2.2.1 _ (List.mem_of_getElem? row)

theorem leafMarked {raw r l} {i : Nat} (ok : read raw = some r) (row : r.leaves[i]? = some l) :
    leafOK l = true :=
  List.all_eq_true.mp (exact.mp ok).1.2.2.2.2 _ (List.mem_of_getElem? row)

/-- NativeFastpqSourceV1 is the schema of both SourceRecord and SourceRef.
The alignment of the two Rust types is the same. The 40-byte header needs
no padding on the 64-bit target. -/
def schema : Bytes := [210,17,30,174,169,164,99,119,117,4,113,237,12,102,104,192]

def frame (r : Record) := StatementBinding.frame schema (payload r)

theorem frameBody (r : Record) : (frame r).drop 40 = payload r :=
  EffectContext.inner (s:=schema) (by decide) _

theorem frameLength (r : Record) : (frame r).length = 40 + (payload r).length := by
  rw [frame,StatementBinding.frame,List.length_append]
  have h : (StatementBinding.header schema (payload r)).length = 40 := by
    simp only [StatementBinding.header,List.length_append,TransferWire.written]
    rfl
  rw [h]

/-- This is the accepted byte language, independent of which checked
header read, CRC comparison, or nested field first reports an error. -/
def unframe (raw : Bytes) : Option Record := do
  let r ← read (raw.drop 40)
  if raw = frame r then some r else none

theorem frame_iff {raw r} :
    unframe raw = some r ↔ Valid r ∧ raw = frame r := by
  constructor
  · intro ok
    obtain ⟨x,body,next⟩ := Option.bind_eq_some_iff.mp ok
    split at next
    · cases next; exact ⟨(exact.mp body).1,by assumption⟩
    · contradiction
  · rintro ⟨valid,rfl⟩
    simp only [unframe,frameBody,roundtrip valid,bind,Option.bind_some,↓reduceIte]

theorem frameRead {r} (ok : Valid r) : unframe (frame r) = some r :=
  frame_iff.mpr ⟨ok,rfl⟩

theorem inner {raw r} (ok : unframe raw = some r) : read (raw.drop 40) = some r :=
  (frame_iff.mp ok).2.symm ▸ (by rw [frameBody];exact roundtrip (frame_iff.mp ok).1 :
    read ((frame r).drop 40) = some r)

def boundedFrame (raw : Bytes) (maxEntries maxStatements : Nat) : Option Record := do
  let r ← unframe raw
  if Within r maxEntries maxStatements then some r else none

theorem boundedFrame_iff {raw r e s} :
    boundedFrame raw e s = some r ↔ Valid r ∧ raw = frame r ∧ Within r e s := by
  constructor
  · intro ok
    obtain ⟨x,parsed,next⟩ := Option.bind_eq_some_iff.mp ok
    split at next
    · cases next; exact ⟨(frame_iff.mp parsed).1,(frame_iff.mp parsed).2,by assumption⟩
    · contradiction
  · rintro ⟨valid,rfl,within⟩
    simp only [boundedFrame,frameRead valid,bind,Option.bind_some,within,↓reduceIte]

theorem boundedInner {raw r e s} (ok : boundedFrame raw e s = some r) :
    bounded (raw.drop 40) e s = some r := by
  obtain ⟨valid,rfl,within⟩ := boundedFrame_iff.mp ok
  exact bounded_iff.mpr ⟨valid,frameBody _,within⟩

/-- Translate a retained element's byte range to the whole framed file. -/
theorem frameSpan {raw r} (ok : unframe raw = some r) (span : Span) :
    (span.shift 40).get raw = span.get (raw.drop 40) := by
  obtain ⟨_,rfl⟩ := frame_iff.mp ok
  simp only [Span.get,Span.shift,List.length_drop,List.drop_drop,frameLength]
  have bound : 40 + span.stop ≤ 40 + (payload r).length ↔
      span.stop ≤ 40 + (payload r).length - 40 := by omega
  simp only [Nat.add_le_add_iff_left,bound,Nat.add_sub_add_left,Nat.add_sub_cancel_left]

#print axioms entryBare
#print axioms leafBare
#print axioms widths
#print axioms sourceRead
#print axioms entryRead
#print axioms entryRecover
#print axioms takeSource_eq
#print axioms leafRecover
#print axioms completeBare
#print axioms manifestRecover
#print axioms manifestCheck
#print axioms listFit
#print axioms arrayRead
#print axioms recover
#print axioms exact
#print axioms roundtrip
#print axioms unique
#print axioms bounded_iff
#print axioms yes
#print axioms filled
#print axioms prepared
#print axioms spanIndex
#print axioms splitPack
#print axioms slice
#print axioms sourceSpan
#print axioms originalSpan
#print axioms spanCount
#print axioms selected
#print axioms entrySpan
#print axioms leafSpan
#print axioms tapeSpan
#print axioms entryMarked
#print axioms leafMarked
#print axioms frameBody
#print axioms frameLength
#print axioms frame_iff
#print axioms frameRead
#print axioms inner
#print axioms boundedFrame_iff
#print axioms boundedInner
#print axioms frameSpan

end Fastpq.Security.DeployArchiveWire
