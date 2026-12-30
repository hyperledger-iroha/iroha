import FastpqDeployTapeRebase

/-! A block displaces the cursor by the exact sum of gaps and pointer
runs. A successful block has no writes outside that half-open interval.
Each internal edge must start at the preceding block's final cursor. The
interval check lets the kernel skip expansion of unrelated pointer runs. -/

-- Rust: crates/iroha_primitives/src/numeric.rs::impl SerializePayload for Quantity {
namespace Fastpq.Security.DeployTapeRebase
set_option maxRecDepth 8192

def writes : Nat → Nat → Nat → List Nat
  | 0,_,_ => []
  | f+1,x,a => match instruction x with
    | none => []
    | some s =>
      ((List.range s.count).map fun i => a+i*(s.skip+8)) ++
        writes f s.tail (a+s.count*(s.skip+8)+s.gap)

def Inside (a b : Nat) (xs : List Nat) :=
  a ≤ b ∧ ∀ p ∈ xs, a ≤ p ∧ p < b

theorem bounded {f x a b : Nat} (h : span f x a = some b) :
    Inside a b (writes f x a) := by
  induction f generalizing a x with
  | zero =>
    simp [span] at h
    simp [Inside,writes,h]
  | succ f ih =>
    rw [span] at h
    rw [writes]
    cases step : instruction x with
    | none => simp [step] at h
    | some s =>
      simp only [step] at h
      obtain ⟨le,members⟩ := ih h
      refine ⟨by omega,fun p hit => ?_⟩
      rcases List.mem_append.mp hit with head | tail
      · obtain ⟨i,hi,rfl⟩ := List.mem_map.mp head
        have below := Nat.mul_lt_mul_of_pos_right (List.mem_range.mp hi)
          (show 0 < s.skip+8 by omega)
        omega
      · have := members p tail
        omega

inductive Code where
  | block (fuel bytes : Nat)
  | seq (first second : Code)

def execute : Code → Nat → Option (Nat × List Nat)
  | .block f x,a => (span f x a).map (fun stop => (stop,writes f x a))
  | .seq l r,a => do
    let (b,left) ← execute l a
    let (c,right) ← execute r b
    some (c,left++right)

theorem interval {p : Code} {a c : Nat} {xs : List Nat}
    (h : execute p a = some (c,xs)) : Inside a c xs := by
  induction p generalizing a c xs with
  | block f x =>
    cases val : span f x a with
    | none => simp [execute,val] at h
    | some b =>
      simp only [execute,val,Option.map_some,Option.some.injEq,Prod.mk.injEq] at h
      rcases h with ⟨rfl,rfl⟩
      exact bounded val
  | seq l r ih jh =>
    cases vl : execute l a with
    | none => simp [execute,vl] at h
    | some v =>
      obtain ⟨b,ys⟩ := v
      cases vr : execute r b with
      | none => simp [execute,vl,vr] at h
      | some w =>
        obtain ⟨z,zs⟩ := w
        simp [execute,vl,vr] at h
        rcases h with ⟨rfl,rfl⟩
        obtain ⟨ab,left⟩ := ih vl
        obtain ⟨bc,right⟩ := jh vr
        refine ⟨Nat.le_trans ab bc,fun p hit => ?_⟩
        rcases List.mem_append.mp hit with h | h
        · have := left p h
          omega
        · have := right p h
          omega

structure Block where
  code : Code
  start : Nat
  stop : Nat
  addresses : List Nat
  valid : execute code start = some (stop,addresses)

def single {f x a b : Nat} (h : span f x a = some b) : Block :=
  ⟨.block f x,a,b,writes f x a,by simp [execute,h]⟩

def join (l r : Block) (adjacent : l.stop = r.start) : Block :=
  ⟨.seq l.code r.code,l.start,r.stop,l.addresses++r.addresses,by
    simp [execute,l.valid,adjacent,r.valid]⟩

theorem outside (p : Block) (slots : List Nat)
    (off : slots.all (fun x => decide (x < p.start ∨ p.stop ≤ x)) = true) :
    p.addresses.filter (fun a => slots.contains a) = [] := by
  have bounds := (interval p.valid).2
  apply List.eq_nil_iff_forall_not_mem.mpr
  intro x h
  obtain ⟨mem,hit⟩ := List.mem_filter.mp h
  have one := of_decide_eq_true (List.all_eq_true.mp off x (List.contains_iff_mem.mp hit))
  have two := bounds x mem
  omega

#print axioms bounded
#print axioms interval
#print axioms single
#print axioms join
#print axioms outside
end Fastpq.Security.DeployTapeRebase
