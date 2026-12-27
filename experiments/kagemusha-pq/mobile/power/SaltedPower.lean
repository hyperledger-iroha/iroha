import ClassicalTable
import PowerTape

/-!
A single private power transcript in the finite classical random-oracle
model. The observer is classical with at most q adaptive reads. A typed
input represents the dedicated fixed-tag commitment domain. This is a
conditional hiding result only. The real hash, sampler and encodings
are outside this model.
-/
namespace SaltedPower
open Lean.Grind PowerTape ClassicalTable
noncomputable section

abbrev Digest := Fin (2^384)
abbrev Salt := Fin (2^256)
abbrev Masks (K : Type) := Sample K 33
abbrev Address (K : Type) := Salt × Digest × Masks K
abbrev Experiment (K : Type) := World (Address K) Digest
abbrev Observer (K : Type) (q : Nat) :=
  Digest → Option (Masks K) → Test (Address K) Digest q

/-- At a fixed prior public history, the digest can change the initial
    coins, each round challenge and the final mix after absorbing both U. -/
structure Public (K : Type) where
  start : Digest → Start K 33
  coin : Digest → PadRounds.Coin K
  mix : Digest → Mix K 33

/-- The private trace fingerprint is chosen independently of the table.
    Raw polynomials may depend on the digest and terminal pads. -/
structure Private (K : Type) where
  trace : Digest
  body : Digest → Body K
  terminal : Digest → Terminal K 33

variable {K : Type} {q : Nat}

def address (v : Private K) (p : Masks K) (s : Salt) : Address K :=
  (s,v.trace,p)

theorem distinct (v : Private K) (p : Masks K) : Function.Injective (address v p) := by
  intro s t eq
  exact congrArg Prod.fst eq

private theorem uniqueRange (n : Nat) : (List.finRange n).Nodup := by
  rw [List.nodup_iff_pairwise_ne,List.pairwise_iff_getElem]
  intro i j hi hj lt e
  have h := congrArg Fin.val e
  simp only [List.getElem_finRange] at h
  change i = j at h
  exact Nat.ne_of_lt lt h

/-- Absolute difference of acceptance counts, scaled to probabilities
    by cross multiplication. The normalized bound is reads / salts. -/
def Scaled (a b trials reads salts : Nat) : Prop :=
  a * salts ≤ b * salts + trials * reads ∧ b * salts ≤ a * salts + trials * reads

private theorem scaleCounts {a b w m reads : Nat} (n : Nat)
    (h : Near a b (2*(w*(m*reads)))) :
    Scaled a b (w*m*n) (2*reads) n := by
  have left := Nat.mul_le_mul_right n h.1
  have right := Nat.mul_le_mul_right n h.2
  have factor : 2*(w*(m*reads))*n = w*m*n*(2*reads) := by ac_rfl
  rw [Nat.add_mul,factor] at left right
  exact ⟨left,right⟩

variable [Field K] (pub : Public K) (a b : Private K)
    (worlds : List (Experiment K)) (masks : List (Masks K))
    (observe : Observer K q) (odd : (2 : K) ≠ 0)
    (nodup : masks.Nodup) (full : ∀ p, p ∈ masks)

def message (d : Digest) (p : Masks K) : Option (Masks K) :=
  view (pub.coin d) (pub.start d) (pub.mix d)
    (realTape (pub.coin d) (a.body d) (a.terminal d) p)

include odd nodup full in
theorem eachDigest (d : Digest) :
    (masks.map (message pub a d)).Perm (masks.map (message pub b d)) :=
  hiding33 (pub.coin d) odd (a.body d) (b.body d) (a.terminal d)
    (b.terminal d) (pub.start d) (pub.mix d) masks nodup full

include odd nodup full in
/-- With a precommitment whose joint public view is independent of the
    masks and witness, every finite mixture of these prefixes works. -/
theorem idealSame :
    ideal worlds (List.finRange (2^256)) masks observe (message pub a) =
    ideal worlds (List.finRange (2^256)) masks observe (message pub b) :=
  mixture _ _ _ _ _ _ (eachDigest pub a b masks odd nodup full)

include odd nodup full in
/-- A complete uniform experiment over the commitment table, independent
    auxiliary digest, all 68 extension words and all 32-byte salts. -/
theorem classical33 (once : worlds.Nodup) (all : ∀ w, w ∈ worlds) :
    Scaled
      (real worlds (List.finRange (2^256)) masks observe (address a) (message pub a))
      (real worlds (List.finRange (2^256)) masks observe (address b) (message pub b))
      (worlds.length*masks.length*(2^256)) (2*q) (2^256) :=
  scaleCounts _ (both _ _ _ _ _ _ once all (uniqueRange _) (distinct a) _ _
    (distinct b) (eachDigest pub a b masks odd nodup full))

#print axioms distinct
#print axioms eachDigest
#print axioms idealSame
#print axioms classical33
end
end SaltedPower
