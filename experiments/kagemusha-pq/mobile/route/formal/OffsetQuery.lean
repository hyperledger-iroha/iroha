import PackedImage

/-!
Add the 29 offset words to the early-source query without sending
individual offsets. Inputs in F use the two successive embeddings
F → E → K, with the low limb of each E element first. We use Nat-indexed
vectors as in Gap.dot. Only the stated prefixes are read. All input words,
seeds and evaluation points are arbitrary fixed values.
-/
namespace Gap.OffsetQuery
open Lean.Grind
open Common (Extension Row eval point)
open PackedImage (Data Seven poly)
open Image (Triple)
variable {F E K : Type} [Field F] [Field E] [Field K]

private theorem total_add (x y : Nat → K) (n : Nat) :
    total (fun i => x i + y i) n = total x n + total y n := by
  induction n with
  | zero => simp only [total]; grind
  | succ n ih => simp only [total,ih]; grind

private theorem exchange (g : Nat → Nat → K) (m n : Nat) :
    total (fun i => total (g i) n) m =
      total (fun j => total (fun i => g i j) m) n := by
  induction m with
  | zero =>
    simp only [total]
    induction n with
    | zero => rfl
    | succ n ih => rw [total,←ih]; grind
  | succ m ih =>
    rw [total,ih]
    simp only [total]
    rw [total_add]

variable (f : Extension F E) (e : Extension E K)

def lift (x : F) := e.up (f.up x)

private theorem lift_sum (x : Nat → F) (n : Nat) :
    lift f e (total x n) = total (fun i => lift f e (x i)) n := by
  induction n with
  | zero => simp only [total,lift,f.zero,e.zero]
  | succ n ih =>
    simp only [total,lift,f.add,e.add] at ih ⊢
    rw [ih]

/-- A is coins[0..16], B is coins[16..29], and s has 28 words. -/
def delta (coins s : Nat → F) (i : Nat) :=
  coins i + total (fun j => coins (16+j) * s (i+j)) 13

/-- The public matrix transpose leaves the first 16 weights fixed
    and uses 13 sliding dot products for the trailing coordinates. -/
def transpose (s : Nat → F) (w : Nat → K) (j : Nat) :=
  if j < 16 then w j else dot (fun i => lift f e (s (i+(j-16)))) w 16

private theorem expand_word (coins s : Nat → F) (w : Nat → K) (i : Nat) :
    lift f e (delta coins s i) * w i =
      lift f e (coins i) * w i +
      total (fun j => lift f e (coins (16+j)) * (lift f e (s (i+j)) * w i)) 13 := by
  have eq (a b : F) : lift f e (a+b) = lift f e a + lift f e b := by
    simp only [lift,f.add,e.add]
  have distr (a b : K) : (a+b)*w i = a*w i + w i*b := by grind
  rw [delta,eq,lift_sum,distr,← total_scaled]
  apply congrArg (fun x => lift f e (coins i)*w i + x)
  apply total_congr
  intro j _
  simp only [lift,f.mul,e.mul]
  grind

/-- Equality of the 29-word public linear query and the 16-word
    contraction of the offsets for any fixed seed. -/
theorem transposed (coins s : Nat → F) (w : Nat → K) :
    dot (fun i => lift f e (coins i)) (transpose f e s w) 29 =
      dot (fun i => lift f e (delta coins s i)) w 16 := by
  rw [dot_total,dot_total,show 29=16+13 from rfl,total_split]
  have first : total (fun i => lift f e (coins i) * transpose f e s w i) 16 =
      total (fun i => lift f e (coins i) * w i) 16 := by
    apply total_congr
    intro i hi
    rw [transpose,if_pos hi]
  rw [first]
  simp only [expand_word]
  rw [total_add,exchange (fun i j =>
    lift f e (coins (16+j)) * (lift f e (s (i+j)) * w i)) 16 13]
  congr 1
  apply total_congr
  intro j _
  rw [transpose,if_neg (by omega),show 16+j-16=j by omega,dot_total,total_scaled]

def limb (a : Nat → F) (i : Nat) := f.up (a i) + f.z*f.up (a (i+1))

