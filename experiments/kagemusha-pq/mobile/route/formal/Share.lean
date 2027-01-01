import OffsetQuery

/-!
Splitting the offset into fixed private words A and a public shift D.
L and R are private pads. The recipient uses l and r instead. All four
pads are modeled by arbitrary cubics over E, including cubics with
base-field coefficients. No assumption on the distribution of the
shift or seed enters these identities.

In particular the statements do not identify a source or a share
from a seal. Statements involving x and A are conditional on using
one fixed x and A throughout.
-/
namespace Gap.Share
open Lean.Grind
open Common (Extension Row eval monic)
open CubicMap (add applyMap)
open Image (Query Triple divisor sub packet)
open OffsetQuery (cubic delta functional weights29 target)
variable {F E K : Type} [Field F] [Field E] [Field K]

def plus (A D : Nat → F) : Nat → F := fun i => A i + D i

private theorem total_add (x y : Nat → F) (n : Nat) :
    total (fun i => x i + y i) n = total x n + total y n := by
  induction n with
  | zero => simp only [total]; grind
  | succ n ih => simp only [total,ih]; grind

theorem delta_add (A D s : Nat → F) (i : Nat) :
    delta (plus A D) s i = delta A s i + delta D s i := by
  have h : (fun j => plus A D (16+j)*s (i+j)) =
      (fun j => A (16+j)*s (i+j) + D (16+j)*s (i+j)) := by
    funext j
    unfold plus
    grind
  unfold delta
  rw [h,total_add,plus]
  grind

variable (f : Extension F E) (e : Extension E K) (q : Query E)

/-- The two free cubics retain the original low-limb-first packing. -/
def dx (A s : Nat → F) := cubic f (delta A s)
def dv (A s : Nat → F) := cubic f (fun i => delta A s (8+i))

theorem free_add (A D s : Nat → F) :
    dx f (plus A D) s = add (dx f A s) (dx f D s) ∧
    dv f (plus A D) s = add (dv f A s) (dv f D s) := by
  simp only [dx,dv,cubic,OffsetQuery.limb,delta_add,f.add,add,Prod.mk.injEq]
  grind

/-- The induced translation of the dependent cubic, reduced modulo
    the same monic modulus for both shares. -/
def induced (x v : Row E) :=
  sub (applyMap (divisor e q) q.scale x) (applyMap (divisor e q) q.step v)

private theorem apply_add (m w x y : Row E) :
    applyMap m w (add x y) = add (applyMap m w x) (applyMap m w y) := by
  simp only [applyMap,add,CubicMap.scaled,CubicMap.zero,Prod.mk.injEq]
  grind

theorem induced_add (x v y w : Row E) :
    induced e q (add x y) (add v w) = add (induced e q x v) (induced e q y w) := by
  unfold induced
  rw [apply_add,apply_add]
  simp only [add,sub,Prod.mk.injEq]
  grind

/-- The source image with private pads removed and the total shift applied. -/
def image (L R : Row E) (A D s : Nat → F) (c : Triple E) :=
  packet e q L R (dx f (plus A D) s) (dv f (plus A D) s) c

/-- The surrogate applies only the private share and inserts the
    recipient's publicly known pads. Its source need not be valid. -/
def surrogate (L R l r : Row E) (A s : Nat → F) (c : Triple E) : Triple E :=
  let z := packet e q L R (dx f A s) (dv f A s) c
  ⟨z.x, add z.u l, add z.v r⟩

/-- The recipient removes the public share from a packet z. -/
def undo (l r x v : Row E) (z : Triple E) : Triple E :=
  ⟨sub z.x x,add (sub z.u (induced e q x v)) l,add (sub z.v v) r⟩

def reconstruct (l r : Row E) (D s : Nat → F) (z : Triple E) :=
  undo e q l r (dx f D s) (dv f D s) z

omit [Field E] in
private theorem ext (a b : Triple E) (hx : a.x = b.x) (hu : a.u = b.u)
    (hv : a.v = b.v) : a = b := by
  cases a
  cases b
  congr

theorem undo_packet (l r x v : Row E) (c : Triple E) :
    undo e q l r x v (packet e q l r x v c) = c := by
  apply ext <;> apply Prod.ext <;> apply Prod.ext <;>
    simp only [undo,induced,packet,add,sub] <;> grind

theorem packet_undo (l r x v : Row E) (z : Triple E) :
    packet e q l r x v (undo e q l r x v z) = z := by
  apply ext <;> apply Prod.ext <;> apply Prod.ext <;>
    simp only [undo,induced,packet,add,sub] <;> grind

