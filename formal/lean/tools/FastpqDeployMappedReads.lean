import FastpqDeployMapped

/-! Substitute the mapped bytes of the six diagnostic constants for
the Dalek machine's normalized literal table. The region checks stay
in place: an absent byte never becomes an initialized byte merely
because the surrounding image contains data. -/
namespace Fastpq.Security.DeployMapped
open DeployDalekMachine (Mem State literals store)
open WideStack (Stack get)
open NoritoProof (Bytes)
set_option maxRecDepth 12000

def Literals (slide : Nat) (m : Stack) : Prop :=
  ∀ pair ∈ literals, get m (slide+pair.1) pair.2.length = pair.2

/-- The normalized private frame has priority over the literal ranges.
Only a hit on an actual range reads the slid virtual address. -/
def read (slide : Nat) (m : Stack) (frame : Mem) (a : Nat) : Option UInt8 :=
  if a < frame.size then frame[a]?.join else
    literals.findSome? fun (p,b) =>
      if p ≤ a ∧ a < p+b.length then some (m (slide+a)) else none

def bytes (slide : Nat) (m : Stack) (frame : Mem) (p count : Nat) : Bytes :=
  (List.range count).map fun i => (read slide m frame (p+i)).getD 0

def load (slide : Nat) (m : Stack) (frame : Mem) (p width : Nat) : Nat × Bool :=
  (List.range width).foldl (fun (x,b) i =>
    let t := read slide m frame (p+i)
    (x + ((t.getD 0).toNat <<< (8*i)), b && t.isSome)) (0,true)

def access (slide : Nat) (m : Stack) (s : State) (ld : Bool) (p width i : Nat) :=
  if ld then
    let (x,ok) := load slide m s.mem p width
    if width = 16 then (s.check ok).vec i x else (s.check ok).put i x
  else
    let x := if width = 16 then s.v i else s.x i
    {s with mem := store s.mem p width x, ok := s.ok && p+width ≤ s.mem.size}

variable {slide : Nat} {m t : Stack}

theorem lookup {p : Nat} {b : Bytes} (h : get m (slide+p) b.length = b) (a : Nat) :
    (if p ≤ a ∧ a < p+b.length then some (m (slide+a)) else none) =
    (if p ≤ a then b[a-p]? else none) := by
  split
  · rename_i inside
    simp only [inside.1,↓reduceIte]
    rw [← h]
    rw [List.getElem?_eq_getElem (by simp only [WideStack.get,List.length_map,List.length_range];omega)]
    simp only [WideStack.get,List.getElem_map,List.getElem_range,show slide+p+(a-p) = slide+a by omega]
  · split
    · rw [List.getElem?_eq_none (by omega)]
    · rfl

theorem scan (ls : List (Nat × Bytes)) (h : ∀ b ∈ ls, get m (slide+b.1) b.2.length = b.2)
    (a : Nat) :
    (ls.findSome? fun (p,b) => if p ≤ a ∧ a < p+b.length then some (m (slide+a)) else none) =
    (ls.findSome? fun (p,b) => if p ≤ a then b[a-p]? else none) := by
  induction ls with
  | nil => rfl
  | cons pair rest ih =>
    rcases pair with ⟨p,b⟩
    obtain ⟨first,more⟩ := List.forall_mem_cons.mp h
    simp only [List.findSome?_cons,lookup (p:=p) (b:=b) first,ih more]

theorem Literals.read_eq (h : Literals slide m) : read slide m = DeployDalekMachine.read := by
  funext frame a
  rw [read,DeployDalekMachine.read,scan literals h a]

theorem Literals.bytes_eq (h : Literals slide m) : bytes slide m = DeployDalekMachine.bytes := by
  funext frame p count
  rw [bytes,h.read_eq,DeployDalekMachine.bytes]

theorem Literals.load_eq (h : Literals slide m) : load slide m = DeployDalekMachine.load := by
  funext frame p width
  rw [load,h.read_eq,DeployDalekMachine.load]

theorem Literals.access_eq (h : Literals slide m) : access slide m = DeployDalekMachine.access := by
  funext s ld p width i
  rw [access,h.load_eq,DeployDalekMachine.access]

theorem covered :
    ∀ b ∈ literals, 0x100000000 ≤ b.1 ∧ b.1+b.2.length ≤ 0x117980000 := by decide

theorem Literals.kept (h : Literals slide m)
    (eq : ∀ i, slide+0x100000000 ≤ i → i < slide+0x118d08000 → t i = m i) :
    Literals slide t := by
  intro b hit
  obtain ⟨lo,hi⟩ := covered b hit
  refine Eq.trans ?_ (h b hit)
  apply List.map_congr_left
  intro i hi'
  have := List.mem_range.mp hi'
  exact eq _ (by omega) (by omega)

#print axioms lookup
#print axioms scan
#print axioms Literals.read_eq
#print axioms Literals.bytes_eq
#print axioms Literals.load_eq
#print axioms Literals.access_eq
#print axioms covered
#print axioms Literals.kept
end Fastpq.Security.DeployMapped
