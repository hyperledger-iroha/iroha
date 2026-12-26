import Fastpq.Security.RawGates

/-! Appendix C.5. Transfer a physical gate at a cut to the finite program.
The obligations below concern initialization, individual steps and the final
projector. Induction composes the steps, including the other phase of the
program. No equality of executed prefixes or suffixes is needed as input. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.RawOperations
open Std Lean.Grind Hybrid RawExecution
noncomputable section
variable {R S Ω C X Y : Type} [CommRing R] {xs : List X} {ys : List Y}
  {head n tail : Nat} {i : Fin n}

theorem propagate (gate : Nat → S → S) (op : Nat → Matrix R xs xs)
    (read : Nat → S → X → R) (lo len : Nat) (s : S)
    (step : ∀ j, lo ≤ j → j < lo+len → ∀ v,
      read (j+1) (gate j v) = (op j).gate.run (read j v)) :
    read (lo+len) ((List.range' lo len).foldl (fun v j => gate j v) s) =
      (execute op (List.range' lo len)).run (read lo s) := by
  induction len generalizing lo s with
  | zero => rfl
  | succ len ih =>
    rw [List.range'_succ,List.foldl_cons,execute,show lo+(len+1) = lo+1+len by omega]
    rw [ih _ _ (fun j hl hu => step j (by omega) (by omega)),step lo (by omega) (by omega)]
    rfl

private theorem advance_fold (p : Program Ω S) (initial : Ω → S) (u : Ω) (len : Nat) :
    advance p initial len u =
      (List.range' 0 len).foldl (fun v j => p.gate j true u v) (initial u) := by
  induction len with
  | zero => rfl
  | succ len ih =>
    simp only [advance,ih,List.range'_concat,List.foldl_append,Nat.one_mul,Nat.zero_add]
    rfl

/-- The gate at a cut may change representations. A batch adds the
blank ancillary register, while a read preserves the register shape. -/
structure Frame (R C : Type) [CommRing R] (ys : List Y) where
  Before : Type
  After : Type
  input : List Before
  output : List After
  front : Front R input
  action : Bool → C → (Before → R) → After → R
  back : Back R C output ys

def Frame.value (f : Frame R C ys) (head i n tail : Nat) (c : C) (b : Bool) :=
  (f.back.run i n tail c).run (f.action b c ((f.front.run head i).run (fun _ => 1)))

/-- Three consecutive segments. The middle segment contains the edited
gate. One outer segment may be empty. -/
structure Stream (Ω S : Type) where
  initial : Ω → S
  first : Program Ω S
  body : Program Ω S
  last : Program Ω S

def Stream.start (p : Stream Ω S) (head : Nat) := advance p.first p.initial head

def Stream.stop (p : Stream Ω S) (tail : Nat) (out : Ω → S → R) (u : Ω) (s : S) :=
  out u (suffix p.last 0 tail u s)

def Stream.arrive (p : Stream Ω S) (head i : Nat) (u : Ω) :=
  advance p.body (p.start head) i u

def Stream.leave (p : Stream Ω S) (head i n : Nat) (u : Ω) (b : Bool) :=
  suffix p.body (i+1) (n-(i+1)) u (p.body.gate i b u (p.arrive head i u))

structure Basis (S : Type) (f : Frame R C ys) where
  pre : Nat → S → f.Before → R
  post : Nat → S → f.After → R

variable {f : Frame R C ys} {p : Stream Ω S} {out : Ω → S → R} {u : Ω} {c : C}

def Basis.read (a : Basis S f) (n tail : Nat) (c : C) (s : S) :=
  (f.back.finish c).gate.run (a.post (n+tail) s)

/-- Commutation at one initial state, each gate, and the terminal
projector. The layout can vary by sample and instruction number. -/
structure Steps (a : Basis S f) (p : Stream Ω S) (out : Ω → S → R) (accept : Y → Bool)
    (head : Nat) (i : Fin n) (tail : Nat) (u : Ω) (c : C) : Prop where
  initial : a.pre 0 (p.initial u) = f.front.prepare.gate.run (fun _ => 1)
  earlier : ∀ j, j < head → ∀ s,
    a.pre (j+1) (p.first.gate j true u s) =
      (f.front.earlier j).gate.run (a.pre j s)
  before : ∀ j, j < i.val → ∀ s,
    a.pre (head+(j+1)) (p.body.gate j true u s) =
      (f.front.localGate j).gate.run (a.pre (head+j) s)
  edit : ∀ b s, a.post (i.val+1) (p.body.gate i b u s) =
    f.action b c (a.pre (head+i.val) s)
  after : ∀ j, i.val < j → j < n → ∀ s,
    a.post (j+1) (p.body.gate j false u s) =
      (f.back.localGate c j).gate.run (a.post j s)
  later : ∀ j, j < tail → ∀ s,
    a.post (n+(j+1)) (p.last.gate j false u s) =
      (f.back.later c j).gate.run (a.post (n+j) s)
  measure : ∀ s, out u s = prob ys accept (a.read n tail c s)

variable {a : Basis S f} {accept : Y → Bool}

theorem Steps.front (ok : Steps a p out accept head i tail u c) :
    a.pre (head+i.val) (p.arrive head i u) =
      (f.front.run head i).run (fun _ => 1) := by
  have first := propagate (fun j => p.first.gate j true u) f.front.earlier
    a.pre 0 head (p.initial u) (fun j _ hj => ok.earlier j (by omega))
  have body := propagate (fun j => p.body.gate j true u) f.front.localGate
    (fun j => a.pre (head+j)) 0 i.val (p.start head u) (fun j _ hj => ok.before j (by omega))
  simp only [Nat.zero_add,Nat.add_zero,← advance_fold] at first body
  rw [Stream.arrive,body,Stream.start,first,ok.initial]
  rfl

theorem Steps.run (ok : Steps a p out accept head i tail u c) (b : Bool) :
    a.read n tail c (suffix p.last 0 tail u (p.leave head i n u b)) =
      f.value head i n tail c b := by
  have body := propagate (fun j => p.body.gate j false u) (f.back.localGate c)
    a.post (i.val+1) (n-(i.val+1)) (p.body.gate i b u (p.arrive head i u))
    (fun j hj hk => ok.after j hj (by omega))
  have last := propagate (fun j => p.last.gate j false u) (f.back.later c)
    (fun j => a.post (n+j)) 0 tail (p.leave head i n u b)
    (fun j _ hj => ok.later j (by omega))
  rw [Nat.add_sub_of_le i.isLt] at body
  simp only [Nat.zero_add,Nat.add_zero] at last
  change a.post n (p.leave head i n u b) = _ at body
  rw [Basis.read,suffix,last,body,ok.edit,ok.front]
  rfl

variable [LE R] {d : Law R Ω} {comparison : Comparison R}
  {frames : ∀ y, Frame R (comparison.edit y).Coin (comparison.edit y).ys}

/-- Each sample decodes to a branch and a local operand. Layout and
gate checks are required on the corresponding fiber only. -/
structure Model (d : Law R Ω) (p : Stream Ω S) (out : Ω → S → R)
    (head : Nat) (i : Fin n) (tail : Nat) (comparison : Comparison R)
    (frames : ∀ y, Frame R (comparison.edit y).Coin (comparison.edit y).ys) where
  partition : Partition d comparison
  operand : ∀ y, Ω → (comparison.edit y).Coin
  unpack : ∀ y j u, u ∈ partition.fiber y j → operand y u = j
  basis : ∀ y, Ω → Basis S (frames y)
  steps : ∀ y j u, u ∈ partition.fiber y j →
    Steps (basis y u) p out (comparison.edit y).accept head i tail u j

def Model.cut (m : Model d p out head i tail comparison frames)
    (eval : ∀ y j b, (frames y).value head i n tail j b =
      (if b then (comparison.edit y).right j else (comparison.edit y).left j).run
        (comparison.edit y).x) :
    Cut d p.body (p.start head) (p.stop tail out) i comparison where
  toPartition := m.partition
  readout y u s := (m.basis y u).read n tail (m.operand y u) (suffix p.last 0 tail u s)
  measure y j u hu s := by
    rw [m.unpack y j u hu]
    exact (m.steps y j u hu).measure _
  run y j u hu b := by
    rw [m.unpack y j u hu]
    exact ((m.steps y j u hu).run b).trans (eval y j b)

end
end Fastpq.Security.RawOperations
