import Sumeragi.VotePool

/-! The exact signing bytes of a Prepare or Commit vote. Instance, epoch
context, block hash and result commitment are complete 32-byte Rust values.
Injectivity here is a property of serialization before cryptographic signing. -/
namespace Sumeragi.VotePreimage
open VotePool (Kind)

abbrev Hash32 := Vector UInt8 32

@[ext] structure Fields where
  kind : Kind
  instanceId : Hash32
  epoch : UInt64
  epochContext : Hash32
  height : UInt64
  view : UInt64
  blockHash : Hash32
  result : Hash32
  deriving DecidableEq

def signTag := "sumeragi/sig"
def kindByte : Kind → UInt8 | .prepare => 0x02 | .commit => 0x03

private def bigEndian : Nat → Nat → List UInt8
  | 0, _ => []
  | w+1, n => bigEndian w (n / 256) ++ [UInt8.ofNat n]

def be64 (x : UInt64) := bigEndian 8 x.toNat

private theorem width (w n : Nat) : (bigEndian w n).length = w := by
  induction w generalizing n <;> simp [bigEndian, *]

theorem be64_length (x : UInt64) : (be64 x).length = 8 := width _ _

private def readByte (prefixValue : Nat) (b : UInt8) := prefixValue * 256 + b.toNat
def readBE (bytes : List UInt8) := bytes.foldl readByte 0
private theorem readBigEndian {n w : Nat} (fits : n < 256^w) :
    (bigEndian w n).foldl readByte 0 = n := by
  induction w generalizing n with
  | zero => simp at fits; simp [bigEndian,fits]
  | succ w ih =>
    have bound : n / 256 < 256^w := (Nat.div_lt_iff_lt_mul (by decide)).mpr (by simpa [Nat.pow_succ] using fits)
    simp [bigEndian,List.foldl_append,ih bound,readByte]
    omega

theorem readBe64 (x : UInt64) : readBE (be64 x) = x.toNat :=
  readBigEndian (by exact x.toNat_lt)

theorem be64_eq_iff {a b : UInt64} : be64 a = be64 b ↔ a = b := by
  constructor
  · intro bytes
    apply UInt64.toNat_inj.mp
    rw [← readBe64 a,bytes,readBe64]
  · rintro rfl; rfl

private inductive Part where | tag | kind | instanceId | epoch | context | height | view | blockHash | result
private def prefixParts : List Part := [.tag,.kind,.instanceId]
private def epochParts : List Part := [.epoch,.context]
private def voteParts : List Part := [.height,.view,.blockHash,.result]

private def Part.bytes (v : Fields) : Part → List UInt8
  | .tag => signTag.toUTF8.data.toList
  | .kind => [kindByte v.kind]
  | .instanceId => v.instanceId.toList
  | .epoch => be64 v.epoch
  | .context => v.epochContext.toList
  | .height => be64 v.height
  | .view => be64 v.view
  | .blockHash => v.blockHash.toList
  | .result => v.result.toList

def encode (v : Fields) : List UInt8 := (prefixParts ++ epochParts ++ voteParts).flatMap (Part.bytes v)

theorem encode_length (v : Fields) : (encode v).length = 165 := by
  simp [encode,prefixParts,epochParts,voteParts,Part.bytes,be64_length,signTag]
  decide

private theorem kind_eq {a b : Kind} : kindByte a = kindByte b ↔ a = b := by
  cases a <;> cases b <;> decide

/-- Recover every complete field from equality of the fixed-length segments. -/
theorem encode_eq_iff {a b : Fields} : encode a = encode b ↔ a = b := by
  constructor
  · intro eq
    simp only [encode,prefixParts,epochParts,voteParts,List.cons_append,List.nil_append,
      List.flatMap_cons,List.flatMap_nil,Part.bytes,List.append_nil,List.append_cancel_left_eq,List.cons.injEq] at eq
    obtain ⟨k,more⟩ := eq
    obtain ⟨inst,more⟩ := List.append_inj more (by simp)
    obtain ⟨ep,more⟩ := List.append_inj more (by simp [be64_length])
    obtain ⟨ctx,more⟩ := List.append_inj more (by simp)
    obtain ⟨height,more⟩ := List.append_inj more (by simp [be64_length])
    obtain ⟨view,more⟩ := List.append_inj more (by simp [be64_length])
    obtain ⟨bh,r⟩ := List.append_inj more (by simp)
    exact Fields.ext (kind_eq.mp k) (Vector.toList_inj.mp inst) (be64_eq_iff.mp ep)
      (Vector.toList_inj.mp ctx) (be64_eq_iff.mp height) (be64_eq_iff.mp view)
      (Vector.toList_inj.mp bh) (Vector.toList_inj.mp r)
  · rintro rfl; rfl

theorem domainOrCommitmentDiffers {a b : Fields}
    (diff : a.epochContext ≠ b.epochContext ∨ a.blockHash ≠ b.blockHash ∨ a.result ≠ b.result) :
    encode a ≠ encode b := by
  intro same
  cases encode_eq_iff.mp same
  simp at diff

/-- No Prepare and Commit use equal signing bytes, whatever their values. -/
theorem phasesDisjoint {a b : Fields} (prepare : a.kind = .prepare) (commit : b.kind = .commit) :
    encode a ≠ encode b := fun same => by cases encode_eq_iff.mp same; simp_all

private def Part.rust : Part → String
  | .tag => "out.extend_from_slice(TAG_SIG);"
  | .kind => "out.push(kind);"
  | .instanceId => "let instance = if cfg!(sumeragi_mutation = \"MS16\") && kind <= KIND_TIMEOUT {
      &Hash32::ZERO } else { instance }; out.extend_from_slice(instance.as_bytes());"
  | .epoch => "out.extend_from_slice(&epoch.epoch.to_be_bytes());"
  | .context => "out.extend_from_slice(epoch.context.as_bytes());"
  | .height => "out.extend_from_slice(&height.to_be_bytes());"
  | .view => "out.extend_from_slice(&view.to_be_bytes());"
  | .blockHash => "out.extend_from_slice(bh.as_bytes());"
  | .result => "#[cfg(not(sumeragi_mutation = \"MS17\"))] out.extend_from_slice(result.as_bytes());"

def rustRules : List (String × String) := [
  ("receiveEpoch", "fn put_epoch(out: &mut Vec<u8>, epoch: &EpochId) { if !cfg!(sumeragi_mutation = \"MS43\") {"
    ++ String.join (epochParts.map Part.rust) ++ "} }"),
  ("receiveSigningPrefix", "fn signing_prefix(kind: u8, instance: &Hash32, epoch: &EpochId) -> Vec<u8> {
    let mut out = Vec::with_capacity(200);" ++ String.join (prefixParts.map Part.rust) ++ "put_epoch(&mut out, epoch); out }"),
  ("receiveKindByte", "pub const fn byte(self) -> u8 { match self {
    Self::Prepare => preimage::KIND_PREPARE, Self::Commit => preimage::KIND_COMMIT, } }"),
  ("receivePreimage", "pub fn vote_preimage(kind: VoteKind, instance: &Hash32, epoch: &EpochId,
    height: u64, view: u64, bh: &Hash32, result: &Hash32,) -> Vec<u8> {
    let mut out = signing_prefix(kind.byte(), instance, epoch);" ++ String.join (voteParts.map Part.rust) ++ "out }")]

example : be64 0x0123456789abcdef = [1,35,69,103,137,171,205,239] ∧
    be64 0 = List.replicate 8 0 ∧ be64 0xffffffffffffffff = List.replicate 8 255 := by decide +kernel

end Sumeragi.VotePreimage
