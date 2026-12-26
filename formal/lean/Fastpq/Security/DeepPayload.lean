import Fastpq.Security.FieldRealization
import Fastpq.Security.DeepReader
import Fastpq.Security.VerifierSchedule

/-! Canonical byte payloads of q77 leaves. A payload label is the
little-endian natural of the complete byte slice. Each oracle supplies
its own width, so high zero bytes are part of the data. The decoder
checks canonical re-encoding and cannot silently reduce an invalid
limb or discard a prefix. These are payloads before hashing. -/

-- Rust: crates/fastpq_prover/src/field.rs::fn to_le_bytes(self)
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn canonical_words(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn ood_bytes(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.DeepPayload
open Lean.Grind FieldRealization DecoderRefinement FixedView
open QuerySampler (modulus)
attribute [local instance] Semiring.natCast
noncomputable section
variable {A B : Type}

/-- A fixed number of canonical 64-bit field words. Only the composite
decoder exposes the result of parsing a potentially malformed label. -/
structure Codec (A : Type) where
  count : Nat
  put : A → List Nat
  get : List Nat → A
  length : ∀ a, (put a).length = count
  small : ∀ a, ∀ w ∈ put a, w < modulus
  inverse : ∀ a, get (put a) = a

namespace Codec
variable (c : Codec A)

def encode (a : A) := label (c.put a)

def decode (n : Nat) : Option A :=
  let a := c.get (words (writeLE (8*c.count) n))
  if c.encode a = n then some a else none

theorem tape (a : A) : c.put a ∈ Sampling.rawTapes c.count := by
  have all (ws : List Nat) (small : ∀ w ∈ ws, w < modulus) :
      ws ∈ Sampling.rawTapes ws.length := by
    induction ws with
    | nil => exact .head _
    | cons w ws ih =>
      have fit := Nat.lt_trans (small w (.head _)) (by decide : modulus < 2^64)
      exact List.mem_flatMap.mpr ⟨w,List.mem_range.mpr fit,List.mem_map.mpr
        ⟨ws,ih (fun x hx => small x (.tail _ hx)),rfl⟩⟩
  rw [← c.length a]
  exact all _ (c.small a)

theorem bytes (a : A) :
    writeLE (8*c.count) (c.encode a) = bytesOf (c.put a) ∧
    (bytesOf (c.put a)).length = 8*c.count :=
  ⟨(label_decode (c.tape a)).1,(to_bytes (c.tape a)).1⟩

theorem roundtrip (a : A) : c.decode (c.encode a) = some a := by
  have eq : words (writeLE (8*c.count) (c.encode a)) = c.put a :=
    (label_decode (c.tape a)).2
  simp only [decode,eq,c.inverse,if_true]

theorem exact {a : A} {n : Nat} : c.decode n = some a ↔ c.encode a = n := by
  constructor
  · unfold decode
    dsimp only
    split
    · next h => intro eq; cases eq; exact h
    · intro eq; contradiction
  · rintro rfl
    exact c.roundtrip a

def convert (pack : B → A) (unpack : A → B) (id : ∀ b, unpack (pack b) = b) :
    Codec B where
  count := c.count
  put b := c.put (pack b)
  get ws := unpack (c.get ws)
  length b := c.length _
  small b := c.small _
  inverse b := by rw [c.inverse,id]

def pair (other : Codec B) : Codec (A × B) where
  count := c.count + other.count
  put x := c.put x.1 ++ other.put x.2
  get ws := (c.get (ws.take c.count),other.get (ws.drop c.count))
  length x := by rw [List.length_append,c.length,other.length]
  small x w hw := (List.mem_append.mp hw).elim (c.small _ w) (other.small _ w)
  inverse x := by
    rw [← c.length x.1,List.take_left,List.drop_left,c.inverse,other.inverse]

private theorem segment (xs : List A) (i : Nat) (hi : i < xs.length) :
    ((xs.flatMap c.put).drop (i*c.count)).take c.count = c.put xs[i] := by
  induction xs generalizing i with
  | nil => simp at hi
  | cons x xs ih =>
    cases i with
    | zero =>
      rw [List.flatMap_cons,Nat.zero_mul,List.drop_zero,← c.length x,List.take_left]
      rfl
    | succ i =>
      rw [List.flatMap_cons,Nat.succ_mul,Nat.add_comm,← c.length x,
        ← List.drop_drop,List.drop_left,c.length,List.getElem_cons_succ]
      exact ih i (by simpa using hi)

def array (n : Nat) : Codec (Fin n → A) where
  count := n*c.count
  put x := (List.ofFn x).flatMap c.put
  get ws i := c.get ((ws.drop (i.val*c.count)).take c.count)
  length x := by
    have len (xs : List A) : (xs.flatMap c.put).length = xs.length*c.count := by
      induction xs with
      | nil => simp
      | cons x xs ih =>
        rw [List.flatMap_cons,List.length_append,c.length,ih,List.length_cons,Nat.succ_mul,
          Nat.add_comm]
    rw [len,List.length_ofFn]
  small x w hw := by
    obtain ⟨a,_,mem⟩ := List.mem_flatMap.mp hw
    exact c.small a w mem
  inverse x := by
    funext i
    rw [segment c (List.ofFn x) i.val (by simp),c.inverse,List.getElem_ofFn]

end Codec

def base : Codec Base where
  count := 1
  put x := [FieldRealization.repr x]
  get ws := (ws.headD 0 : Base)
  length _ := rfl
  small x w hw := by rw [List.mem_singleton.mp hw]; exact repr_lt _
  inverse x := of_repr x

def quartic : Codec Extension where
  count := 4
  put x := [(limbs x).c0,(limbs x).c1,(limbs x).c2,(limbs x).c3]
  get ws := Tapes.fp4 g ws
  length _ := rfl
  small x w hw := by
    obtain ⟨h₀,h₁,h₂,h₃⟩ := limbs_canonical x
    simp only [List.mem_cons,List.not_mem_nil,or_false] at hw
    rcases hw with rfl|rfl|rfl|rfl <;> assumption
  inverse x := encode_limbs x

def row := base.array 301
def quotient : Codec (DeepTables.Pair Extension) :=
  (quartic.pair (quartic.pair quartic)).convert
    (fun p => (p.low,p.high,p.mask)) (fun p => ⟨p.1,p.2.1,p.2.2⟩) (fun _ => rfl)
def ood : Codec (OodAnswers Extension) :=
  ((quartic.array 301).pair ((quartic.array 301).pair (quartic.pair quartic))).convert
    (fun o => (o.current,o.next,o.quotient)) (fun o => ⟨o.1,o.2.1,o.2.2⟩) (fun _ => rfl)
def group (s : QueryPathsAlgebra.Stage) := quartic.array s.arity
def terminal := quartic.array 128

def decoders : DeepReader.Decoders Base Extension :=
  ⟨row.decode,quotient.decode,ood.decode,fun s => (group s).decode,terminal.decode⟩

theorem widths (s : QueryPathsAlgebra.Stage) :
    8*row.count = 2408 ∧ 8*quotient.count = 96 ∧ 8*ood.count = 19328 ∧
      8*(group s).count = 32*s.arity ∧ 8*terminal.count = 4096 := by
  refine ⟨rfl,rfl,rfl,?_,rfl⟩
  change 8*(s.arity*4) = 32*s.arity
  rw [Nat.mul_comm s.arity,← Nat.mul_assoc]

end
end Fastpq.Security.DeepPayload
