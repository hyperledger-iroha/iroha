import Fastpq.Security.MirDecision
import Fastpq.Security.NoritoScopeVerifier

/-! Link the normal-return register programs of the codec. We compare
each field with the canonical header for the received body. Length,
padding and CRC are checked against that body. Canonical comparison also
checks the serializer's output. The projection identifies rejections
regardless of which overlapping condition is first reported. -/

-- Rust: crates/norito/src/lib.rs::fn decode_canonical_with_limits<
-- Rust: crates/norito/src/lib.rs::fn checked_canonical_header(
-- Rust: crates/norito/src/lib.rs::fn decode_canonical_with_scopes_into_slot<
-- Rust: crates/norito/src/core.rs::fn verified_payload<
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::impl DecodedProof {

namespace Fastpq.Security.MirTranslation
open Blocks
open NoritoProof (Bytes)
open NoritoScope (Submission Environment)
open ProofArrays (DeepProof)
noncomputable section
set_option maxRecDepth 4096
set_option maxHeartbeats 1600000

def bit (p : Code) (f : Site → Bool) := (start p (fun s _ => f s)) == some true

structure HeaderTests where
  slice : Bool
  magic : Bool
  schema : Bool
  compression : Bool
  length : Bool
  crc : Bool
  flags : Bool

def headerTests (b : Bytes) : HeaderTests :=
  let x := b.take 40
  let y := NoritoProof.header (b.drop 40)
  ⟨decide (40 ≤ b.length),decide (x.take 6 = y.take 6),decide ((x.drop 6).take 16 = (y.drop 6).take 16),
   decide ((x.drop 22).take 1 = (y.drop 22).take 1),
   decide ((x.drop 23).take 8 = (y.drop 23).take 8),
   decide ((x.drop 31).take 8 = (y.drop 31).take 8),decide (x.drop 39 = y.drop 39)⟩

def HeaderTests.valid (h : HeaderTests) :=
  h.slice && h.magic && h.schema && h.compression && h.length && h.crc && h.flags

private theorem chunks (x y : Bytes) (i n : Nat) :
    x.drop i = y.drop i ↔
      (x.drop i).take n = (y.drop i).take n ∧ x.drop (i+n) = y.drop (i+n) := by
  rw [← List.drop_drop,← List.drop_drop]
  constructor
  · intro h; rw [h]; exact ⟨rfl,rfl⟩
  · rintro ⟨l,r⟩
    calc
      x.drop i = (x.drop i).take n ++ (x.drop i).drop n := (List.take_append_drop n _).symm
      _ = y.drop i := by rw [l,r,List.take_append_drop]

theorem header_exact (b : Bytes) :
    (headerTests b).valid = decide (b = NoritoProof.frame (b.drop 40)) := by
  let y := NoritoProof.header (b.drop 40)
  have hw : y.length = 40 := NoritoProof.header_width _
  have eq : b = NoritoProof.frame (b.drop 40) ↔ (b.take 40).drop 0 = y.drop 0 := by
    simp only [List.drop_zero]
    constructor
    · intro h
      calc
        b.take 40 = (y ++ b.drop 40).take 40 := congrArg (List.take 40) h
        _ = y := by rw [← hw,List.take_left]
    · intro h
      exact (List.take_append_drop 40 b).symm.trans (congrArg (· ++ b.drop 40) h)
  rw [chunks _ _ 0 6,chunks _ _ 6 16,chunks _ _ 22 1,chunks _ _ 23 8,chunks _ _ 31 8] at eq
  apply Bool.eq_iff_iff.mpr
  simp only [HeaderTests.valid,headerTests,Bool.and_eq_true,decide_eq_true_eq,and_assoc]
  have wide : b = NoritoProof.frame (b.drop 40) → 40 ≤ b.length := by
    intro h
    calc
      40 ≤ (NoritoProof.frame (b.drop 40)).length := by
        simp only [NoritoProof.frame,List.length_append,NoritoProof.header_width]
        omega
      _ = b.length := congrArg List.length h.symm
  simp only [List.drop_zero] at eq
  exact ⟨fun h => eq.mpr h.2, fun h => ⟨wide h,eq.mp h⟩⟩

/-- The field branch is evaluated for a completed parse. Such a parse
has a populated slot. Both exits from the writer are covered by the
exact comparison theorem. We use canonical zero padding for the DTO. -/
def codec (h : HeaderTests) (budget typed compared : Bool) :=
  -- On the 64-bit target every u64 declared length converts to usize.
  -- Exact zero padding then requires equality with the tail length.
  let head := bit headerCode fun
    | .read => h.slice && h.magic | .compression => h.compression | .flags => h.flags | _ => false
  let crc := bit checksumCode fun
    | .slice => h.slice | .length => true | .padding => h.length | .crc => h.crc | _ => false
  let archive := bit archiveCode fun
    | .verified => crc | .standard => true | .archiveLimit => budget | _ => false
  let plain := bit plainCode fun
    | .compression => h.compression | .schema => h.schema | .archive => archive | _ => false
  let raw := bit payloadCode fun | .plain => plain | _ => false
  let field := bit fieldCode fun | .plain => raw | .typed => typed | _ => false
  let same := bit reencodeCode fun | .finish => compared | _ => false
  let inner := bit scopedCode fun
    | .payload => field | .populated => typed | .reencode => same | _ => false
  let outer := bit scopeCode fun | .inner => inner | _ => false
  let slot := bit slotCode fun | .header => head | .outer => outer | _ => false
  bit canonicalCode fun | .slot => slot | .value => typed | _ => false

private theorem eqBit (b : Bool) : (some b == some true) = b := by cases b <;> rfl

theorem codec_eq (h : HeaderTests) (budget typed compared : Bool) :
    codec h budget typed compared = (h.valid && budget && typed && compared) := by
  simp only [codec,bit,(framing _).1,(framing _).2.1,(framing _).2.2.1,(framing _).2.2.2.1,
    (framing _).2.2.2.2,(scopes _).1,(scopes _).2.1,(scopes _).2.2.1,(scopes _).2.2.2.1,
    (scopes _).2.2.2.2.1,(scopes _).2.2.2.2.2,eqBit,if_true,HeaderTests.valid]
  apply Bool.eq_iff_iff.mpr
  simp only [Bool.and_eq_true]
  grind only

/-- Normalized command for one candidate payload. The count guard
reads the vector length. The later shape check implies that count. -/
def check (e : Environment) (s : Submission) (d : DeepProof) :=
  let permit := decide (s.bytes.length - 40 ≤ e.archive)
  let typed := NoritoScope.nested e.layers s.bytes.length s.policy.allocation
    (NoritoScope.trace e.layout d) && NoritoProof.limits s.policy.proof d
  let same := NoritoScope.compareFrame e.metered s.bytes [NoritoProof.payload.put d]
  let ok := codec (headerTests s.bytes) permit typed same
  bit decodeCode fun
    | .size => decide (s.bytes.length ≤ min s.policy.proof 500084)
    | .canonical => ok
    | .count => d.rows.length == 77
    | .shape => ProofArrays.preflight d
    | _ => false

def decodeFrame (e : Environment) (s : Submission) : Option DeepProof :=
  (NoritoProof.payload.finish (s.bytes.drop 40)).bind fun d =>
    if check e s d then some d else none

theorem decode_frame (e : Environment) (s : Submission) :
    decodeFrame e s = NoritoScope.decode e s := by
  unfold decodeFrame NoritoScope.decode
  dsimp only
  cases h : NoritoProof.payload.finish (s.bytes.drop 40) with
  | none => split <;> first | rfl | split <;> rfl
  | some d =>
    have count (valid : ProofArrays.preflight d = true) : d.rows.length = 77 := by
      simp only [ProofArrays.preflight,Bool.and_eq_true,decide_eq_true_eq] at valid
      have n := valid.1.1.2.2.1
      rw [ProofArrays.positions,List.length_map] at n
      exact n
    simp only [Option.bind_some,check,bit,decode_return,eqBit,codec_eq,header_exact,
      NoritoScope.resources,Bool.and_eq_true,decide_eq_true_eq,beq_iff_eq]
    grind only

end
end Fastpq.Security.MirTranslation
