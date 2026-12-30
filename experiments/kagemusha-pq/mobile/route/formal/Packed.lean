import TerminalJoint

/-!
A latent tape with eight extra words. In each short round its last
word is the unused eighth coefficient's mask. The public tape adds
that mask to the first coefficient and omits the last word.
-/
namespace Route.Packed
open Terminal Terminal.Joint Setup Lean.Grind RankTwo.Transpose.DegreeCount
open scoped Classical

variable {E F : Type} [Field E] [Field F]

def small : Vec E 8 → Vec E 7 × E
  | (a,b,c,d,e,f,g,h,_) => ((a+h,b,c,d,e,f,g,PUnit.unit),h)

def large : Vec E 7 × E → Vec E 8
  | ((a,b,c,d,e,f,g,_),h) => (a-h,b,c,d,e,f,g,h,PUnit.unit)

theorem undo (x : Vec E 8) : large (small x) = x := by
  obtain ⟨a,b,c,d,e,f,g,h,⟨⟩⟩ := x
  simp only [large,small]
  have e1 : a+h-h=a := by grind
  rw [e1]

theorem redo (x : Vec E 7 × E) : small (large x) = x := by
  obtain ⟨⟨a,b,c,d,e,f,g,⟨⟩⟩,h⟩ := x
  simp only [large,small]
  have e1 : a-h+h=a := by grind
  rw [e1]

abbrev Short (E : Type) (n : Nat) := Vec (Vec E 7) n × Weighted.Tape E 8 7

def project : (n : Nat) → Weighted.Tape E 8 (7+n) → Short E n × Vec E n
  | 0, x => ((PUnit.unit,x),PUnit.unit)
  | n+1, (x,xs) =>
    let p := small x
    let y := project n xs
    (((p.1,y.1.1),y.1.2),(p.2,y.2))

def expand : (n : Nat) → Short E n × Vec E n → Weighted.Tape E 8 (7+n)
  | 0, ((_,x),_) => x
  | n+1, (((x,xs),last),(h,hs)) => (large (x,h),expand n ((xs,last),hs))

private theorem join_pair {A B : Type} (x : A × B) : (x.1,x.2) = x := rfl

theorem invert (n : Nat) (x : Weighted.Tape E 8 (7+n)) :
    expand n (project n x) = x := by
  induction n with
  | zero => rfl
  | succ n ih =>
    obtain ⟨a,b⟩ := x
    simp only [project,expand,join_pair,undo,ih]

theorem restore (n : Nat) (x : Short E n × Vec E n) :
    project n (expand n x) = x := by
  induction n with
  | zero => obtain ⟨⟨⟨⟩,t⟩,⟨⟩⟩ := x; rfl
  | succ n ih =>
    obtain ⟨⟨⟨a,b⟩,t⟩,⟨h,s⟩⟩ := x
    simp only [project,expand,redo,ih]


/-- What the routed challenger sees for one shortened row. -/
def padded (x : Vec E 8) := large ((small x).1,0)

theorem short_row (q a b c d f g h x : E) :
    padded (q+a,c,d,f,g,h,x,0+b,PUnit.unit) =
        (q+(a+b),c,d,f,g,h,x,0,PUnit.unit) := by
  simp only [padded,small,large]
  have eq : q+a+(0+b)-0=q+(a+b) := by grind
  rw [eq]
  rfl

/-- Transform an arbitrary challenge policy so that it only sees
    actual public rows. The last seven rounds need no adaptation. -/
def policy : (n : Nat) → Weighted.Coins E 8 (7+n) → Weighted.Coins E 8 (7+n)
  | 0, c => c
  | n+1, .draw next more =>
      .draw (fun x => next (padded x)) (fun x => policy n (more (padded x)))

def zeros : (n : Nat) → Vec E n
  | 0 => PUnit.unit
  | n+1 => (0,zeros n)

theorem same_draws (n : Nat) (c : Weighted.Coins E 8 (7+n))
    (u : Short E n) (h : Vec E n) :
    Weighted.points 8 (7+n) (policy n c) (expand n (u,h)) =
    Weighted.points 8 (7+n) c (expand n (u,zeros n)) := by
  induction n with
  | zero =>
    obtain ⟨⟨⟩,v⟩ := u
    cases h
    rfl
  | succ n ih =>
    obtain ⟨⟨a,b⟩,v⟩ := u
    obtain ⟨x,s⟩ := h
    cases c with
    | draw next more =>
      change (next (padded (large (a,x))),
        Weighted.points 8 (7+n) (policy n (more (padded (large (a,x)))))
          (expand n ((b,v),s))) = (next (large (a,0)),
        Weighted.points 8 (7+n) (more (large (a,0))) (expand n ((b,v),zeros n)))
      simp only [padded,redo,ih]

abbrev Visible (E : Type) := Short E 8 × Vec E 53

def visible (o : Outer E) : Visible E := ((project 8 o.1).1,o.2)
def extra (o : Outer E) := (project 8 o.1).2
def latent (v : Visible E) (x : Vec E 8) : Outer E := (expand 8 (v.1,x),v.2)

