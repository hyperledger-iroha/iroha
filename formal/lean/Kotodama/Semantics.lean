import Kotodama.Checker

/-!
# Meaning of obligations

A model interprets the free symbols. An obligation is valid when its goal holds in every model, and
for every value of the bound variables that are free in it, in which its assumptions hold.

Nothing here mentions the checker.
-/

namespace Kotodama

/-- A whole number. -/
def IsInt (q : Rat) : Prop := ∃ z : Int, q = (z : Rat)

/-! ## Finite maps -/

/-- A finitely supported map from tuples of rationals to rationals, as a list of contributions: the
value at a key is the sum of the contributions at that key. Every finitely supported map has such a
list, and `FMap.sum_eq` shows that the sum does not depend on the choice. -/
structure FMap where
  entries : List (List Rat × Rat)

/-- The map without entries. -/
def FMap.empty : FMap := ⟨[]⟩

/-- Sum of the contributions at a key. -/
def FMap.getL (k : List Rat) : List (List Rat × Rat) → Rat
  | [] => 0
  | (j, v) :: rest => (if j = k then v else 0) + FMap.getL k rest

/-- Sum of all contributions. -/
def FMap.sumL : List (List Rat × Rat) → Rat
  | [] => 0
  | (_, v) :: rest => v + FMap.sumL rest

/-- Value at a key. -/
def FMap.get (m : FMap) (k : List Rat) : Rat := FMap.getL k m.entries

/-- Sum of all values. -/
def FMap.sum (m : FMap) : Rat := FMap.sumL m.entries

/-- Point update. -/
def FMap.store (m : FMap) (k : List Rat) (v : Rat) : FMap := ⟨(k, v - m.get k) :: m.entries⟩

/-! ## Models -/

/-- An interpretation of the free symbols. Integer-sorted objects take integer values, nonnegative
map constants have no negative value, functions and predicates are functions of their arguments, and
division is truncated division wherever that is defined (elsewhere it is an arbitrary function). -/
structure Model where
  intConst : Nat → Int
  ratConst : Nat → Rat
  intFun : Nat → List Rat → Int
  ratFun : Nat → List Rat → Rat
  bool : Nat → Prop
  pred : Nat → List Rat → Prop
  map : Srt → Bool → Nat → FMap
  map_int : ∀ nonneg n k, IsInt ((map .int nonneg n).get k)
  map_nonneg : ∀ s n k, 0 ≤ (map s true n).get k
  div : Rat → Rat → Int
  rem : Rat → Rat → Int
  div_eq : ∀ a b : Int, b ≠ 0 → div a b = Int.tdiv a b
  rem_eq : ∀ a b : Int, b ≠ 0 → rem a b = Int.tmod a b

/-- Values of the bound variables. An even variable is an integer. -/
structure Env where
  val : Nat → Rat
  int : ∀ v, v % 2 = 0 → IsInt (val v)

/-- The environment in which every variable is zero. -/
def Env.zero : Env := ⟨fun _ => 0, fun _ _ => ⟨0, rfl⟩⟩

/-- The environment `ρ` with the variables in the list taken from `v`. -/
def Env.override (ρ : Env) (vs : List Nat) (v : Env) : Env where
  val n := if n ∈ vs then v.val n else ρ.val n
  int n h := by
    show IsInt (if n ∈ vs then v.val n else ρ.val n)
    split
    · exact v.int n h
    · exact ρ.int n h

/-- The meaning of a node: the value of a term, the contents of a map and the truth of a formula, and
for a universal formula a point at which it fails. A node has the default meaning at the kinds it
is not; the number of an atom is its polynomial. -/
structure Sem where
  num : Env → Rat := fun _ => 0
  map : Env → FMap := fun _ => .empty
  prop : Env → Prop := fun _ => False
  wit : Env → Env := fun _ => .zero

/-- Value of a monomial. -/
def evalMono (v : Nat → Rat) : List Nat → Rat
  | [] => 1
  | t :: ts => v t * evalMono v ts

/-- Value of a polynomial. -/
def IPoly.eval (v : Nat → Rat) : IPoly → Rat
  | .const c => (c : Rat)
  | .cons c m r => (c : Rat) * evalMono v m + r.eval v

/-- Value of a polynomial. -/
def Poly.eval (v : Nat → Rat) (p : Poly) : Rat := p.num.eval v / ((p.dm : Rat) + 1)

