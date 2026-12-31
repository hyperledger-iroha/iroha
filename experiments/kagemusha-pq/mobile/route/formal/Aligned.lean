import JointView

/-!
Stability of the adaptive point transcript in the finite table model.
The low coordinates come first. Vary one aligned block of 32 entries
with zero public weight. Given the target transcript, any substitution
with the same low fold preserves the entire transcript event.
-/
namespace Route.Aligned
open Terminal Terminal.Joint Setup Lean.Grind Gap.BlockMask
open Route.Packed Route.Transcript Route.JointView
open scoped Classical
variable {F E K : Type} [Field F] [Field E] [Field K]

def place : (k : Nat) → Bits k → Bits 15 → Bits (1+(14+k))
  | 0, _, j => j
  | k+1, (b,i), j => (b,place k i j)

def lowDraws : (k : Nat) → Vec E (14+k) → Vec E k
  | 0, _ => PUnit.unit
  | k+1, (r,t) => (r,lowDraws k t)

private theorem splitAt (k : Nat) (i : Bits (1+(14+k))) :
    ∃ l j, i = place k l j := by
  induction k with
  | zero => exact ⟨PUnit.unit,i,rfl⟩
  | succ k ih =>
    obtain ⟨b,i⟩ := i
    obtain ⟨l,j,rfl⟩ := ih i
    exact ⟨(b,l),j,rfl⟩

def row (k : Nat) (f : Table E (1+(14+k))) (h : Bits 15) : Table E k :=
  fun i => f (place k i h)

private theorem rowStep (k : Nat) (f : Table E (1+(14+(k+1)))) (h : Bits 15)
    (r : E) (xs : Vec E k) :
    mle k (row k (fold (1+(14+k)) r f) h) xs = mle (k+1) (row (k+1) f h) (r,xs) :=
  fold_mle k r (row (k+1) f h) xs

private theorem samePacket (k : Nat) (g f u : Table E (1+(14+(k+1)))) (h : Bits 15)
    (zero : ∀ l, row (k+1) g h l = 0)
    (out : ∀ j, j ≠ h → row (k+1) f j = row (k+1) u j) :
    packet (1+(14+k)) f g = packet (1+(14+k)) u g := by
  apply Prod.ext
  · change first (1+(14+k)) f g = first (1+(14+k)) u g
    unfold first
    apply congrArg (total _)
    funext i
    obtain ⟨l,j,rfl⟩ := splitAt k i
    by_cases eq : j = h
    · subst j
      have z : g (false,place k l h) = 0 := zero (false,l)
      rw [z]
      grind
    · have e : f (false,place k l j) = u (false,place k l j) :=
        congrFun (out j eq) (false,l)
      rw [e]
  · change second (1+(14+k)) f g = second (1+(14+k)) u g
    unfold second
    apply congrArg (total _)
    funext i
    obtain ⟨l,j,rfl⟩ := splitAt k i
    by_cases eq : j = h
    · subst j
      have z : ∀ b, g (b,place k l h) = 0 := fun b => zero (b,l)
      rw [z,z]
      grind
    · have e : ∀ b, f (b,place k l j) = u (b,place k l j) :=
        fun b => congrFun (out j eq) (b,l)
      rw [e,e]

theorem unchanged (k : Nat) (g f u : Table E (1+(14+k))) (h : Bits 15)
    (r : Vec E (14+k)) (zero : ∀ l, row k g h l = 0)
    (out : ∀ j, j ≠ h → row k f j = row k u j)
    (eq : mle k (row k f h) (lowDraws k r) = mle k (row k u h) (lowDraws k r)) :
    emit (14+k) f g r = emit (14+k) u g r := by
  induction k with
  | zero =>
    have ext : f = u := by
      funext i
      by_cases e : i = h
      · subst i
        simp only [mle,dot,total,chi,row,place,Semiring.mul_one] at eq
        exact eq
      · exact congrFun (out i e) PUnit.unit
    rw [ext]
  | succ k ih =>
    obtain ⟨x,t⟩ := r
    change emit ((14+k)+1) f g (x,t) = emit ((14+k)+1) u g (x,t)
    rw [emit,emit,samePacket k g f u h zero out]
    refine congrArg (fun y : Tape E (14+k) => (packet (1+(14+k)) u g,y)) ?_
    apply ih
    · intro i
      have z : ∀ b, g (b,place k i h) = 0 := fun b => zero (b,i)
      unfold row fold
      rw [z,z]
      grind
    · intro j ne
      funext i
      have e : ∀ b, f (b,place k i j) = u (b,place k i j) :=
        fun b => congrFun (out j ne) (b,i)
      unfold row fold
      rw [e,e]
    · rw [rowStep,rowStep]
      exact eq

