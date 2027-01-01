import FastpqDeployOrdered
import Fastpq.Security.CompactFields

/-! Check a proposed wire against the canonical serializer, with an optional
parallel suffix comparison. Input chunks stand for successful serializer
calls. The header (including its checksum), signatures and trailing fields
come from the same typed block as the transaction bodies.

TODO: instantiate the typed writers, charge accounting and allocation
results from the native Norito encoders and scoped worker. -/

-- Rust: crates/norito/src/lib.rs::pub fn verify_exact_canonical_frame<T>(
-- Rust: crates/iroha_data_model/src/block/prepared_signatures/payload_comparison.rs::impl<'a> Entries<'a> {
-- Rust: crates/iroha_data_model/src/block/mod.rs::fn compared_proposal_payload<'a>(
namespace Fastpq.Security.DeployFrame
open NoritoProof (Bytes lengthReader length_roundtrip)
open CompactFields (wrap pack sequence)
open DecoderRefinement (writeLE)
set_option maxRecDepth 8192
set_option maxHeartbeats 300000

/-- The comparison sink rejects a short destination, mismatches and
trailing data, including when the writer issues zero-length writes. -/
def matchesAll : List Bytes → Bytes → Bool
  | [], rest => rest.isEmpty
  | b :: more, rest =>
    if rest.take b.length = b then matchesAll more (rest.drop b.length) else false

theorem allBytes (writes : List Bytes) (wire : Bytes) :
    matchesAll writes wire = true ↔ wire = writes.flatten := by
  induction writes generalizing wire with
  | nil => simp [matchesAll]
  | cons b more ih =>
    rw [matchesAll,List.flatten_cons]
    constructor
    · split
      · next h =>
        intro ok
        exact (List.take_append_drop b.length wire).symm.trans
          (congr (congrArg List.append h) ((ih _).mp ok))
      · intro h; cases h
    · rintro rfl
      simp only [List.take_left,List.drop_left,↓reduceIte]
      exact (ih _).mpr rfl

/-- The split point and proposed suffix can be arbitrary. Only the
worker's exact comparison authorizes reusing the borrowed bytes. -/
structure Split where
  scheduled : Bool
  supplied : Bytes
  registryBefore : Bool
  registryAfter : Bool
  joined : Bool
  registryHere : Bool
  charged : Bool

def suffix (s : Split) (last : List Bytes) : Bytes :=
  if s.registryBefore && matchesAll (last.map wrap) s.supplied &&
      s.registryAfter && s.joined && s.registryHere && s.charged
  then s.supplied else pack last

theorem suffixExact (s : Split) (last : List Bytes) : suffix s last = pack last := by
  unfold suffix
  split
  · next h =>
    simp only [Bool.and_eq_true] at h
    simpa only [pack,List.flatMap_def] using (allBytes _ _).mp h.1.1.1.1.2
  · rfl

def entries (s : Split) (xs : List Bytes) :=
  if s.scheduled then
    let cut := xs.length / 2
    writeLE 8 xs.length ++ (pack (xs.take cut) ++ suffix s (xs.drop cut))
  else sequence xs

theorem serialized (s : Split) (xs : List Bytes) : entries s xs = sequence xs := by
  unfold entries
  split
  · simp only [suffixExact,sequence,pack,← List.flatMap_append,List.take_append_drop]
  · rfl

structure Parts where
  header : Bytes
  signatures : Bytes
  blockHeader : Bytes
  tail : Bytes
  result : Bytes
  certificate : Bytes

def body (p : Parts) (xs : List Bytes) :=
  wrap p.blockHeader ++ (wrap (sequence xs) ++ p.tail)

def writes (p : Parts) (s : Split) (xs : List Bytes) : List Bytes :=
  [p.header,wrap p.signatures,
    wrap (wrap p.blockHeader ++ (wrap (entries s xs) ++ p.tail)),
    wrap p.result,wrap p.certificate]

def frame (p : Parts) (xs : List Bytes) :=
  p.header ++ (wrap p.signatures ++ (wrap (body p xs) ++ (wrap p.result ++ wrap p.certificate)))

theorem streamed (p : Parts) (s : Split) (xs : List Bytes) (wire : Bytes) :
    matchesAll (writes p s xs) wire = true ↔ wire = frame p xs := by
  rw [allBytes]
  simp only [writes,serialized,List.flatten_cons,List.flatten_nil,List.append_nil,frame,body]

def field (raw : Bytes) : Option (Bytes × Bytes) := do
  let (k,rest) ← lengthReader 10 raw
  if k < 2^64 ∧ k ≤ rest.length then some (rest.take k, rest.drop k) else none

theorem first (x tail : Bytes) (fit : x.length < 2^64) :
    field (wrap x ++ tail) = some (x,tail) := by
  rw [field,wrap,List.append_assoc,length_roundtrip _ _ (by decide) (by omega)]
  simp only [bind,Option.bind_some,fit,List.length_append,Nat.le_add_right,and_self,
    ↓reduceIte,List.take_left,List.drop_left]

def compare (p : Parts) (s : Split) (xs : List Bytes) : Bytes → Option Bytes
  | [] => none
  | v :: raw => do
    if v = 1 ∧ p.header.length = 40 ∧ raw.length < 2^64 ∧
        matchesAll (writes p s xs) raw then
      let (_,tail) ← field (raw.drop 40)
      let (payload,_) ← field tail
      some payload
    else none

theorem readBack (p : Parts) (xs : List Bytes) (hdr : p.header.length = 40)
    (fit : (frame p xs).length < 2^64) :
    (do
      let (_,tail) ← field ((frame p xs).drop 40)
      let (payload,_) ← field tail
      some payload) = some (body p xs) := by
  simp only [frame,wrap,List.length_append] at fit
  rw [frame,← hdr,List.drop_left,first _ _ (by omega)]
  simp only [bind,Option.bind_some,first (body p xs) _ (by omega)]

theorem compared {p : Parts} {s : Split} {xs : List Bytes} {wire raw : Bytes} :
    compare p s xs wire = some raw ↔ wire = 1 :: frame p xs ∧
      p.header.length = 40 ∧ (frame p xs).length < 2^64 ∧ raw = body p xs := by
  cases wire with
  | nil => simp [compare]
  | cons v b =>
    rw [compare]
    simp only [streamed,List.cons.injEq]
    constructor
    · split
      · next h =>
        obtain ⟨rfl,hdr,fit,rfl⟩ := h
        rw [readBack p xs hdr fit]
        exact fun eq => ⟨⟨rfl,rfl⟩,hdr,fit,(Option.some.inj eq).symm⟩
      · intro eq; cases eq
    · rintro ⟨⟨rfl,rfl⟩,hdr,fit,rfl⟩
      simp only [hdr,fit,and_self,↓reduceIte]
      exact readBack p xs hdr fit

#print axioms allBytes
#print axioms suffixExact
#print axioms serialized
#print axioms streamed
#print axioms first
#print axioms readBack
#print axioms compared
end Fastpq.Security.DeployFrame
