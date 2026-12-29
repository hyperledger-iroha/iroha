import FastpqManifestTree

/-! Serial ordinary source manifests. The canonical Norito encoders correspond
to iroha_data_model/src/fastpq/source_statement.rs. Nominal frames include
the schema, body length, CRC64 and layout byte. The nested LaneId and
DataSpaceId wrappers each have their own compact field length. -/
namespace Fastpq.Security.ManifestCodec
open SourceAdmission (Hash Source Entry Kind Route Leaf)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
open StatementBinding (frame header field word wide split_field)
open PaymentDigest (payment)
open ManifestTree (tag)
set_option maxHeartbeats 900000
set_option maxRecDepth 8192

def entrySchema : Bytes := [84,9,123,188,224,69,201,104,168,187,130,65,205,58,105,239]
def leafSchema : Bytes := [249,38,177,161,140,225,205,186,38,244,214,189,105,67,86,127]
def manifestSchema : Bytes := [140,132,188,9,205,178,75,217,114,245,93,74,35,73,214,241]

def source (s : Source) := field (field s.network.toList ++ wide s.height.toNat)
def kind : Kind → Nat
  | .executionCall => 0
  | .protocolPurpose => 1

def route : Route → Bytes
  | none => writeLE 4 0
  | some (lane,incarnation) =>
    writeLE 4 1 ++ field (field (word lane.toNat) ++ field incarnation.toList)

def fields (e : Entry) := field e.hash.toList ++ word (kind e.kind) ++
  field (route e.route) ++ field (wide e.dataSpace.toNat)
def entry (e : Entry) := frame entrySchema (fields e)

def leaf (l : Leaf) := frame leafSchema
  (source l.source ++ word l.index.toNat ++ word l.entryIndex.toNat ++ word l.count.toNat ++
    fields l.entry ++ field l.digest.toList ++ wide l.slot.toNat ++
    field l.permissionRoot.toList ++ field l.txSetHash.toList)

def complete (s : Source) (n : UInt32) (digest : Hash) (k : UInt32) (root : Hash) :=
  frame manifestSchema (source s ++ word n.toNat ++ field digest.toList ++
    word 0 ++ word k.toNat ++ field root.toList)

private theorem written (n x : Nat) : (writeLE n x).length = n := by
  induction n generalizing x <;> simp [writeLE, *]

private theorem lengths (x : Bytes) (h : x.length < 128) : (field x).length = 1 + x.length := by
  rw [field,List.length_append,NoritoProof.digits]
  simp only [h,↓reduceIte,List.length_singleton]

private theorem size {n : Nat} (x : Bytes) (len : x.length = n) (h : n < 128) :
    (field x).length = 1+n := by rw [lengths x (by omega),len]

private theorem hash_size (x : Hash) : (field x.toList).length = 33 :=
  size (n := 32) _ (by simp) (by decide)
private theorem word_size (x : Nat) : (word x).length = 5 := size _ (written 4 x) (by decide)
private theorem wide_size (x : Nat) : (wide x).length = 9 := size _ (written 8 x) (by decide)
private theorem framed (schema b : Bytes) (len : schema.length = 16) :
    (frame schema b).length = 40+b.length := by
  simp only [frame,header,List.length_append,written,len];rfl

theorem entry_fields (e : Entry) :
    (fields e).length = if e.route.isSome then 93 else 53 := by
  have data := size _ (wide_size e.dataSpace.toNat) (by decide)
  rw [fields,List.length_append,List.length_append,List.length_append,hash_size,word_size,data]
  cases e.route with
  | none => rfl
  | some p =>
    obtain ⟨i,h⟩ := p
    have lane := size _ (word_size i.toNat) (by decide)
    have body := size (field (word i.toNat) ++ field h.toList)
      (n := 39) (by rw [List.length_append,lane,hash_size]) (by decide)
    rw [size (route (some (i,h))) (n := 44)
      (by rw [route,List.length_append,body,written]) (by decide)]
    rfl

theorem entry_length (e : Entry) :
    (entry e).length = if e.route.isSome then 133 else 93 := by
  rw [entry,framed _ _ (by rfl),entry_fields]; split <;> rfl

theorem source_size (s : Source) : (source s).length = 43 :=
  size (n := 42) _ (by rw [List.length_append,hash_size,wide_size]) (by decide)

theorem leaf_length (l : Leaf) :
    (leaf l).length = if l.entry.route.isSome then 299 else 259 := by
  rw [leaf,framed _ _ (by rfl)]
  simp only [List.length_append,source_size,hash_size,wide_size,word_size,entry_fields]
  split <;> rfl

theorem complete_length (s n digest k root) : (complete s n digest k root).length = 164 := by
  rw [complete,framed _ _ (by rfl)]
  simp only [List.length_append,source_size,hash_size,word_size]

theorem scratch (e : Entry) (l : Leaf) :
    (entry e).length ≤ 2048 ∧ (leaf l).length ≤ 2048 := by
  rw [entry_length,leaf_length];split <;> split <;> decide

