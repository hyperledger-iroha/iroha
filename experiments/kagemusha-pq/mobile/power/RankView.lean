import RankHiding
import PowerInput

/-!
One classical ideal-table experiment for the two consecutive private
tapes. No concrete hash, sampler, public opening or quantum theorem.
-/
namespace RankView
open Lean.Grind Setup RankFold RankHiding SaltedPower ClassicalTable
noncomputable section

/-- The inner commitment message has length 193 bytes. Its behavior
can be fixed before exposing the independent 1186-byte oracle slice. -/
theorem domains (words pages parts : Nat) :
    "KP/MATRIX-TRACE/1".toUTF8.data.toList.length + 48 + 8*16 = 193 ∧
    193 ≠ 1186 ∧ 193 ≠ 8*words + (118*32)*pages ∧ 193 ≠ 15 + 48*parts := by
  have tag : "KP/MATRIX-TRACE/1".toUTF8.data.toList.length = 17 := by decide
  rw [tag]
  omega

abbrev Draw (K : Type) := Masks K × Tape K 4
abbrev Seen (K : Type) := Option (Masks K × (List (K × K) × Bool))

structure Common (K : Type) where
  initial : Public K
  guide : Digest → Masks K → Guide K 4

structure Witness (K : Type) where
  initial : Private K
  /-- An arbitrary inner digest as a function of the cross masks. -/
  commit : Tape K 4 → Digest
  /-- The unpadded matrix may depend on prior private randomness. -/
  matrix : Digest → Masks K → Mat K 4

variable {K : Type} (f : PowerInput.Format K) (a b : Witness K)
def addr (x : Draw K) (s : Salt) : PowerInput.Input :=
  PowerInput.input f {a.initial with trace := a.commit x.2} x.1 s

theorem inj (x : Draw K) : Function.Injective (addr f a x) :=
  PowerInput.injectiveSalt f _ x.1

variable [Field K] (pub : Common K)
    (m : List (Masks K)) (c : List (Tape K 4))

def pair (d : Digest) (x : Draw K) : Seen K :=
  match message pub.initial a.initial d x.1 with
  | none => none
  | some t => some (t,observe 4 (pub.guide d t) (masked 4 (a.matrix d x.1) 0 1 x.2))

def draws : List (Draw K) :=
  m.flatMap fun x => c.map fun p => (x,p)

variable (odd : (2:K) ≠ 0) (nd : m.Nodup) (all : ∀ x, x ∈ m)
    (fresh : c.Nodup) (full : ∀ x, x ∈ c)

def reference (d : Digest) (x : Option (Masks K)) : List (Seen K) :=
  c.map fun p =>
    match x with
    | none => none
    | some t => some (t,observe 4 (pub.guide d t) (masked 4 (fun _ _ => 0) 0 1 p))

include fresh full in
theorem inner (d : Digest) (x : Masks K) :
    (c.map fun y => pair a pub d (x,y)).Perm
    (reference pub c d (message pub.initial a.initial d x)) := by
  simp only [pair,reference]
  cases e : message pub.initial a.initial d x with
  | none => exact List.Perm.refl _
  | some t =>
    exact hiding16 (pub.guide d t) (a.matrix d x) (fun _ _ => 0) c fresh full
      (fun z => some (t,z))

include fresh full in
theorem outer (d : Digest) :
    ((draws m c).map (pair a pub d)).Perm
    ((m.map (message pub.initial a.initial d)).flatMap (reference pub c d)) := by
  simp only [draws,List.map_flatMap,List.flatMap_map,List.map_map,Function.comp_def]
  induction m with
  | nil => exact List.Perm.refl _
  | cons x xs ih =>
    rw [List.flatMap_cons,List.flatMap_cons]
    exact (inner a pub c fresh full d x).append ih

include odd nd all fresh full in
/-- Joint guarded transcript. The second decision tree may depend on the
entire retained power tape. Its unpadded matrix can also use its masks. -/
theorem common (d : Digest) :
    ((draws m c).map (pair a pub d)).Perm
    ((draws m c).map (pair b pub d)) := by
  have h := eachDigest pub.initial a.initial b.initial m odd nd all d
  exact (outer a pub m c fresh full d).trans
    ((h.flatMap_right (reference pub c d)).trans (outer b pub m c fresh full d).symm)

include odd nd all fresh full in
theorem joint {q : Nat} (worlds : List PowerInput.Tables) (salts : List Salt)
    (obs : Digest → Seen K → Test PowerInput.Input Digest q)
    (once : worlds.Nodup) (every : ∀ w, w ∈ worlds) (unique : salts.Nodup) :
    Near (real worlds salts (draws m c) obs (addr f a) (pair a pub))
         (real worlds salts (draws m c) obs (addr f b) (pair b pub))
         (2 * (worlds.length * ((draws m c).length*q))) :=
  both _ _ _ _ _ _ once every unique (inj f a) _ _ (inj f b)
    (common a b pub m c odd nd all fresh full)

#print axioms domains
#print axioms inj
#print axioms inner
#print axioms common
#print axioms joint
end
end RankView