def cubic (a : Nat → F) : Row E :=
  ((limb f a 0,limb f a 2),(limb f a 4,limb f a 6))

def monomial (ω z : K) (i : Nat) :=
  z^(i/2) * (if i%2 = 0 then 1 else ω)

theorem limb_order (a : Nat → F) (z : K) :
    dot (fun i => lift f e (a i)) (monomial (e.up f.z) z) 8 =
      eval e (cubic f a) z := by
  simp [dot,monomial,cubic,limb,eval,e.add,e.mul,lift]
  grind


def mix (a b c : K) (u v t : Nat → K) (i : Nat) :=
  a*u i + b*v i + c*t i

private theorem mix_dot (x : Nat → K) (a b c : K) (u v t : Nat → K) (n : Nat) :
    dot x (mix a b c u v t) n =
      a*dot x u n + b*dot x v n + c*dot x t n := by
  induction n with
  | zero => simp only [dot]; grind
  | succ n ih => simp only [dot,ih,mix]; grind

variable (d : Data E)

def group (a b c : K) :=
  mix a b c (monomial (e.up f.z) (e.up d.u))
    (monomial (e.up f.z) (e.up d.v)) (monomial (e.up f.z) (point e d.a d.b))

def read (a b c : K) (p : Row E) :=
  a*eval e p (e.up d.u) + b*eval e p (e.up d.v) + c*eval e p (point e d.a d.b)

private theorem grouped (x : Nat → F) (a b c : K) :
    dot (fun i => lift f e (x i)) (group f e d a b c) 8 =
      read e d a b c (cubic f x) := by
  rw [group,mix_dot,limb_order,limb_order,limb_order]
  rfl

/-- The first eight words form dx, the next eight dv. The first
    evaluation in each pair is the X claim, the second the V claim. -/
def weights16 (ρ : K) (i : Nat) :=
  if i < 8 then group f e d ρ (ρ^(3:Nat)) (ρ^(5:Nat)) i
  else group f e d (ρ^(2:Nat)) (ρ^(4:Nat)) (ρ^(6:Nat)) (i-8)

def weights29 (s : Nat → F) (ρ : K) :=
  transpose f e s (weights16 f e d ρ)

def contribution (ρ : K) (dx dv : Row E) :=
  read e d ρ (ρ^(3:Nat)) (ρ^(5:Nat)) dx +
  read e d (ρ^(2:Nat)) (ρ^(4:Nat)) (ρ^(6:Nat)) dv

theorem assemble (a : Nat → F) (ρ : K) :
    dot (fun i => lift f e (a i)) (weights16 f e d ρ) 16 =
      contribution e d ρ (cubic f a) (cubic f (fun i => a (8+i))) := by
  rw [dot_total,show 16 = 8+8 from rfl,total_split,contribution,←grouped,←grouped,
    dot_total,dot_total]
  congr 1

/-- Replace the two free offset fields with the values of the 29-word
    map. None of the public weights depend on the original two fields. -/
def attach (coins s : Nat → F) : Data E :=
  { d with dx := cubic f (delta coins s), dv := cubic f (fun i => delta coins s (8+i)) }

theorem offset_dot (coins s : Nat → F) (ρ : K) :
    let q := attach f d coins s
    dot (fun i => lift f e (coins i)) (weights29 f e d s ρ) 29 =
      contribution e d ρ q.dx q.dv := by
  dsimp only
  rw [weights29,transposed,assemble]
  rfl

def view (p : Triple E) (z : K) := (eval e p.x z,eval e p.v z)

def target (y : E) (p : Triple E) (ρ : K) :=
  let claims : Seven K := ⟨e.up y,view e p (e.up d.u),view e p (e.up d.v),
    view e p (point e d.a d.b)⟩
  ev (poly claims) ρ

/-- The public query includes the original matrix contraction and the
    29-word offset contraction. Its two input blocks are x and coins. -/
def functional (x : Nat → K) (coins s : Nat → F) (ρ : K) :=
  PackedImage.packed e d x ρ +
    dot (fun i => lift f e (coins i)) (weights29 f e d s ρ) 29

