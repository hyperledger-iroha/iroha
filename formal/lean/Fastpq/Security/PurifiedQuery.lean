import Fastpq.Security.Workspace

/-! A single compressed query gate on a finite workspace. The address and
response character are functions of the work label only. For each address
the full oracle alphabet is used. The same compression axis is applied
before and after translation. Unoccupied fibers are free to omit. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_digest(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn tape_bytes(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(

namespace Fastpq.Security.Purified
open Std Lean.Grind Hybrid Quantum Oracle Workspace XorQuery
open CompressedCell (basis)
attribute [local instance] Semiring.natCast
noncomputable section
open scoped Classical
variable {R : Type} [CommRing R] {o : Alphabet}

/-- A cell for a binary digest or raw tape. The same scalar witnesses for
a normalized empty/uniform reflection serve every read at this address. -/
structure Device (R : Type) [CommRing R] (o : Alphabet) where
  bits : Address → Nat
  range : ∀ a, o.values a = List.range (2^bits a)
  half : R
  uniform : Address → R
  half_sq : 2*half^2 = 1
  uniform_sq : ∀ a, ((o.values a).length : R) * (uniform a)^2 = 1

def Device.axis (dev : Device R o) (a : Address) : Option Nat → R
  | none => dev.half
  | some _ => -(dev.half * dev.uniform a)

theorem Device.axisWeights (dev : Device R o) (a : Address) :
    CompressedCell.Axis o a (dev.axis a) := by
  refine ⟨dev.half_sq,?_⟩
  intro y _
  rw [axis]
  calc
    _ = (2*dev.half^2) * (((o.values a).length:R) * (dev.uniform a)^2) := by grind only
    _ = 1 := by rw [dev.half_sq,dev.uniform_sq,Semiring.one_mul]

structure Control where
  address : Nat → Address
  phase : Nat → Nat → Bool
  xor : ∀ w x y, phase w (x ^^^ y) = (phase w x ^^ phase w y)

structure Slice (R : Type) [CommRing R] (o : Alphabet) (g : Control) where
  work : Nat
  rest : Table
  fresh : g.address work ∉ rest.map Prod.fst
  amp : Option Nat → R
  live : ∃ i ∈ basis o (g.address work), amp i ≠ 0

variable {g : Control}

def Slice.addr (b : Slice R o g) := g.address b.work
def Slice.labels (b : Slice R o g) := basis o b.addr
def Slice.table (b : Slice R o g) : Option Nat → Table
  | none => b.rest
  | some y => (b.addr,y)::b.rest

def Slice.vector (b : Slice R o g) (x : Option Nat → R) : State R :=
  b.labels.map fun i => ⟨b.work,b.table i,x i⟩

def Slice.reflectCell (dev : Device R o) (b : Slice R o g) :=
  reflect b.labels (dev.axis b.addr)

def Slice.phaseInput (dev : Device R o) (b : Slice R o g) (i : Option Nat) :=
  if i.any (g.phase b.work) then -b.reflectCell dev b.amp i else b.reflectCell dev b.amp i

def Slice.before (b : Slice R o g) := b.vector b.amp
def Slice.after (dev : Device R o) (b : Slice R o g) :=
  b.vector (b.reflectCell dev (b.phaseInput dev))

/-- For the entire translated coordinate, including the empty label. -/
theorem phase_xor (dev : Device R o) (b : Slice R o g) (i : Option Nat)
    (hi : i ∈ b.labels) (v : Nat → R) :
    let value := i.getD 0
    XorQuery.walsh (dev.bits b.addr) (g.phase b.work)
      (fun k => v (k ^^^ value)) =
    if i.any (g.phase b.work) then -XorQuery.walsh (dev.bits b.addr) (g.phase b.work) v
    else XorQuery.walsh (dev.bits b.addr) (g.phase b.work) v := by
  cases i with
  | none => simp
  | some y =>
    have hy : y < 2^dev.bits b.addr := by
      simpa [Slice.labels,basis,dev.range] using hi
    exact XorQuery.xor_sign hy _ (g.xor b.work) v

/-- XorQuery.second gets the block as its only key. Save the character on
indices strictly outside its finite basis. This extension lets two different
work labels have identical amplitudes and still use different characters.
Off-basis values never enter a sum or a physical gate. -/
def Slice.extended (b : Slice R o g) : Option Nat → R
  | none => b.amp none
  | some y => if y < b.labels.length then b.amp (some y)
      else if g.phase b.work (y-b.labels.length) then 1 else 0

def Slice.block (dev : Device R o) (test : Test) (b : Slice R o g) : CellBlock R :=
  ⟨b.labels,CompressedCell.flag test b.rest b.addr,dev.axis b.addr,b.extended⟩

def readPhase (b : CellBlock R) (y : Nat) : Bool :=
  decide (b.input (some (b.xs.length+y)) = 1)

theorem extend_eq (dev : Device R o) (b : Slice R o g) (i : Option Nat)
    (hi : i ∈ b.labels) : b.extended i = b.amp i := by
  cases i with
  | none => rfl
  | some y =>
    have hy : y < 2^dev.bits b.addr := by
      simpa [Slice.labels,basis,dev.range] using hi
    have cut : y < b.labels.length := by
      simp only [Slice.labels,basis,List.length_cons,List.length_map,dev.range,List.length_range]
      omega
    exact if_pos cut

theorem Slice.norm (b : Slice R o g) (x : Option Nat → R) :
    total (b.vector x) weight = mass b.labels x := map_total _ _ _

theorem Slice.mark (b : Slice R o g) (test : Test) (x : Option Nat → R) :
    total (b.vector x) (marked test) =
      mass b.labels (part (CompressedCell.flag test b.rest b.addr) true x) := by
  rw [vector,map_total]
  unfold mass
  congr 1
  funext i
  cases i <;> simp only [marked,table,part,restrictTo,CompressedCell.flag] <;>
    split <;> simp_all <;> grind only

theorem Slice.input_norm (dev : Device R o) (test : Test) (b : Slice R o g) :
    mass (b.block dev test).xs (b.block dev test).input = total b.before weight := by
  rw [before,norm]
  exact sum_equal b.labels (fun i hi => congrArg (fun a : R => a^2) (extend_eq dev b i hi))

theorem Slice.input_flag (dev : Device R o) (test : Test) (b : Slice R o g) :
    (b.block dev test).initial = total b.before (marked test) := by
  rw [before,mark]
  unfold Block.initial mass
  apply sum_equal b.labels
  intro i hi
  simp only [block,part,restrictTo,extend_eq dev b i hi]

theorem reach {xs : List Address} {n : Nat} (h : xs.length ≤ n) : Reachable Address n xs := by
  induction n generalizing xs with
  | zero => rw [List.length_eq_zero_iff.mp (Nat.eq_zero_of_le_zero h)]; exact .initial
  | succ n ih =>
    cases xs with
    | nil => exact .query (.leaf 0 0 0) (ih (xs := []) (Nat.zero_le _)) (List.nil_sublist _)
    | cons x xs => exact .query x (ih (Nat.le_of_succ_le_succ h)) (List.Sublist.refl _)

theorem rest_bound (b : Slice R o g) {n} (h : Sparse n b.before) :
    b.rest.length ≤ n := by
  obtain ⟨i,hi,nz⟩ := b.live
  have le := h ⟨b.work,b.table i,b.amp i⟩ (List.mem_map.mpr ⟨i,hi,rfl⟩) nz
  cases i <;> simp only [Slice.table,List.length_cons] at le <;> omega

theorem Slice.located (dev : Device R o) (p : Parser o) (b : Slice R o g)
    {n} (h : Sparse n b.before) :
    Located p n (b.block dev (frontierTest p)) := by
  exact ⟨b.addr,b.rest,reach (by rw [List.length_map]; exact rest_bound b h),rfl,rfl,
    dev.axisWeights b.addr⟩

theorem Slice.sparse (dev : Device R o) (b : Slice R o g) {n} (h : Sparse n b.before) :
    Sparse (n+1) (b.after dev) := by
  intro x hx _
  obtain ⟨i,_,rfl⟩ := List.mem_map.mp hx
  have le := rest_bound b h
  cases i <;> simp only [table,List.length_cons] <;> omega

variable [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

theorem phase_eq (dev : Device R o) (test : Test) (b : Slice R o g) :
    readPhase (b.block dev test) = g.phase b.work := by
  funext y
  have ne : (0:R) ≠ 1 := by have := OrderedRing.zero_lt_one (R := R); grind
  unfold readPhase
  simp only [Slice.block,Slice.extended,Nat.not_lt.mpr (Nat.le_add_right _ _),
    if_false,Nat.add_sub_cancel_left]
  cases g.phase b.work y <;> simp [ne]

theorem Slice.output_norm (dev : Device R o) (b : Slice R o g) :
    total (b.after dev) weight = total b.before weight := by
  rw [after,norm,before,norm]
  have un : mass b.labels (dev.axis b.addr) = 1 := CompressedCell.unit (dev.axisWeights _)
  unfold reflectCell
  rw [isometry un, ←isometry un b.amp]
  unfold mass
  congr 1; funext i
  unfold phaseInput reflectCell
  split <;> grind only

theorem Slice.output_flag (dev : Device R o) (test : Test) (b : Slice R o g) :
    (second readPhase (b.block dev test)).final = total (b.after dev) (marked test) := by
  have same (i) (mem : i ∈ b.labels) : b.reflectCell dev b.extended i = b.reflectCell dev b.amp i := by
    have d : dot b.labels (dev.axis b.addr) b.extended = dot b.labels (dev.axis b.addr) b.amp :=
      sum_equal b.labels fun j hj => by rw [extend_eq dev b j hj]
    simp only [reflectCell, reflect, d, extend_eq dev b i mem]
  have e (i) (hi : i ∈ b.labels) :
      (second readPhase (b.block dev test)).input i = b.phaseInput dev i := by
    simp only [second,phase_eq,phaseInput]
    rw [← same i hi]
    rfl
  have d : dot b.labels (dev.axis b.addr) (second readPhase (b.block dev test)).input =
      dot b.labels (dev.axis b.addr) (b.phaseInput dev) :=
    sum_equal b.labels fun j hj => by rw [e j hj]
  rw [after,mark]
  unfold Block.final mass
  apply sum_equal b.labels
  intro i hi
  simp only [part,restrictTo,reflectCell,reflect,e i hi]
  change (if _ then _ - 2*dot b.labels (dev.axis b.addr)
    (second readPhase (b.block dev test)).input * _ else (0:R)) ^ 2 = _
  rw [d]
  rfl

end
end Fastpq.Security.Purified