private theorem packet_u (L R x v : Row E) (c : Triple E) :
    (packet e q L R x v c).u = add (sub c.u L) (induced e q x v) := rfl

/-- The public share applied to the surrogate gives the original image
    coefficient for coefficient, including for an invalid private input. -/
theorem commute (L R l r : Row E) (A D s : Nat → F) (c : Triple E) :
    packet e q l r (dx f D s) (dv f D s) (surrogate f e q L R l r A s c) =
      image f e q L R A D s c := by
  obtain ⟨hx,hv⟩ := free_add f A D s
  unfold image
  rw [hx,hv]
  apply ext
  · simp only [surrogate,packet,add,Prod.mk.injEq]
    grind
  · rw [packet_u,packet_u,induced_add]
    simp only [surrogate,packet_u,add,sub,Prod.mk.injEq]
    grind
  · simp only [surrogate,packet,add,sub,Prod.mk.injEq]
    grind

theorem reconstruct_image (L R l r : Row E) (A D s : Nat → F) (c : Triple E) :
    reconstruct f e q l r D s (image f e q L R A D s c) = surrogate f e q L R l r A s c := by
  rw [reconstruct,←commute f e q L R l r,undo_packet]

/-- At fixed masks, the packet and the surrogate are interchangeable
    even before checking the equations. -/
theorem correspondence (L R l r : Row E) (A D s : Nat → F) (c z : Triple E) :
    reconstruct f e q l r D s z = surrogate f e q L R l r A s c ↔
    z = image f e q L R A D s c := by
  constructor
  · intro h
    have h' := congrArg (packet e q l r (dx f D s) (dv f D s)) h
    rw [reconstruct,packet_undo,commute] at h'
    exact h'
  · intro h
    rw [h,reconstruct_image]

def residual (L R : Row E) (c : Triple E) (t : K) :=
  eval e q.scale t * eval e c.x t - eval e c.u t + eval e L t -
    eval e q.step t * (eval e c.v t - eval e R t) - t^q.n * e.up q.y

def publicResidual (z : Triple E) (t : K) :=
  eval e q.scale t * eval e z.x t - eval e z.u t -
    eval e q.step t * eval e z.v t - t^q.n * e.up q.y

private theorem eval_add (x y : Row E) (t : K) :
    eval e (add x y) t = eval e x t + eval e y t := by
  simp only [add,eval,e.add]
  grind

private theorem eval_sub (x y : Row E) (t : K) :
    eval e (sub x y) t = eval e x t - eval e y t := by
  simp only [sub,eval,e.sub]
  grind

/-- Exact equality, without assuming either residual vanishes. -/
theorem packet_residual (L R x v : Row E) (c : Triple E) (t : K)
    (root : monic e (divisor e q) t = 0) :
    publicResidual e q (packet e q L R x v c) t = residual e q L R c t := by
  simp only [publicResidual,residual,packet,eval_add,eval_sub,
    CubicMap.map_eval e (divisor e q) t root]
  grind

theorem reconstruction_residual (l r : Row E) (D s : Nat → F) (z : Triple E) (t : K)
    (root : monic e (divisor e q) t = 0) :
    residual e q l r (reconstruct f e q l r D s z) t = publicResidual e q z t := by
  rw [←packet_residual e q l r (dx f D s) (dv f D s) _ t root,reconstruct,packet_undo]

theorem surrogate_residual (L R l r : Row E) (A s : Nat → F) (c : Triple E) (t : K)
    (root : monic e (divisor e q) t = 0) :
    residual e q l r (surrogate f e q L R l r A s c) t = residual e q L R c t := by
  rw [←reconstruct_image f e q L R l r A (fun _ => 0) s,reconstruction_residual _ _ _ _ _ _ _ _ _ root,
    image,packet_residual _ _ _ _ _ _ _ _ root]

theorem valid (L R l r : Row E) (A s : Nat → F) (c : Triple E) :
    Image.valid e q l r (surrogate f e q L R l r A s c) ↔ Image.valid e q L R c := by
  rw [←Image.equations e q l r (dx f (fun _ => 0) s) (dv f (fun _ => 0) s),commute,image,Image.equations]

/-- Equivalence at the same fixed original triple, shares and query.
    A verifier still needs evidence relating that triple to its source. -/
