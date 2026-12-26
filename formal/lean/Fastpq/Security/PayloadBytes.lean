import Fastpq.Security.DeepPayload

/-! The Rust shape and canonical-word checks characterize the entire
image of each typed q77 payload. A successful byte string has one
interpretation, including its leading and trailing zero bytes. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn canonical_words(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn ood_bytes(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn hash_leaf(
-- Rust: crates/fastpq_prover/src/field.rs::fn to_le_bytes(self)

namespace Fastpq.Security.DeepPayload
open Lean.Grind FieldRealization DecoderRefinement FieldExtension
open QuerySampler (modulus)
attribute [local instance] Semiring.natCast
noncomputable section
variable {A B : Type} {c : Codec A} {d : Codec B}

namespace Codec

/-- Width is fixed by the tree and layer. The per-word predicate is
the comparison made by canonical_words on every eight-byte chunk. -/
def valid (c : Codec A) (bs : List UInt8) : Prop :=
  bs.length = 8*c.count ∧ ∀ w ∈ words bs, w < modulus

def parse (c : Codec A) (bs : List UInt8) : Option A :=
  if bs.length = 8*c.count then c.decode (little bs) else none

theorem parse_iff (c : Codec A) (bs : List UInt8) (a : A) :
    c.parse bs = some a ↔ bs = bytesOf (c.put a) := by
  constructor
  · intro hit
    unfold parse at hit
    split at hit
    · next len =>
      obtain ⟨raw,eq⟩ := from_bytes len
      have num := c.exact.mp hit
      have full := (label_decode raw).1
      unfold label at full
      rw [eq,← num,(c.bytes a).1] at full
      exact full.symm
    · contradiction
  · rintro rfl
    unfold parse
    rw [if_pos (c.bytes a).2]
    exact c.roundtrip a

def Complete (c : Codec A) : Prop :=
  ∀ xs : List Nat, xs.length = c.count → (∀ w ∈ xs, w < modulus) → ∃ a, c.put a = xs

private theorem splitWords {xs : List Nat} {m n : Nat} (len : xs.length = m+n)
    (small : ∀ w ∈ xs, w < modulus) :
    (xs.take m).length = m ∧ (∀ w ∈ xs.take m, w < modulus) ∧
    (xs.drop m).length = n ∧ (∀ w ∈ xs.drop m, w < modulus) := by
  refine ⟨?_,fun w h => small w (List.mem_of_mem_take h),?_,
    fun w h => small w (List.mem_of_mem_drop h)⟩
  · rw [List.length_take,len,Nat.min_eq_left (by omega)]
  · rw [List.length_drop,len,Nat.add_sub_cancel_left]

theorem Complete.pair (hc : c.Complete) (hd : d.Complete) : (c.pair d).Complete := by
  intro xs len small
  change xs.length = c.count + d.count at len
  obtain ⟨la,sa,lb,sb⟩ := splitWords len small
  obtain ⟨a,ea⟩ := hc _ la sa
  obtain ⟨b,eb⟩ := hd _ lb sb
  refine ⟨(a,b),?_⟩
  change c.put a ++ d.put b = _
  rw [ea,eb,List.take_append_drop]

theorem Complete.array (hc : c.Complete) (n : Nat) : (c.array n).Complete := by
  induction n with
  | zero =>
    intro xs len _
    change xs.length = 0*c.count at len
    rw [Nat.zero_mul] at len
    exact ⟨fun i => i.elim0, by rw [List.eq_nil_of_length_eq_zero len]; rfl⟩
  | succ n ih =>
    intro xs len small
    change xs.length = (n+1)*c.count at len
    rw [Nat.succ_mul,Nat.add_comm] at len
    obtain ⟨la,sa,lb,sb⟩ := splitWords len small
    obtain ⟨a,ea⟩ := hc _ la sa
    obtain ⟨tail,et⟩ := ih _ lb sb
    let f : Fin (n+1) → A := Fin.cases a tail
    refine ⟨f,?_⟩
    change (List.ofFn f).flatMap c.put = _
    rw [List.ofFn_succ,List.flatMap_cons]
    have sub : (fun i : Fin n => f i.succ) = tail := funext fun _ => Fin.cases_succ ..
    rw [sub]
    change c.put a ++ (c.array n).put tail = _
    rw [ea,et,List.take_append_drop]

theorem Complete.convert (hc : c.Complete) (pack : B → A) (unpack : A → B)
    (h : ∀ b, unpack (pack b) = b) (k : ∀ a, pack (unpack a) = a) :
    (c.convert pack unpack h).Complete := by
  intro xs len small
  obtain ⟨a,eq⟩ := hc xs len small
  refine ⟨unpack a,?_⟩
  change c.put (pack (unpack a)) = xs
  rw [k,eq]

theorem Complete.accepted (hc : c.Complete) (bs : List UInt8) :
    (c.parse bs).isSome = true ↔ c.valid bs := by
  constructor
  · intro hit
    obtain ⟨a,ha⟩ := Option.isSome_iff_exists.mp hit
    rw [c.parse_iff] at ha
    subst bs
    obtain ⟨len,eq⟩ := to_bytes (c.tape a)
    exact ⟨len,eq.symm ▸ c.small a⟩
  · rintro ⟨len,small⟩
    obtain ⟨_,eq⟩ := from_bytes len
    have size : (words bs).length = c.count := by
      have count (n : Nat) (ys : List UInt8) : (chunks n ys).length = n := by
        induction n generalizing ys with
        | zero => rfl
        | succ n ih => rw [chunks,List.length_cons,ih]
      rw [words,count,len]
      omega
    obtain ⟨a,ea⟩ := hc _ size small
    exact Option.isSome_iff_exists.mpr ⟨a,(c.parse_iff bs a).mpr (by rw [ea,eq])⟩

end Codec

theorem complete_base : base.Complete := by
  intro xs len small
  change xs.length = 1 at len
  match xs, len with
  | [a], _ =>
    have h : FieldRealization.repr (a : Base) = a := Nat.mod_eq_of_lt (small a (.head _))
    exact ⟨(a : Base),congrArg (fun n => [n]) h⟩

theorem complete_quartic : quartic.Complete := by
  intro xs len small
  change xs.length = 4 at len
  match xs, len with
  | [a,b,c,d], _ =>
    let v : Coefficients Nat := ⟨a,b,c,d⟩
    have h : FieldInverse.Canonical v :=
      ⟨small a (by simp),small b (by simp),small c (by simp),small d (by simp)⟩
    exact ⟨evaluate v g,congrArg (fun t : Coefficients Nat => [t.c0,t.c1,t.c2,t.c3])
      (decode_limbs v h)⟩

theorem payloads (s : QueryPathsAlgebra.Stage) :
    row.Complete ∧ quotient.Complete ∧ ood.Complete ∧ (group s).Complete ∧ terminal.Complete := by
  have q := complete_quartic
  refine ⟨complete_base.array _,?_,?_,q.array _,q.array _⟩
  · unfold quotient
    apply Codec.Complete.convert (q.pair (q.pair q))
    intro a
    rfl
  · unfold ood
    apply Codec.Complete.convert ((q.array _).pair ((q.array _).pair (q.pair q)))
    intro a
    rfl

end
end Fastpq.Security.DeepPayload