theorem partition (o : Outer E) (v : Visible E) (x : Vec E 8) :
    o = latent v x ↔ visible o = v ∧ extra o = x := by
  constructor
  · rintro rfl
    simp only [latent,visible,extra,restore,and_self]
  · rintro ⟨rfl,rfl⟩
    simp only [latent,visible,extra,join_pair,invert]

private def mass {I : Type} (xs : List I) (f : I → Nat) := (xs.map f).sum

private theorem mass_const {I : Type} (xs : List I) (c : Nat) :
    mass xs (fun _ => c) = xs.length*c := by
  induction xs with
  | nil => simp [mass]
  | cons x xs ih =>
    unfold mass at *
    simp only [List.map_cons,List.sum_cons,List.length_cons,ih]
    rw [Nat.succ_mul,Nat.add_comm]

private theorem parts {A I : Type} (xs : List A) (ys : List I)
    (test : A → Prop) (label : A → I) (nd : ys.Nodup) (full : ∀ i, i ∈ ys) :
    xs.countP (fun a => decide (test a)) =
      mass ys (fun i => xs.countP (fun a => decide (test a ∧ label a = i))) := by
  have isolate (x : I) (g : I → Nat) :
      mass ys (fun i => g i + if x=i then 1 else 0) = mass ys g + 1 := by
    have aux (l : List I) : mass l (fun i => g i + if x=i then 1 else 0) =
        mass l g + l.count x := by
      induction l with
      | nil => simp [mass]
      | cons y l ih =>
        unfold mass at *
        simp only [List.map_cons,List.sum_cons,List.count_cons,ih]
        by_cases h : x=y
        · subst y; simp; omega
        · rw [if_neg h,if_neg (mt beq_iff_eq.mp (Ne.symm h))]
          omega
    rw [aux,nd.count,if_pos (full x)]
  induction xs with
  | nil => simp [mass_const]
  | cons a xs ih =>
    simp only [List.countP_cons,ih,decide_eq_true_eq]
    by_cases h : test a
    · simp only [h,true_and,if_true]
      exact (isolate (label a) _).symm
    · simp [h]

variable (d : Alphabet F) (e : Alphabet E) (B : Coordinates F E)
variable (P : Prefix E) (w : Private E)

noncomputable def released (samples : List (Sample F E)) (v : Visible E) (t : Inner E) :=
  samples.countP (fun s =>
    let r := generate B P w s
    @decide (P.keep r.1 r.2 ∧ visible r.1 = v ∧ r.2 = t) (Classical.propDecidable _))

theorem aggregate (samples : List (Sample F E)) (v : Visible E) (t : Inner E) :
    released B P w samples v t =
      mass (grid e 8) (fun x => count B P w samples (latent v x) t) := by
  refine Eq.trans (parts samples (grid e 8)
    (fun s => let r := generate B P w s
              P.keep r.1 r.2 ∧ visible r.1 = v ∧ r.2 = t)
    (fun s => extra (generate B P w s).1) (grid_once e 8) (grid_all e 8)) ?_
  apply congrArg (mass (grid e 8))
  funext x
  unfold count
  apply congrArg (fun f => samples.countP f)
  funext s
  apply Bool.eq_iff_iff.mpr
  simp only [decide_eq_true_eq]
  generalize generate B P w s = r
  obtain ⟨a,b⟩ := r
  simp only [Prod.mk.injEq,partition]
  have h := partition a v x
  grind

theorem equal (samples other : List (Sample F E)) (w' : Private E)
    (a : UniformAtPrefix d samples) (b : UniformAtPrefix d other)
    (ok : Valid B P) (v : Visible E) (t : Inner E) (alphabet : Alphabet E) :
    released B P w samples v t = released B P w' other v t := by
  rw [aggregate alphabet,aggregate alphabet B P w']
  exact congrArg (mass _) (funext fun x => independent d B P w samples other a b ok w' (latent v x) t)

theorem cardinality (samples : List (Sample F E)) (v : Visible E) (t : Inner E)
    (a : UniformAtPrefix d samples) (ok : Valid B P)
    (all : ∀ x, P.keep (latent v x) t) (alphabet : Alphabet E)
    (quadratic : q alphabet = q d ^ 2) :
    released B P w samples v t = q d ^ 30 := by
  rw [aggregate alphabet]
  have step (x : Vec E 8) :
      count B P w samples (latent v x) t = q d ^ 14 := by
    rw [joint d B P w samples a ok,if_pos (all x)]
  simp only [step,mass_const,grid_size,quadratic,← Nat.pow_mul,← Nat.pow_add]

end Route.Packed

#print axioms Route.Packed.undo
#print axioms Route.Packed.redo
#print axioms Route.Packed.invert
#print axioms Route.Packed.restore
#print axioms Route.Packed.partition
#print axioms Route.Packed.aggregate
#print axioms Route.Packed.equal
#print axioms Route.Packed.cardinality

#print axioms Route.Packed.short_row
#print axioms Route.Packed.same_draws