theorem guarded (diff : q.u ≠ q.v) (outside : q.b ≠ 0)
    (L R l r : Row E) (A D s : Nat → F) (c z : Triple E) :
    Image.opens e q l r (dx f D s) (dv f D s) (surrogate f e q L R l r A s c) z ↔
    Image.opens e q L R (dx f (plus A D) s) (dv f (plus A D) s) c z := by
  rw [Image.exact_image e q diff outside,Image.exact_image e q diff outside,
    valid f e q L R l r A s c,commute]
  rfl

theorem unique (L R l r : Row E) (A D s : Nat → F) (c c' z : Triple E)
    (h : reconstruct f e q l r D s z = surrogate f e q L R l r A s c)
    (h' : reconstruct f e q l r D s z = surrogate f e q L R l r A s c') : c = c' := by
  have left := (correspondence f e q L R l r A D s c z).mp h
  have right := (correspondence f e q L R l r A D s c' z).mp h'
  have both := left.symm.trans right
  unfold image at both
  have same := congrArg (undo e q L R (dx f (plus A D) s) (dv f (plus A D) s)) both
  rw [undo_packet,undo_packet] at same
  exact same

variable (d : PackedImage.Data E)

/-- The correction to the right side has 29 public coordinates. -/
def correction (D s : Nat → F) (ρ : K) :=
  dot (fun i => OffsetQuery.lift f e (D i)) (weights29 f e d s ρ) 29

def adjusted (D s : Nat → F) (y : E) (z : Triple E) (ρ : K) :=
  target e d y z ρ - correction f e d D s ρ

private theorem dot_add (x y w : Nat → K) (n : Nat) :
    dot (fun i => x i + y i) w n = dot x w n + dot y w n := by
  induction n with
  | zero => simp only [dot]; grind
  | succ n ih => simp only [dot,ih]; grind

theorem shift (x : Nat → K) (A D s : Nat → F) (ρ : K) :
    functional f e d x (plus A D) s ρ =
      functional f e d x A s ρ + correction f e d D s ρ := by
  have eq : (fun i => OffsetQuery.lift f e (plus A D i)) =
      (fun i => OffsetQuery.lift f e (A i) + OffsetQuery.lift f e (D i)) := by
    funext i
    simp only [plus,OffsetQuery.lift,f.add,e.add]
  unfold functional correction
  rw [eq,dot_add]
  grind

theorem shifted (x : Nat → K) (A D s : Nat → F) (y : E) (z : Triple E) (ρ : K) :
    functional f e d x A s ρ = adjusted f e d D s y z ρ ↔
    functional f e d x (plus A D) s ρ = target e d y z ρ := by
  rw [shift,adjusted]
  grind

/-- The private query sees A only. Its right-hand side uses D only,
    together with the public data and the packet. -/
theorem equivalent (x : Nat → K) (A D s : Nat → F) (y : E) (z : Triple E) (ρ : K) :
    functional f e d x A s ρ = adjusted f e d D s y z ρ ↔
    PackedImage.agrees e (OffsetQuery.attach f d (plus A D) s) x y z ρ := by
  rw [shifted,OffsetQuery.equivalent]

theorem bridge (x : Nat → K) (A D s : Nat → F) (y : E) (z : Triple E) (rs : List K)
    (size : 6 < rs.length) (nd : rs.Nodup)
    (ok : ∀ ρ ∈ rs, functional f e d x A s ρ = adjusted f e d D s y z ρ)
    (check : Image.check e (PackedImage.query e d y) z) :
    PackedImage.exactAtAll e (OffsetQuery.attach f d (plus A D) s) x y z :=
  OffsetQuery.bridge f e d x (plus A D) s y z rs size nd
    (fun ρ h => (shifted f e d x A D s y z ρ).mp (ok ρ h)) check

end Gap.Share

#print axioms Gap.Share.delta_add
#print axioms Gap.Share.free_add
#print axioms Gap.Share.induced_add
#print axioms Gap.Share.undo_packet
#print axioms Gap.Share.packet_undo
#print axioms Gap.Share.commute
#print axioms Gap.Share.reconstruct_image
#print axioms Gap.Share.correspondence
#print axioms Gap.Share.packet_residual
#print axioms Gap.Share.reconstruction_residual
#print axioms Gap.Share.surrogate_residual
#print axioms Gap.Share.valid
#print axioms Gap.Share.guarded
#print axioms Gap.Share.unique
#print axioms Gap.Share.shift
#print axioms Gap.Share.shifted
#print axioms Gap.Share.equivalent
#print axioms Gap.Share.bridge
