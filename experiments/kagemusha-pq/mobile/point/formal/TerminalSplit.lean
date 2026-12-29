import TerminalFibers

/-!
Each fresh base-field mask adds to its own slot. It subtracts from an
optional anchor of equal public weight. Multiple masks may share one
anchor. A column without an anchor has public weight zero.
-/
namespace Terminal
open Setup Lean.Grind
open scoped Classical
variable {F E : Type} [Field F] [Field E]

abbrev Slot (n : Nat) := Bits n × Option (Bits n)

def unitAt : (n : Nat) → Bits n → E → Table E n
  | 0, _, e, _ => e
  | n+1, (b,i), e, (c,j) => if b = c then unitAt n i e j else 0

theorem unitValue (n : Nat) (i j : Bits n) (e : E) :
    unitAt n i e j = if i = j then e else 0 := by
  induction n with
  | zero => cases i; cases j; simp [unitAt]
  | succ n ih =>
    obtain ⟨b,i⟩ := i
    obtain ⟨c,j⟩ := j
    by_cases h : b = c
    · subst c
      by_cases u : i = j
      · subst j; simp [unitAt,ih]
      · have ne : ((b,i) : Bits (n+1)) ≠ (b,j) := fun eq => u (congrArg Prod.snd eq)
        rw [unitAt,if_pos rfl,ih,if_neg u]; split <;> grind
    · have ne : ((b,i) : Bits (n+1)) ≠ (c,j) := fun eq => h (congrArg Prod.fst eq)
      rw [unitAt,if_neg h]; split <;> grind

theorem zeroLeft (n : Nat) (g : Table E n) : dot n (fun _ => 0) g = 0 := by
  induction n with
  | zero => simp only [dot,total]; grind
  | succ n ih =>
    change dot n (fun _ => 0) (fun i => g (false,i)) +
      dot n (fun _ => 0) (fun i => g (true,i)) = _
    rw [ih,ih]
    grind

theorem dotUnit (n : Nat) (i : Bits n) (e : E) (g : Table E n) :
    dot n (unitAt n i e) g = e * g i := by
  induction n with
  | zero => cases i; rfl
  | succ n ih =>
    obtain ⟨b,i⟩ := i
    cases b
    · change dot n (unitAt n i e) (fun j => g (false,j)) +
        dot n (fun _ => 0) (fun j => g (true,j)) = _
      rw [ih,zeroLeft]; grind
    · change dot n (fun _ => 0) (fun j => g (false,j)) +
        dot n (unitAt n i e) (fun j => g (true,j)) = _
      rw [zeroLeft,ih]; grind

theorem dotSum (n : Nat) (f h g : Table E n) :
    dot n (fun i => f i + h i) g = dot n f g + dot n h g := by
  unfold dot
  rw [← total_add]
  congr 1
  funext i
  grind

def column (n : Nat) (s : Slot n) (e : E) : Table E n :=
  match s.2 with
  | none => unitAt n s.1 e
  | some a => fun i => unitAt n s.1 e i + unitAt n a (-e) i

def matched (n : Nat) (g : Table E n) (s : Slot n) : Prop :=
  match s.2 with
  | none => g s.1 = 0
  | some a => g s.1 = g a

theorem balanced (n : Nat) (g : Table E n) (s : Slot n) (e : E)
    (h : matched n g s) : dot n (column n s e) g = 0 := by
  obtain ⟨i,b⟩ := s
  cases b with
  | none => simp only [matched,column,dotUnit] at *; grind
  | some a =>
    simp only [matched,column] at *
    rw [dotSum,dotUnit,dotUnit]
    grind

theorem distribute (n : Nat) (s : Slot n) (x y : E) (i : Bits n) :
    column n s (x+y) i = column n s x i + column n s y i := by
  obtain ⟨a,b⟩ := s
  cases b <;> simp only [column,unitValue] <;> grind

def compatible (n : Nat) (g : Table E n) : (m : Nat) → Vec (Slot n) m → Prop
  | 0, _ => True
  | m+1, (s,p) => matched n g s ∧ compatible n g m p

def patch (up : F → E) (n : Nat) :
    (m : Nat) → Vec (Slot n) m → Vec F m → Table E n
  | 0, _, _, _ => 0
  | m+1, (s,p), (u,z), i => column n s (up u) i + patch up n m p z i

omit [Field F] in
theorem nullPatch (up : F → E) (n m : Nat) (s : Vec (Slot n) m)
    (g : Table E n) (z : Vec F m) (ok : compatible n g m s) :
    dot n (patch up n m s z) g = 0 := by
  induction m with
  | zero => exact zeroLeft n g
  | succ m ih =>
    obtain ⟨slot,s⟩ := s
    obtain ⟨u,z⟩ := z
    rw [compatible] at ok
    change dot n (fun i => column n slot (up u) i + patch up n m s z i) g = _
    rw [dotSum,balanced _ _ _ _ ok.1,ih _ _ ok.2]
    grind

theorem additivePatch (up : F → E) (h : ∀ a b, up (a+b) = up a + up b)
    (n m : Nat) (s : Vec (Slot n) m) (u v : Vec F m) (i : Bits n) :
    patch up n m s (addV m u v) i = patch up n m s u i + patch up n m s v i := by
  induction m with
  | zero => simp only [patch]; grind
  | succ m ih =>
    cases s; cases u; cases v
    simp only [addV,patch,h,distribute,ih]
    grind

def encoded (up : F → E) (n m : Nat) (s : Vec (Slot n) m) (f : Table E n) (z : Vec F m) :
    Table E n := fun i => patch up n m s z i + f i

omit [Field F] in
theorem preserve (up : F → E) (n m : Nat) (s : Vec (Slot n) m)
    (f g : Table E n) (z : Vec F m) (ok : compatible n g m s) :
    dot n (encoded up n m s f z) g = dot n f g := by
  unfold encoded
  rw [dotSum,nullPatch _ _ _ _ _ _ ok]
  grind

omit [Field F] in
/-- Exact reduction of the original padded dot product. -/
theorem encoded20 (up : F → E) (s : Vec (Slot 20) 92)
    (f g : Table E 20) (z : Vec F 92) (r : Vec E 19) (t : E)
    (weights : compatible 20 g 92 s) (ok : admissible 19 g r) :
    reader 19 g (dot 20 f g) (emit 19 (encoded up 20 92 s f z) g r) r t =
      mle 20 (encoded up 20 92 s f z) (plus 1 19 r (t,PUnit.unit)) := by
  rw [← preserve up 20 92 s f g z weights]
  exact terminal20 _ _ _ _ ok

#print axioms unitValue
#print axioms zeroLeft
#print axioms dotUnit
#print axioms dotSum
#print axioms balanced
#print axioms distribute
#print axioms nullPatch
#print axioms additivePatch
#print axioms preserve
#print axioms encoded20
end Terminal