/-- Values of a tuple. -/
def evalPolys (v : Nat → Rat) (ps : List Poly) : List Rat := ps.map (Poly.eval v)

open Classical in
/-- A point at which a predicate fails, if there is one. -/
noncomputable def failure (p : Env → Prop) : Env :=
  if h : ∃ v, ¬ p v then Classical.choose h else .zero

open Classical in
/-- The meaning of a node, given the meaning of the nodes it refers to. -/
noncomputable def Node.sem (M : Model) (d : Nat → Sem) : Node → Sem
  | .var .int n => { num := fun _ => (M.intConst n : Rat) }
  | .var .rat n => { num := fun _ => M.ratConst n }
  | .bound v => { num := fun ρ => ρ.val v }
  | .app .int f args => { num := fun ρ => (M.intFun f (evalPolys (fun i => (d i).num ρ) args) : Rat) }
  | .app .rat f args => { num := fun ρ => M.ratFun f (evalPolys (fun i => (d i).num ρ) args) }
  | .select m key =>
    { num := fun ρ => ((d m).map ρ).get (evalPolys (fun i => (d i).num ρ) key) }
  | .sum m => { num := fun ρ => ((d m).map ρ).sum }
  | .ite c t e =>
    { num := fun ρ =>
        if (d c).prop ρ then t.eval (fun i => (d i).num ρ) else e.eval (fun i => (d i).num ρ) }
  | .div a b =>
    { num := fun ρ =>
        (M.div (a.eval (fun i => (d i).num ρ)) (b.eval (fun i => (d i).num ρ)) : Rat) }
  | .rem a b =>
    { num := fun ρ =>
        (M.rem (a.eval (fun i => (d i).num ρ)) (b.eval (fun i => (d i).num ρ)) : Rat) }
  | .witness f v => { num := fun ρ => ((d f).wit ρ).val v }
  | .mapVar s nonneg n => { map := fun _ => M.map s nonneg n }
  | .mapEmpty => {}
  | .store m key v =>
    { map := fun ρ =>
        ((d m).map ρ).store (evalPolys (fun i => (d i).num ρ) key) (v.eval (fun i => (d i).num ρ)) }
  | .mapIte c t e => { map := fun ρ => if (d c).prop ρ then (d t).map ρ else (d e).map ρ }
  | .tt => { prop := fun _ => True }
  | .ff => { prop := fun _ => False }
  | .le p =>
    { num := fun ρ => p.eval (fun i => (d i).num ρ)
      prop := fun ρ => p.eval (fun i => (d i).num ρ) ≤ 0 }
  | .eq p =>
    { num := fun ρ => p.eval (fun i => (d i).num ρ)
      prop := fun ρ => p.eval (fun i => (d i).num ρ) = 0 }
  | .bool n => { prop := fun _ => M.bool n }
  | .pred p args => { prop := fun ρ => M.pred p (evalPolys (fun i => (d i).num ρ) args) }
  | .not a => { prop := fun ρ => ¬ (d a).prop ρ }
  | .and as => { prop := fun ρ => ∀ a ∈ as, (d a).prop ρ }
  | .or as => { prop := fun ρ => ∃ a ∈ as, (d a).prop ρ }
  | .iff a b => { prop := fun ρ => (d a).prop ρ ↔ (d b).prop ρ }
  | .all vs body =>
    { prop := fun ρ => ∀ v : Env, (d body).prop (ρ.override vs v)
      wit := fun ρ => failure fun v => (d body).prop (ρ.override vs v) }

/-- The meaning of the nodes below `n`; later nodes have the default meaning. -/
noncomputable def semBelow (M : Model) (get : Nat → Node) : Nat → Nat → Sem
  | 0, _ => {}
  | n + 1, i => if i = n then (get n).sem M (semBelow M get n) else semBelow M get n i

/-- The meaning of a node. A reference to the node itself or a later one has the default meaning. -/
noncomputable def sem (M : Model) (get : Nat → Node) (i : Nat) : Sem := semBelow M get (i + 1) i

/-- The assumptions imply the goal, in every model and for every value of free bound variables. -/
def Valid (o : Obligation) : Prop :=
  ∀ (M : Model) (ρ : Env),
    (∀ a ∈ o.assumptions, (sem M o.nodes.get a).prop ρ) → (sem M o.nodes.get o.goal).prop ρ

end Kotodama
