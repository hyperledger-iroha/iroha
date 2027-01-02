import Fastpq.Security.NoritoProofCodec
import Fastpq.SmtFixedRows
import Sumeragi.NoritoChecksum

/-! The sealed transfer relation commits to the two public updates, both
roots and the optional caller bytes. Its outer identity and complete bare
statement are fields in a framed StatementContext. The framed PrefixFrame
includes the frozen profile descriptor supplied by the transcript owner.
The natural-number label names its exact bytes before sponge absorption. -/

-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::struct BoundUpdate {
-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::struct BoundStatement {
-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::fn digest_bytes(
-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::fn bound_statement(
-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::fn new(statement: &PublicStatement,
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::struct StatementContext {
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn encode_statement_context(
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_ARITIES:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_LENGTHS:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_DEGREES:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const LDE_ROOT:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const COSET_OFFSET:
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::const EXTENSION_NONRESIDUE:
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn check_envelope(
-- Rust: crates/fastpq_prover/src/backend/compact_sha3.rs::const MAX_CONTEXT_BYTES:
-- Rust: crates/fastpq_isi/src/params.rs::const FASTPQ_FINAL_V1:
-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::const LAYOUT_ID:
-- Rust: crates/fastpq_prover/src/backend/compact_sha3.rs::struct PrefixFrame {
-- Rust: crates/fastpq_prover/src/backend/compact_sha3.rs::fn new(bytes: &[u8])
-- Rust: crates/fastpq_prover/src/backend/compact_sha3.rs::fn with_prefix(prefix: &PrefixFrame)
-- Rust: crates/fastpq_prover/src/backend/transcript_profile.rs::const CONSTRUCTION:
-- Rust: crates/fastpq_prover/src/backend/transcript_profile.rs::const FRAMING_VERSION:
-- Rust: crates/fastpq_isi/src/params.rs::const FASTPQ_CATALOG_V1:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const QUERY_CANDIDATES:
-- Rust: crates/norito/src/core.rs::fn write_byte_slice(
-- Rust: crates/norito/src/core.rs::fn write_entry_count(
-- Rust: crates/norito/src/core.rs::fn write_sequence_slice<
-- Rust: crates/norito/src/core.rs::macro_rules! impl_le_scalar {
-- Rust: crates/norito/src/core.rs::macro_rules! scalar_slice_writer {
-- Rust: crates/norito/src/core/scalar_sequence.rs::fn encode<
-- Rust: crates/norito/src/core/scalar_sequence.rs::fn write_blocks<
-- Rust: crates/norito_derive/src/lib.rs::fn u8_array_len(
-- Rust: crates/norito_derive/src/lib.rs::fn framed_field_len_add(
-- Rust: crates/norito_derive/src/lib.rs::fn serialize_framed_field(
-- Rust: crates/norito/src/core.rs::impl SequenceShape {
-- Rust: crates/norito/src/core.rs::impl<T: SerializePayload> SerializePayload for Option<T> {
-- Rust: crates/norito/src/core.rs::impl<T: SerializePayload, const N: usize> SerializePayload for [T; N] {
-- Rust: crates/norito/src/core.rs::impl<T: SerializePayload> SerializePayload for Vec<T> {
-- Rust: crates/norito/src/core.rs::macro_rules! impl_text_payload {
-- Rust: crates/norito/src/core.rs::fn schema_hash_with_domain(
-- Rust: crates/norito/src/core.rs::struct Header {

namespace Fastpq.Security.StatementBinding
open SmtFixedRows DecoderRefinement
open NoritoProof (Bytes digits lengthReader length_roundtrip)
noncomputable section

private theorem written (n x : Nat) : (writeLE n x).length = n := by
  induction n generalizing x <;> simp [writeLE, *]

private theorem enough (n : Nat) : n < 128^(n+1) := by
  induction n with
  | zero => decide
  | succ n ih => rw [Nat.pow_succ]; omega

private theorem extend {n k j : Nat} (lt : n < 128^k) (pos : 0 < k) (more : k ≤ j) :
    digits k n = digits j n := by
  induction k generalizing n j with
  | zero => omega
  | succ k ih =>
    cases j with
    | zero => omega
    | succ j =>
      rw [digits,digits]
      split
      · rfl
      · rw [Nat.pow_succ] at lt
        have h : 0 < k := by
          cases k with
          | zero => simp at lt; omega
          | succ => omega
        rw [ih (n := n/128) (j := j) (by omega) h (by omega)]

/-- Compact length of the payload followed by the entire payload. The fuel
is a mathematical upper bound, including inputs beyond the policy limit. -/
def field (x : Bytes) := digits (x.length+1) x.length ++ x

private theorem parseField (x r : Bytes) (k : Nat) (h : x.length+1 ≤ k) :
    lengthReader k (field x ++ r) = some (x.length,x ++ r) := by
  rw [field,List.append_assoc,extend (enough x.length) (by omega) h]
  exact length_roundtrip _ _ (by omega)
    (Nat.lt_of_lt_of_le (enough _) (Nat.pow_le_pow_right (by decide) h)) _

private theorem cut {x r y s : Bytes} (size : x.length = y.length) (h : x ++ r = y ++ s) :
    x = y ∧ r = s := by
  have a := congrArg (List.take x.length) h
  have b := congrArg (List.drop x.length) h
  rw [List.take_left,size,List.take_left] at a
  rw [List.drop_left,size,List.drop_left] at b
  exact ⟨a,b⟩

theorem split_field {x r y s : Bytes} (h : field x ++ r = field y ++ s) :
    x = y ∧ r = s := by
  have a := congrArg (lengthReader (x.length+y.length+1)) h
  rw [parseField _ _ _ (by omega),parseField _ _ _ (by omega),
    Option.some.injEq,Prod.mk.injEq] at a
  exact cut a.1 a.2

private theorem single {x y : Bytes} (h : field x = field y) : x = y :=
  (split_field (r := []) (s := []) (by rw [h])).1

def vector (x : Bytes) := writeLE 8 x.length ++ x

private theorem vector_eq {x y : Bytes} (h : vector x = vector y) : x = y :=
  (cut (x := writeLE 8 x.length) (y := writeLE 8 y.length) (by rw [written,written]) h).2

private theorem le32 {x y : UInt32} (h : writeLE 4 x.toNat = writeLE 4 y.toNat) : x = y := by
  let c := NoritoProof.Codec.number 4
  have ok (t : UInt32) : c.valid t.toNat = true :=
    decide_eq_true (show t.toNat < 256^4 from t.toNat_lt)
  have same : c.finish (c.put x.toNat) = c.finish (c.put y.toNat) := by rw [show c.put x.toNat = c.put y.toNat from h]
  rw [c.complete _ (ok _), c.complete _ (ok _), Option.some.injEq] at same
  exact UInt32.toNat_inj.mp same

def limbs (xs : List UInt32) : Bytes := xs.flatMap fun x => writeLE 4 x.toNat

private theorem limb_at (xs : List UInt32) (i : Nat) :
    (limbs xs)[i]? = (xs[i/4]?).bind fun t => (writeLE 4 t.toNat)[i%4]? := by
  induction xs generalizing i with
  | nil => rfl
  | cons x xs ih =>
    change (writeLE 4 x.toNat ++ limbs xs)[i]? = _
    by_cases bound : i < 4
    · rw [List.getElem?_append_left (by rw [written]; omega), Nat.mod_eq_of_lt bound,
        Nat.div_eq_of_lt bound]
      rfl
    · rw [List.getElem?_append_right (by rw [written]; omega),written,ih,
        show i/4 = (i-4)/4 + 1 by omega,List.getElem?_cons_succ,
        show (i-4)%4 = i%4 by omega]

/-- The array constructor's subscript and byte offset for each of its
32 output bytes. All eight limbs are read in little-endian order. -/
theorem digest_bytes (d : Digest) (i : Fin 32) :
    (limbs (List.ofFn d))[i.val]? =
      (writeLE 4 (d ⟨i.val/4,by omega⟩).toNat)[i.val%4]? := by
  rw [limb_at,List.getElem?_ofFn,dif_pos (by omega)]
  rfl

private theorem limbs_eq {xs ys : List UInt32} (h : limbs xs = limbs ys) : xs = ys := by
  induction xs generalizing ys with
  | nil => cases ys <;> simp [limbs,writeLE] at *
  | cons x xs ih =>
    cases ys with
    | nil => simp [limbs,writeLE] at h
    | cons y ys =>
      change writeLE 4 x.toNat ++ limbs xs = writeLE 4 y.toNat ++ limbs ys at h
      obtain ⟨a,b⟩ := cut (by rw [written,written]) h
      rw [le32 a, ih b]

/-- The Norito derive emits one compact field length for a literal
[u8; 32] member and writes its bytes directly. Both update and geometry
arrays omit the count. The batched geometry writer still frames each
four-byte little-endian word individually. -/
def digest (d : Digest) := limbs (List.ofFn d)

private theorem ofFn_eq {n : Nat} {x y : Fin n → UInt32}
    (h : List.ofFn x = List.ofFn y) : x = y := by
  funext i
  have eq := congrArg (fun l : List UInt32 => l[i.val]?) h
  simpa using eq

theorem digest_eq {x y : Digest} (h : digest x = digest y) : x = y :=
  ofFn_eq (limbs_eq h)

def update (u : Update) : Bytes :=
  field (digest u.oldLeaf) ++ (field (digest u.newLeaf) ++ field (writeLE 4 u.path.toNat))

private theorem update_eq {x y : Update} (h : update x = update y) : x = y := by
  obtain ⟨a,r⟩ := split_field h
  obtain ⟨b,t⟩ := split_field r
  change Update.mk x.oldLeaf x.newLeaf x.path = Update.mk y.oldLeaf y.newLeaf y.path
  rw [digest_eq a,digest_eq b,le32 (single t)]

def optional : Option Bytes → Bytes
  | none => [0]
  | some bs => 1 :: field (vector bs)

theorem optional_eq {x y : Option Bytes} (h : optional x = optional y) : x = y := by
  cases x <;> cases y <;> simp [optional] at h ⊢
  exact vector_eq (single h)

def statement (s : Statement) (caller : Option Bytes) : Bytes :=
  let updates := field (update (s.updates 0)) ++ field (update (s.updates 1))
  field (writeLE 2 1) ++ (field updates ++ (field (digest s.roots.oldRoot) ++
    (field (digest s.roots.newRoot) ++ field (optional caller))))

theorem statement_eq {s t : Statement} {a b : Option Bytes} (h : statement s a = statement t b) :
    s = t ∧ a = b := by
  obtain ⟨u,r⟩ := split_field (split_field h).2
  obtain ⟨i,j⟩ := split_field u
  obtain ⟨old,p⟩ := split_field r
  obtain ⟨new,c⟩ := split_field p
  refine ⟨?_,optional_eq (single c)⟩
  have updates : s.updates = t.updates := by
    funext k
    have : k = 0 ∨ k = 1 := by omega
    rcases this with rfl|rfl
    · exact update_eq i
    · exact update_eq (single j)
  change Statement.mk ⟨s.roots.oldRoot,s.roots.newRoot⟩ s.updates =
    Statement.mk ⟨t.roots.oldRoot,t.roots.newRoot⟩ t.updates
  rw [digest_eq old,digest_eq new,updates]

/-- The two 16-byte Norito frame identities are the first sixteen bytes
of SHA-256 on the type-name domain, terminal zero and declared frame name. -/
def contextSchema : Bytes :=
  [30,193,95,109,224,237,208,20,193,178,133,12,10,36,79,173]

def prefixSchema : Bytes :=
  [86,143,237,251,42,146,50,223,213,221,110,115,189,161,40,64]

def header (schema body : Bytes) : Bytes :=
  [78,82,84,48,0,0] ++ schema ++ [0] ++ writeLE 8 body.length ++
    writeLE 8 (Sumeragi.NoritoChecksum.crc64 body).toNat ++ [2]

def frame (schema body : Bytes) := header schema body ++ body

private theorem frame_eq {schema x y : Bytes} (h : frame schema x = frame schema y) :
    x = y := by
  unfold frame at h
  exact (cut (by simp only [header,List.length_append,written]) h).2

private theorem tail {x y z : Bytes} (h : z ++ x = z ++ y) : x = y :=
  (cut rfl h).2

def layout :=
  "fastpq:compact:smt-public-columns:v1:342-to-301:period512:rows65536:public32-35,53-63,276-301:node83:execute408".toUTF8.data.toList

def word (n : Nat) := field (writeLE 4 n)
def wide (n : Nat) := field (writeLE 8 n)
def array (ns : List Nat) := field (ns.flatMap word)

/-- All fields between the outer identity and the complete statement.
The two strings carry a compact byte length inside their field lengths. -/
def geometry : Bytes :=
  field (field layout) ++ word 65536 ++ word 8388608 ++ word 301 ++ word 923 ++
    wide 0xffffffff00000001 ++ wide 7 ++ wide 0x35c4528b4aa62eb8 ++ wide 0xfd0e69f9a98ee946 ++
    array [16,16,8,8,4] ++ array [8388608,524288,32768,4096,512,128] ++
    array [131072,8192,512,64,8,2] ++ word 77 ++ word 87

def context (identity payload : Bytes) :=
  frame contextSchema (field (field identity) ++ (geometry ++ field (vector payload)))

private theorem digits_bound (k n : Nat) : (digits k n).length ≤ k := by
  induction k generalizing n with
  | zero => exact Nat.le_refl _
  | succ k ih =>
    rw [digits]
    split
    · simp
    · rw [List.length_cons]
      exact Nat.succ_le_succ (ih _)

private theorem overhead (x : Bytes) (size : x.length < 128^3) :
    (field x).length ≤ x.length + 3 := by
  have cap := extend (enough x.length) (by omega) (show x.length+1 ≤ x.length+3 by omega)
  have three := extend size (by decide) (show 3 ≤ x.length+3 by omega)
  rw [field,List.length_append,cap,← three]
  have h := digits_bound 3 x.length
  omega

set_option maxRecDepth 8192 in
set_option maxHeartbeats 1500000 in
/-- Once the sealed relation passes the identity and statement ceilings,
the canonical StatementContext fits the framing owner's 256 KiB ceiling. -/
theorem context_bound (i x : Bytes) (hi : i.length ≤ 256) (hx : x.length ≤ 240*1024) :
    0 < (context i x).length ∧ (context i x).length ≤ 256*1024 := by
  have a := overhead i (by omega)
  have b := overhead (field i) (by omega)
  have c : (vector x).length = 8 + x.length := by rw [vector,List.length_append,written]
  have e := overhead (vector x) (by omega)
  have f : geometry.length = 267 := by decide
  have g (bs : Bytes) : (header contextSchema bs).length = 40 := by
    simp only [header,List.length_append,written]
    rfl
  simp only [context,frame,List.length_append,g,f]
  omega

theorem context_eq {i j x y : Bytes} (h : context i x = context j y) :
    i = j ∧ x = y := by
  obtain ⟨e,f⟩ := split_field (frame_eq h)
  exact ⟨single e, vector_eq (single (tail f))⟩

def preamble (profile : Bytes) : Bytes :=
  field (writeLE 2 1) ++ field (vector "iroha-privacy-exact12-v1".toUTF8.data.toList) ++
    field (vector "fips202-atomic-whole-tape-transcript-v1".toUTF8.data.toList) ++
    field (vector profile)

def absorbed (profile ctx : Bytes) :=
  frame prefixSchema (preamble profile ++ field (vector ctx))

theorem absorbed_eq {p x y : Bytes} (h : absorbed p x = absorbed p y) : x = y :=
  vector_eq (single (tail (frame_eq h)))

/-- A bijective-base numeral. A suffix of zero bytes always contributes
to the label, so variable-length prefixes never require a padding rule. -/
def name : Bytes → Nat
  | [] => 0
  | b::bs => b.toNat + 1 + 256 * name bs

theorem name_eq {x y : Bytes} (h : name x = name y) : x = y := by
  induction x generalizing y with
  | nil =>
    cases y with
    | nil => rfl
    | cons => rw [name,name] at h; omega
  | cons b bs ih =>
    cases y with
    | nil => rw [name,name] at h; omega
    | cons c cs =>
      rw [name,name] at h
      have e := b.toNat_lt
      have f := c.toNat_lt
      have same : b = c := UInt8.toNat_inj.mp (by omega)
      rw [same,ih (y := cs) (by omega)]

/-- The identity belongs to the outer relation. The immutable arithmetic
owner supplies the checked public roots and both updates. -/
structure Source where
  identity : Bytes
  fixed : Checked
  caller : Option Bytes

def Source.payload (s : Source) := statement s.fixed.statement s.caller

def Source.encoded (s : Source) := context s.identity s.payload

def label (profile : Bytes) (s : Source) := name (absorbed profile s.encoded)

/-- Before applying either sponge, equality of the absorbed context
labels is equivalent to equality of every sealed public field. -/
theorem label_eq {p : Bytes} {s t : Source} : label p s = label p t ↔ s = t := by
  constructor
  · intro h
    obtain ⟨i,hp⟩ := context_eq (absorbed_eq (name_eq h))
    obtain ⟨st,ca⟩ := statement_eq hp
    have fixed : s.fixed = t.fixed := by
      have eq : ∀ a b : Checked, a.statement = b.statement → a = b := by
        rintro ⟨a,_⟩ ⟨b,_⟩ rfl
        rfl
      exact eq _ _ st
    change Source.mk s.identity s.fixed s.caller = Source.mk t.identity t.fixed t.caller
    rw [i,fixed,ca]
  · rintro rfl
    rfl

end
end Fastpq.Security.StatementBinding
