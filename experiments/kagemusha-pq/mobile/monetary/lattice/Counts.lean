import Std

/-!
A finite counting argument for the commitment only. It permits a
different payload for each matrix. All coordinates of the blinder
are freshly uniform after choosing that payload.
-/
namespace DirectCounts
open scoped Classical

variable {A B H R Y : Type}

def S (f : A → Int) : List A → Int
  | [] => 0
  | i::is => f i + S f is

theorem add (l : List A) (f g : A → Int) :
    S (fun i => f i + g i) l = S f l + S g l := by
  induction l with
  | nil => simp [S]
  | cons i is ih => rw [S,ih,S,S]; omega

theorem scale (l : List A) (f : A → Int) (c : Int) :
    S (fun i => c * f i) l = c * S f l := by
  induction l with
  | nil => simp [S]
  | cons i is ih => rw [S,ih,S,Int.mul_add]

theorem const (l : List A) (c : Int) :
    S (fun _ => c) l = (l.length : Int)*c := by
  induction l with
  | nil => simp [S]
  | cons i is ih =>
    rw [S,ih,List.length_cons]
    have e : (↑(is.length+1) : Int) = ↑is.length + 1 := by omega
    rw [e,Int.add_mul,Int.one_mul,Int.add_comm]

theorem swap (l : List A) (m : List B) (f : A → B → Int) :
    S (fun i => S (f i) m) l = S (fun j => S (fun i => f i j) l) m := by
  induction l with
  | nil => simp [S,const]
  | cons i is ih => rw [S,ih]; simp only [S,add]

theorem mono (l : List A) (f g : A → Int) (h : ∀ i ∈ l, f i ≤ g i) :
    S f l ≤ S g l := by
  induction l with
  | nil => simp [S]
  | cons i is ih =>
    rw [S,S]
    rw [List.forall_mem_cons] at h
    specialize ih h.2
    omega

noncomputable def eq (a b : A) : Int := if a = b then 1 else 0

theorem test (l : List A) (d : l.Nodup) (a : A) (f : A → Int) :
    S (fun i => f i * eq a i) l = if a ∈ l then f a else 0 := by
  induction l with
  | nil => simp [S]
  | cons i is ih =>
    rw [List.nodup_cons] at d
    rw [S,ih d.2]
    by_cases e : a = i
    · subst a; simp [eq,d.1]
    · simp [eq,e]

theorem mass (l : List A) (d : l.Nodup) (a : A) (h : a ∈ l) :
    S (eq a) l = 1 := by
  simpa [h] using test l d a (fun _ => 1)

variable (hs : List H) (rs : List R) (ys : List Y) (g : H → R → Y)
noncomputable def collisions (h : H) (r : R) (s : R) := eq (g h r) (g h s)
noncomputable def f (h : H) (y : Y) := S (fun r => eq (g h r) y) rs

theorem total (dy : ys.Nodup) (complete : ∀ y, y ∈ ys) (h : H) :
    S (f rs g h) ys = rs.length := by
  unfold f
  rw [swap ys rs (fun y r => eq (g h r) y)]
  simp only [mass ys dy _ (complete _),const,Int.mul_one]

theorem second (dy : ys.Nodup) (complete : ∀ y, y ∈ ys) (h : H) :
    S (fun y => f rs g h y * f rs g h y) ys =
      S (fun s => S (fun r => collisions g h r s) rs) rs := by
  calc
    _ = S (fun y => S (fun s => f rs g h y * eq (g h s) y) rs) ys := by
      simp only [scale,f]
    _ = _ := by
      rw [swap ys rs (fun y s => f rs g h y * eq (g h s) y)]
      simp only [test ys dy _ (f rs g h),complete,if_true]
      rfl

/-- Average pair collision condition, with payload allowed to depend on h.
    The shift common to all blinders at one h cancels in each collision. -/
def Universal := ∀ r ∈ rs, ∀ s ∈ rs, r ≠ s →
  (ys.length : Int) * S (fun h => collisions g h r s) hs ≤ hs.length

theorem secondBound (dr : rs.Nodup) (dy : ys.Nodup) (complete : ∀ y, y ∈ ys)
    (u : Universal hs rs ys g) :
    (ys.length : Int) * S (fun h => S (fun y => f rs g h y * f rs g h y) ys) hs ≤
    (rs.length : Int)*((hs.length : Int)*ys.length + (rs.length : Int)*hs.length) := by
  have each (s : R) (hs' : s ∈ rs) (r : R) (hr : r ∈ rs) :
      (ys.length : Int) * S (fun h => collisions g h r s) hs ≤
        (hs.length : Int)*ys.length * eq s r + hs.length := by
    by_cases e : r = s
    · subst r; simp [collisions,eq,const,Int.mul_comm]; omega
    · simpa [eq,Ne.symm e] using u r hr s hs' e
  have middle (s : R) (hs' : s ∈ rs) :
      (ys.length : Int) * S (fun h => S (fun r => collisions g h r s) rs) hs ≤
        (hs.length : Int)*ys.length + (rs.length : Int)*hs.length := by
    have m := mono rs _ _ (each s hs')
    rw [scale,add,scale,mass rs dr s hs',Int.mul_one,const] at m
    rw [swap hs rs (fun h r => collisions g h r s)]
    exact m
  simp only [second rs ys g dy complete]
  have all := mono rs _ _ middle
  rw [scale,const] at all
  rw [swap hs rs (fun h s => S (fun r => collisions g h r s) rs)]
  exact all

#print axioms total
#print axioms second
#print axioms secondBound
end DirectCounts
