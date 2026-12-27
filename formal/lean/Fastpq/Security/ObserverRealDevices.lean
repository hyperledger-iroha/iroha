import Fastpq.Security.ObserverRealPrivacy

/-! Appendix C.5. Synthesize the logical instruction at an oracle site
from the action on the occupied addresses. A sequence of transpositions
extends each injective partial assignment to a permutation of the
workspace. Neither register effects nor decoded column matches are
inputs to these constructors. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.ObserverReal
open Std Lean.Grind Hybrid RawOperations RawExecution Coherent Observer
noncomputable section
open scoped Classical

open RawExperiment RawTargets OpeningView QuerySampler

variable {X Y A H R C : Type} [CommRing R] {xs : List X} {ys : List Y} {as : List A}

def exchange (a b x : X) := if x = a then b else if x = b then a else x

private theorem exchanged (a b x : X) : exchange a b (exchange a b x) = x := by
  unfold exchange
  split <;> split <;> grind

def extend (nd : xs.Nodup) (f : X → X) (live : List X) (sub : live ⊆ xs)
    (inside : ∀ x ∈ live, f x ∈ xs)
    (inj : ∀ x ∈ live, ∀ y ∈ live, f x = f y → x = y) :
    {r : Route xs xs // ∀ x ∈ live, r.send x = f x} := by
  induction live with
  | nil => exact ⟨Route.id nd,by simp⟩
  | cons x rest ih =>
    obtain ⟨r,ok⟩ := ih (fun _ h => sub (.tail _ h))
      (fun _ h => inside _ (.tail _ h)) (fun _ h _ k => inj _ (.tail _ h) _ (.tail _ k))
    let a := r.send x
    let b := f x
    have ha : a ∈ xs := r.inside _ (sub (.head _))
    have hb : b ∈ xs := inside _ (.head _)
    refine ⟨⟨fun z => exchange a b (r.send z),nd,nd,?_,?_⟩,?_⟩
    · intro z hz
      change exchange a b (r.send z) ∈ xs
      unfold exchange
      split
      · exact hb
      split
      · exact ha
      · exact r.inside z hz
    · intro u hu v hv eq
      apply r.injective _ hu _ hv
      exact (exchanged a b _).symm.trans ((congrArg (exchange a b) eq).trans (exchanged a b _))
    · intro z hz
      change exchange a b (r.send z) = f z
      by_cases eq : z = x
      · subst z
        exact if_pos rfl
      have other : r.send z ≠ a := fun e => eq (r.injective _ (sub hz) _ (sub (.head _)) e)
      have prior := ok z ((List.mem_cons.mp hz).resolve_left eq)
      have diff : r.send z ≠ b := fun e => eq (inj z hz x (.head _) (prior.symm.trans e))
      rw [exchange,if_neg other,if_neg diff,prior]

variable {head n tail : Nat} {i : Fin n}

/-- The generated matrix first implements the register permutation,
then mixes the logical amplitudes with the selected real isometry. -/
def synthesize (s : Site R C H xs as ys head i tail) (d : Device R C A Y) (b : Bool) (c : C)
    (target : X → Y) (mem : ∀ x ∈ active xs s.state, target x ∈ ys)
    (inj : ∀ x ∈ active xs s.state, ∀ y ∈ active xs s.state, target x = target y → x = y)
    (act : ∀ x ∈ active xs s.state, d.effect b c (s.input.send x) (target x)) :
    Σ g : Matrix R xs xs, Wired s d b c g :=
  let w := s.decode c
  let r := extend w.output (w.send ∘ target) (active xs s.state)
    (fun _ h => (List.mem_filter.mp h).1)
    (fun x hx => w.inside _ (mem x hx))
    (fun x hx y hy eq => inj x hx y hy (w.injective _ (mem x hx) _ (mem y hy) eq))
  ⟨chain r.val.matrix (s.mix c),r.val,rfl,target,mem,act,fun x hx => (r.property x hx).symm⟩

variable {B K W V : Type} [Field B] [Field K] {blank : V} {q : Nat}
  {m : OpeningPrivacy.Map B K}

private theorem origin (ls : List (Reg W A V blank q)) (x : W × (A → V))
    (mem : x ∈ RawSwap.before ls) :
    ∃ z : Reg W A V blank q, z.spare = (fun _ => blank) ∧ x = (z.work,z.live) := by
  induction ls with
  | nil => contradiction
  | cons z zs ih =>
    rw [RawSwap.before] at mem
    split at mem
    next hz =>
      rcases List.mem_cons.mp mem with eq|rest
      · exact ⟨z,hz,eq⟩
      · exact ih rest
    next => exact ih mem

private def initial (ls : List (Reg W A V blank q)) (x : W × (A → V)) : Reg W A V blank q :=
  if h : x ∈ RawSwap.before ls then Classical.choose (origin ls x h)
  else ⟨x.1,fun _ => blank,fun _ => blank,⟨[],Nat.zero_le _,by simp⟩⟩

def Batch.gate {k : Fin batchCount} (a : Batch R H xs m k q) (b : Bool) (c : a.Coin) :
    Σ g : Matrix R xs xs, Wired a.site a.branch.device b c g := by
  let fromInput := fun x => initial a.coords (a.site.input.send x)
  let swap := RawSwap.exchange (W := a.Work) (zero := a.blank) (t := q)
    (fun i => hit m (a.target i) (a.extra i) c)
  have start (x : X) (hx : x ∈ active xs a.site.state) :
      (fromInput x).spare = (fun _ => a.blank) ∧
      a.site.input.send x = ((fromInput x).work,(fromInput x).live) := by
    unfold fromInput initial
    rw [dif_pos (a.site.input.inside x hx)]
    exact Classical.choose_spec (origin a.coords _ (a.site.input.inside x hx))
  refine synthesize _ _ _ _ (fun x => if b then swap (fromInput x) else fromInput x)
    (fun _ _ => a.full _) ?_ (fun x hx => ⟨fromInput x,(start x hx).1,(start x hx).2,rfl⟩)
  intro x hx y hy eq
  have same : fromInput x = fromInput y := by
    cases b
    · exact eq
    · exact (RawSwap.twice _ _).symm.trans ((congrArg swap eq).trans (RawSwap.twice _ _))
  apply a.site.input.injective _ hx _ hy
  rw [(start x hx).2,(start y hy).2,same]

variable [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K]
  {h : Hidden B K} {j : Fin q}

def Query.gate (a : Query R H xs h j) (t : K) (b : Bool) (c : Nat × Pads B) :
    Σ g : Matrix R xs xs, Wired a.site (a.branch t).device b c g := by
  let f := xorRead (a.lookup.answer t b c)
  refine synthesize _ _ _ _ (f ∘ a.site.input.send) ?_ ?_ (fun _ _ => rfl)
  · intro x hx
    exact (xor_permutation _).mem_iff.mp
      (List.mem_map.mpr ⟨_,a.site.input.inside x hx,rfl⟩)
  · intro x hx y hy eq
    apply a.site.input.injective _ hx _ hy
    exact (xor_twice _ _).symm.trans ((congrArg f eq).trans (xor_twice _ _))

variable {Ω : Type} {s : Site R C H xs as ys head i tail} {d : Device R C A Y}
  {g : Coherent.Circuit R Ω H xs} {body : Gates R Ω xs} {u : Ω} {c : C}

/-- Each occurrence must select the same global instructions as the
conditional circuit. No intermediate vectors or probabilities occur
in this compatibility check. -/
structure Selected (s : Site R C H xs as ys head i tail) (d : Device R C A Y)
    (g : Coherent.Circuit R Ω H xs) (body : Gates R Ω xs) (u : Ω) (c : C)
    (device : ∀ b, Σ op : Matrix R xs xs, Wired s d b c op) : Prop where
  initial : g.start u = s.prior.prepare
  earlier : ∀ j, j < head → g.swaps j true u = s.prior.earlier j
  before : ∀ j, j < i.val → body j true u = s.prior.localGate j
  instruction : ∀ b, body i.val b u = (device b).1
  after : ∀ j, i.val < j → j < n → body j false u = s.after c j
  later : ∀ j, j < tail → g.reads j false u = s.later c j
  label : g.label u = s.label

def Selected.connect {device : ∀ b, Σ op : Matrix R xs xs, Wired s d b c op}
    (ok : Selected s d g body u c device) : Connected s d g body u c where
  initial := ok.initial
  earlier := ok.earlier
  before := ok.before
  edit b := (ok.instruction b).symm ▸ (device b).2
  after := ok.after
  later := ok.later
  label := ok.label

open MaskLawEndpoint (Request)
open RequestIteration
attribute [local instance] Semiring.natCast

variable [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]
  {I J D : Type} {p : Request B K R I} {e : HybridExample.Embedding R}
  {r : Source p J H xs q}

structure Generated (e : HybridExample.Embedding R) (r : Source p J H xs q) where
  early : ∀ i, Layout (r.base.samples e) (r.base.batch e i)
  late : ∀ j, Layout (r.base.samples e) (r.base.read e j)
  batch : ∀ i y c, ∀ k ∈ ((early i).rest y c).atoms,
    let a := r.batch i y
    Selected a.site a.branch.device r.base.circuit r.base.circuit.swaps
      ((early i).pack y c k) c (fun b => a.gate b c)
  query : ∀ j y c, ∀ k ∈ ((late j).rest y c).atoms,
    let a := r.query j y.1 y.2
    Selected a.site (a.branch y.2).device r.base.circuit r.base.circuit.reads
      ((late j).pack y c k) c (fun b => a.gate y.2 b c)

def Generated.compile (z : Generated e r) : Verified e r where
  early := z.early
  late := z.late
  batch i y c k hk := (z.batch i y c k hk).connect
  query j y c k hk := (z.query j y c k hk).connect

theorem Generated.sequential (e : HybridExample.Embedding R) (schedule : List D)
    (plans : D → H → Request B K R I) (sources : ∀ d h, Source (plans d h) J H xs (2^40))
    (ok : ∀ d ∈ schedule, ∀ h, Generated e (sources d h))
    (score : Score R H) (h : H) :
    let diff := (iterate (schedule.map (fun d =>
      realStep e (plans d) (fun x => (sources d x).base))) score).f h -
      (iterate (schedule.map (fun d =>
      simStep e (plans d) (fun x => (sources d x).base))) score).f h
    let cost := (schedule.length:R)*e.f (1/2^72)
    (-1 ≤ diff ∧ diff ≤ 1) ∧ (-cost ≤ diff ∧ diff ≤ cost) :=
  ObserverReal.sequential e schedule plans sources (fun d hd x => (ok d hd x).compile) score h

end
end Fastpq.Security.ObserverReal