def chunks (es : List Entry) : List Bytes :=
  tag "iroha:fastpq:source-execution-entries:v1" :: writeLE 4 es.length ::
  es.flatMap (fun e => [writeLE 4 (entry e).length,entry e])

def inventory (es : List Entry) := HashWriter.newFromChunks payment (chunks es)
def digest (l : Leaf) := HashWriter.new payment (leaf l)
def emptyRoot := HashWriter.new payment (tag "iroha:fastpq:ordinary-source-statements:empty:v1")
def tree (ls : List Leaf) := ManifestTree.root (ls.map digest)

def codec : SourceManifest.Codec where
  inventory es := if es.length < 2^32 then some (inventory es) else none
  tree := tree
  emptyRoot := emptyRoot
  encodeComplete s n h k r := some (complete s n h k r)

theorem streamed (es : List Entry) :
    inventory es = HashWriter.new payment
      (tag "iroha:fastpq:source-execution-entries:v1" ++ writeLE 4 es.length ++
        es.flatMap (fun e => writeLE 4 (entry e).length ++ entry e)) := by
  rw [inventory,HashWriter.marked,chunks,List.flatten_cons,List.flatten_cons,List.append_assoc]
  have frames : (es.flatMap (fun e => [writeLE 4 (entry e).length,entry e])).flatten =
      es.flatMap (fun e => writeLE 4 (entry e).length ++ entry e) := by
    induction es with
    | nil => rfl
    | cons e es ih => simp only [List.flatMap_cons,List.flatten_append,ih,List.flatten_cons,
        List.flatten_nil,List.append_nil]
  rw [frames]

theorem count_bound (es : List Entry) (fit : es.length < 2^32) :
    (chunks es).flatten.length < 2^64 := by
  have bound : (es.flatMap (fun e => [writeLE 4 (entry e).length,entry e])).flatten.length ≤
      137 * es.length := by
    clear fit
    induction es with
    | nil => exact Nat.le_refl 0
    | cons e es ih =>
      simp only [List.flatMap_cons,List.flatten_append,List.flatten_cons,List.flatten_nil,
        List.length_append,List.length_nil,written,List.length_cons]
      have len := entry_length e
      split at len <;> omega
  rw [chunks,List.flatten_cons,List.flatten_cons,List.length_append,List.length_append,written]
  have n : (tag "iroha:fastpq:source-execution-entries:v1").length = 41 := by decide
  omega

def Valid (s : Source) (es : List Entry) (ls : List Leaf) :=
  s.height ≠ 0 ∧ es.length < 2^32 ∧ ls.length ≤ es.length ∧
    SourceManifest.scan s es 0 0 ls = true

theorem exact_frame {s es ls bytes} (ok : SourceManifest.build codec s es ls = some bytes) :
    Valid s es ls ∧ ∃ r, SourceManifest.root codec ls = some r ∧
      bytes = complete s es.length.toUInt32 (inventory es) ls.length.toUInt32 r := by
  obtain ⟨height,count,fit,scan,i,r,hash,root,write⟩ := (SourceManifest.build_iff ..).mp ok
  have eq : inventory es = i := by
    change (if es.length < 2^32 then some (inventory es) else none) = some i at hash
    simp only [count,↓reduceIte,Option.some.injEq] at hash
    exact hash
  subst i
  exact ⟨⟨height,count,fit,scan⟩,r,root,(Option.some.inj write).symm⟩

theorem nonempty {ls : List Leaf} (ne : ls ≠ []) (fit : ls.length < 2^32) :
    ∃ t, ManifestTree.inputs t = ls.map digest ∧
      SourceManifest.root codec ls = some (ManifestTree.value t) := by
  obtain ⟨t,order,h⟩ := ManifestTree.ordered (ls.map digest)
    (by rw [List.length_map];omega) (by simpa using ne)
  have no : ls.isEmpty = false := by cases ls <;> simp_all
  rw [SourceManifest.root,no]
  exact ⟨t,order,h⟩

theorem accepted (s es ls) :
    (∃ bs, SourceManifest.build codec s es ls = some bs) ↔ Valid s es ls := by
  constructor
  · rintro ⟨_,ok⟩; exact (exact_frame ok).1
  · rintro ⟨h,n,k,scan⟩
    have root : ∃ r, SourceManifest.root codec ls = some r := by
      by_cases ne : ls = []
      · subst ls; exact ⟨emptyRoot,rfl⟩
      · obtain ⟨t,_,val⟩ := nonempty ne (by omega)
        exact ⟨_,val⟩
    obtain ⟨r,v⟩ := root
    exact ⟨_,(SourceManifest.build_iff ..).mpr
      ⟨h,n,k,scan,inventory es,r,by simp only [codec,n,↓reduceIte],v,rfl⟩⟩

end Fastpq.Security.ManifestCodec