/-- Extending the coordinate arrays cannot change the two extra inputs
    read by the query. The maximum seed address is 15+12 = 27. -/
theorem prefixes (x : Nat → K) (coins coins' s s' : Nat → F) (ρ : K)
    (ca : ∀ i, i < 29 → coins i = coins' i)
    (cs : ∀ i, i < 28 → s i = s' i) :
    functional f e d x coins s ρ = functional f e d x coins' s' ρ := by
  have eq (i : Nat) (hi : i < 16) : delta coins s i = delta coins' s' i := by
    rw [delta,delta,ca i (by omega)]
    apply congrArg (fun a => coins' i + a)
    apply total_congr
    intro j hj
    rw [ca (16+j) (by omega),cs (i+j) (by omega)]
  unfold functional weights29
  rw [transposed,transposed]
  apply congrArg (fun a => PackedImage.packed e d x ρ + a)
  rw [dot_total,dot_total]
  apply total_congr
  intro i hi
  rw [eq i hi]

private theorem dot_linear (x y w : Nat → K) (a b : K) (n : Nat) :
    dot (fun i => a*x i + b*y i) w n = a*dot x w n + b*dot y w n := by
  induction n with
  | zero => simp only [dot]; grind
  | succ n ih => simp only [dot,ih]; grind

/-- Joint F-linearity in the early source and the 29 base words,
    for a fixed seed, scalar and set of sites. -/
theorem linear (x y : Nat → K) (c v s : Nat → F) (ρ : K) (a b : F) :
    functional f e d (fun i => lift f e a*x i + lift f e b*y i)
      (fun i => a*c i + b*v i) s ρ =
    lift f e a * functional f e d x c s ρ + lift f e b * functional f e d y v s ρ := by
  have eq : (fun i => lift f e (a*c i + b*v i)) =
      (fun i => lift f e a * lift f e (c i) + lift f e b * lift f e (v i)) := by
    funext i
    simp only [lift,f.add,f.mul,e.add,e.mul]
  unfold functional PackedImage.packed
  rw [eq,dot_linear,dot_linear]
  grind

theorem subtract (y : E) (p : Triple E) (ρ : K) :
    ev (poly (PackedImage.claimed e d y p)) ρ =
      target e d y p ρ - contribution e d ρ d.dx d.dv := by
  simp only [target,poly,view,PackedImage.claimed,PackedImage.unmask,
    ev,contribution,read,Semiring.pow_one]
  grind

/-- The reader's right-hand side contains only the pivot and the
    six masked evaluations. The source and the offset words belong
    to the left-hand side of the same linear equation. -/
theorem equivalent (x : Nat → K) (coins s : Nat → F) (y : E) (p : Triple E) (ρ : K) :
    functional f e d x coins s ρ = target e d y p ρ ↔
      PackedImage.agrees e (attach f d coins s) x y p ρ := by
  rw [functional,offset_dot,PackedImage.agrees,subtract]
  change _ ↔ PackedImage.packed e d x ρ =
    target e d y p ρ - contribution e d ρ (attach f d coins s).dx (attach f d coins s).dv
  grind

theorem bridge (x : Nat → K) (coins s : Nat → F) (y : E) (p : Triple E) (rs : List K)
    (size : 6 < rs.length) (nd : rs.Nodup)
    (ok : ∀ ρ ∈ rs, functional f e d x coins s ρ = target e d y p ρ)
    (check : Image.check e (PackedImage.query e d y) p) :
    PackedImage.exactAtAll e (attach f d coins s) x y p :=
  PackedImage.bridge e _ x y p rs size nd
    (fun ρ h => (equivalent f e d x coins s y p ρ).mp (ok ρ h)) check

end Gap.OffsetQuery

#print axioms Gap.OffsetQuery.transposed
#print axioms Gap.OffsetQuery.limb_order
#print axioms Gap.OffsetQuery.assemble
#print axioms Gap.OffsetQuery.offset_dot
#print axioms Gap.OffsetQuery.prefixes
#print axioms Gap.OffsetQuery.linear
#print axioms Gap.OffsetQuery.subtract
#print axioms Gap.OffsetQuery.equivalent
#print axioms Gap.OffsetQuery.bridge