theorem adaptive (g f u : Table E 20) (h : Bits 15) (coins : Coins E 19)
    (t : Inner E) (zero : ∀ l, row 5 g h l = 0)
    (out : ∀ j, j ≠ h → row 5 f j = row 5 u j)
    (eq : mle 5 (row 5 f h) (lowDraws 5 (point 19 coins t)) =
      mle 5 (row 5 u h) (lowDraws 5 (point 19 coins t))) :
    play 19 coins f g = t ↔ play 19 coins u g = t := by
  rw [consistent,consistent,unchanged 5 g f u h _ zero out eq]


def insert (slots : Fin 18 → Bits 5) (up : F → E) (p : Block F) :
    List (Fin 18) → Table E 5
  | [] => fun _ => 0
  | j::js => fun l => unitAt 5 (slots j) (up (p j)) l + insert slots up p js l

omit [Field F] in
private theorem inserted (slots : Fin 18 → Bits 5) (up : F → E) (p : Block F)
    (r : Vec E 5) (w : Nat → E) (hw : ∀ j : Fin 18, w j.val = chi 5 r (slots j))
    (js : List (Fin 18)) :
    mle 5 (insert slots up p js) r = sum js (fun j => w j.val * up (p j)) := by
  unfold mle
  induction js with
  | nil => exact zeroLeft 5 _
  | cons j js ih =>
    rw [insert,dotSum,dotUnit,ih,sum,hw j]
    grind

variable (B : Coordinates F E) (P : Prefix E) (w : Block F → Private E)
variable (v : Visible E) (t : Inner E) (b : Gap.JointMask.Vec F)
variable (a : Sample F E → Selection F E K)

def outer (s : Sample F E) (p : Block F) :=
  Weighted.release (w p).coeff (routed P).outer (w p).wires s.1

def table (s : Sample F E) (p : Block F) :=
  let m := outer P w s p
  encoded B.up 20 92 ((routed P).slots m) ((w p).table m s.1) s.2

def draws := lowDraws 5 (point 19 (P.coins (publicRow v)) t)

private theorem target (s : Sample F E) (p : Block F) :
    retained B P w v t s p ↔
      (P.keep (publicRow v) t ∧ visible (outer P w s p) = v ∧
       play 19 (P.coins (publicRow v)) (table B P w s p) (P.weights (publicRow v)) = t) := by
  let m := outer P w s p
  let z := play 19 ((routed P).coins m) (table B P w s p) ((routed P).weights m)
  change ((routed P).keep m z ∧ visible m = v ∧ z = t) ↔ _
  by_cases e : visible m = v
  · have zh : z = play 19 (P.coins (publicRow v)) (table B P w s p)
        (P.weights (publicRow v)) := by
      change play 19 (P.coins (publicRow (visible m))) _ (P.weights (publicRow (visible m))) = _
      rw [e]
    rw [← zh]
    change (P.keep (publicRow (visible m)) z ∧ visible m = v ∧ z = t) ↔ _
    rw [e]
    grind
  · exact iff_of_false (fun r => e r.2.1) (fun r => e r.2.1)

/-- A block added to the encoded table. Its baseline may depend on
    every earlier hidden word. The rank guards are still hypotheses. -/
structure Geometry (h : Bits 15) (slots : Fin 18 → Bits 5)
    (base : Sample F E → Table E 5) : Prop where
  outerFixed : ∀ s p q, outer P w s p = outer P w s q
  outside : ∀ s p q j, j ≠ h → row 5 (table B P w s p) j = row 5 (table B P w s q) j
  inside : ∀ s p, row 5 (table B P w s p) h =
    fun i => base s i + insert slots B.up p all i
  zero : ∀ l, row 5 (P.weights (publicRow v)) h l = 0
  embed : ∀ s, (a s).up = B.up
  weights : ∀ s (j : Fin 18), (a s).weights j.val = chi 5 (draws P v t) (slots j)
  guards : ∀ s p, retained B P w v t s p → (a s).valid ((a s).first (p,b))

theorem compatible {h : Bits 15} {slots : Fin 18 → Bits 5} {base : Sample F E → Table E 5}
    (g : Geometry B P w v t b a h slots base) : Compatible B P w v t b a := by
  have low (s : Sample F E) (p : Block F) :
      (a s).first (p,b) = mle 5 (insert slots B.up p all) (draws P v t) := by
    rw [inserted slots B.up p _ _ (g.weights s)]
    unfold Selection.first delta
    rw [g.embed]
  refine ⟨fun s r p => (low s p).trans (low r p).symm, ?_, g.guards⟩
  intro s p q e
  rw [target,target,g.outerFixed s p q]
  refine and_congr_right fun _ => and_congr_right fun _ => ?_
  apply adaptive _ _ _ h _ _ g.zero (g.outside s p q)
  rw [g.inside,g.inside]
  rw [low,low] at e
  unfold draws at e
  unfold mle at e ⊢
  rw [dotSum,dotSum,e]

end Route.Aligned
#print axioms Route.Aligned.adaptive
#print axioms Route.Aligned.compatible
