import Counts

/-! A common channel for a fixed public prefix with failures included. -/
namespace Counting
variable {P Z : Type}

/-- All input rows have the same total count. -/
structure Kernel (P : Type) (zs : List Z) (q : Int) where
  k : P → Z → Int
  nn : ∀ p z, 0 ≤ k p z
  total : ∀ p, sum zs (k p) = q

variable {zs : List Z} {q : Int}

def push (ps : List P) (k : Kernel P zs q) (f : P → Int) (z : Z) :=
  sum ps (fun p => f p * k.k p z)

theorem pushTotal (ps : List P) (k : Kernel P zs q) (f : P → Int) :
    sum zs (push ps k f) = sum ps f * q := by
  unfold push
  rw [swap]
  simp only [scale,k.total,scaleRight]

theorem contract (ps : List P) (k : Kernel P zs q) (f g : P → Int) :
    dist zs (push ps k f) (push ps k g) ≤ dist ps f g * q := by
  unfold dist push
  calc
    _ ≤ sum zs (fun z => sum ps (fun p => mag (f p - g p) * k.k p z)) := by
      apply mono
      intro z
      rw [←sub]
      have h := triangle ps (fun p => (f p-g p)*k.k p z)
      simp only [magScale _ _ (k.nn _ _)] at h
      simp only [Int.sub_mul] at h
      exact h
    _ = _ := by
      rw [swap]
      simp only [scale,k.total,scaleRight]

/-- Keep the public prefix itself alongside a new output. -/
def joint (k : Kernel P zs q) (f : P → Int) (p : P × Z) := f p.1 * k.k p.1 p.2

theorem jointTotal (ps : List P) (k : Kernel P zs q) (f : P → Int) :
    sum (cross ps zs Prod.mk) (joint k f) = sum ps f * q := by
  rw [product]
  simp only [joint,scale,k.total,scaleRight]

theorem jointDist (ps : List P) (k : Kernel P zs q) (f g : P → Int) :
    dist (cross ps zs Prod.mk) (joint k f) (joint k g) = dist ps f g * q := by
  unfold dist
  rw [product]
  simp only [joint,←Int.sub_mul,magScale _ _ (k.nn _ _),scale,k.total,scaleRight]

def outcomes (zs : List Z) := none :: zs.map some
def indicator (ok : P → Z → Bool) (p : P) (z : Z) : Int := if ok p z then 1 else 0

/-- One count for each accepted pair. The single failure flag receives
    all remaining mass. Admissibility can be supplied by a bijection. -/
def attempt (zs : List Z) (q : Int) (ok : P → Z → Bool)
    (cap : ∀ p, sum zs (indicator ok p) ≤ q) : Kernel P (outcomes zs) q where
  k p z := match z with
    | some v => indicator ok p v
    | none => q - sum zs (indicator ok p)
  nn p z := by
    cases z with
    | none => exact Int.sub_nonneg_of_le (cap p)
    | some z => change 0 ≤ indicator ok p z; unfold indicator; split <;> decide
  total p := by
    rw [outcomes,sum,mapped]
    exact Int.sub_add_cancel q (sum zs (indicator ok p))

#print axioms pushTotal
#print axioms contract
#print axioms jointTotal
#print axioms jointDist
#print axioms attempt
end Counting
