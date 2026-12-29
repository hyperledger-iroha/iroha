import HistoryRoute

/-!
Composition of the ordered history maps. The presupposition at each
edge is an authenticated step with the correct key and input order.
No parent proof or parent query is omitted on a matching prefix.
-/
namespace HistoryPath
open Lean.Grind HistoryRoute
variable {K : Type} [Field K]

def combine (l r : Routing K) : Routing K := fun i => l i * r i

theorem reindex (l r : Routing K) (x : Table K) :
    pull (combine l r) x = pull l (pull r x) := by
  funext i j
  unfold pull combine scale
  grind

def combineAll : List (Routing K) → Routing K
  | [] => fun _ => 1
  | m::ms => combine (combineAll ms) m

/-- Each edge is oriented child-to-parent and uses a corresponding
    diagonal vector. Its strict rank inequality comes from descent. -/
inductive Path : Table K → Table K → List (Routing K) → Prop where
  | done (x) : Path x x []
  | next {x y z : Table K} {m : Routing K} {ms : List (Routing K)} :
      pull m x = y → rank y < rank x → Path y z ms → Path x z (m::ms)

/-- Exactly two edges, one for each effective parent. -/
theorem branches (half : K) (two : 2 * half = 1) (k : Slots) (a b h : Table K)
    (N : Row K) (t u : Routing K) (ok : rules half k a b h N t u) :
    Path h a [fun i => left half (oneHot k i) (t i) (u i)] ∧
    Path h b [fun i => right half (oneHot k i) (t i) (u i)] := by
  have d := descent k a b h N (sound two k a b h N t u ok)
  exact ⟨.next (funext fun i => (ok.2.2 i).2.1) d.1 (.done a),
         .next (funext fun i => (ok.2.2 i).2.2) d.2 (.done b)⟩

theorem reconstruct {x y : Table K} {ms : List (Routing K)} (p : Path x y ms) :
    pull (combineAll ms) x = y ∧ rank y + ms.length ≤ rank x := by
  induction p with
  | done x =>
    constructor
    · exact funext fun i => oneScale (x i)
    · exact Nat.le_refl _
  | next h smaller tail ih =>
    rw [combineAll,reindex,h,ih.1,List.length_cons]
    exact ⟨rfl,by omega⟩

theorem lift {x y : Table K} {ms : List (Routing K)} (p : Path x y ms)
    (q : Table K) :
    value (pull (combineAll ms) q) x = value q y := by
  rw [← inner,(reconstruct p).1]

theorem agreement {x y : Table K} {s t : List (Routing K)}
    (leftPath : Path x y s) (rightPath : Path x y t) (q : Table K) :
    value (pull (combineAll s) q) x = value (pull (combineAll t) q) x := by
  rw [lift leftPath,lift rightPath]

/-- A pair of application checks remains a pair, even for a common
    ancestor. No addition or cancellation across limbs or branches. -/
theorem decideBoth {x a b : Table K} {l r : List (Routing K)}
    (p : Path x a l) (q : Path x b r)
    (u v : Table K) (ca cb : K) :
    (value (pull (combineAll l) u) x, value (pull (combineAll r) v) x) = (ca,cb) ↔
    value u a = ca ∧ value v b = cb := by
  rw [lift p,lift q,Prod.mk.injEq]

#print axioms branches
#print axioms reconstruct
#print axioms lift
#print axioms agreement
#print axioms decideBoth
end HistoryPath
