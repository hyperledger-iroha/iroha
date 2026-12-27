import Fastpq.Security.ObserverRealWiring

/-! Appendix C.5. Connect the gates in one conditional history to a
single global observer. The equality of the two runs follows from
gate selection and the occupied register addresses. The final histogram
is measured in the logical coordinates, so the decoder introduces no
extra condition on nonzero matrix entries or on event probabilities. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.ObserverReal
open Std Lean.Grind Hybrid RawOperations RawExecution Coherent Observer
noncomputable section
open scoped Classical

variable {R X A Y C H Ω : Type} [CommRing R] {xs : List X} {as : List A} {ys : List Y}
  {head n tail : Nat} {i : Fin n}
  {s : Site R C H xs as ys head i tail} {d : Device R C A Y}
  {g : Coherent.Circuit R Ω H xs} {body : Gates R Ω xs} {u : Ω} {c : C}

structure Connected (s : Site R C H xs as ys head i tail) (d : Device R C A Y)
    (g : Coherent.Circuit R Ω H xs) (body : Gates R Ω xs) (u : Ω) (c : C) where
  initial : g.start u = s.prior.prepare
  earlier : ∀ j, j < head → g.swaps j true u = s.prior.earlier j
  before : ∀ j, j < i.val → body j true u = s.prior.localGate j
  edit : ∀ b, Wired s d b c (body i.val b u)
  after : ∀ j, i.val < j → j < n → body j false u = s.after c j
  later : ∀ j, j < tail → g.reads j false u = s.later c j
  label : g.label u = s.label

theorem prefix_run (m : Gates R Ω xs) (start : Ω → X → R) (u : Ω) (len : Nat)
    (op : Nat → Matrix R xs xs) (eq : ∀ j, j < len → m j true u = op j) :
    advance (program m) start len u = (execute op (List.range' 0 len)).run (start u) := by
  have e : advance (program m) start len u =
      (List.range' 0 len).foldl (fun v j => (m j true u).gate.run v) (start u) := by
    clear eq
    induction len with
    | zero => rfl
    | succ n ih =>
      simp only [advance,ih,List.range'_concat,List.foldl_append,Nat.one_mul,Nat.zero_add]
      rfl
  rw [e]
  exact RawOperations.propagate (fun j => (m j true u).gate.run) op (fun _ => id)
    0 len (start u) (fun j _ hj v => congrArg (fun m : Matrix R xs xs => m.gate.run v) (eq j (by omega)))

theorem suffix_run (m : Gates R Ω xs) (u : Ω) (lo len : Nat)
    (op : Nat → Matrix R xs xs) (eq : ∀ j, lo ≤ j → j < lo+len → m j false u = op j)
    (v : X → R) :
    suffix (program m) lo len u v = (execute op (List.range' lo len)).run v :=
  RawOperations.propagate (fun j => (m j false u).gate.run) op (fun _ => id)
    lo len v (fun j hj hk w => congrArg (fun m : Matrix R xs xs => m.gate.run w) (eq j hj hk))

theorem Connected.run (ok : Connected s d g body u c) (b : Bool)
    (lin : Linear (d.action b c)) :
    suffix (program g.reads) 0 tail u ((g.segment body).leave head i n u b) =
      (s.frame d).value head i n tail c b := by
  have start : (g.segment body).arrive head i u = s.state := by
    change advance (program body) (advance (program g.swaps) g.init head) i.val u = _
    rw [prefix_run _ _ _ _ _ ok.before,prefix_run _ _ _ _ _ ok.earlier,
      Coherent.Circuit.init,ok.initial]
    rfl
  rw [(ok.edit b).value lin,Stream.leave,start]
  rw [suffix_run _ _ _ _ (s.later c) (fun j _ hj => ok.later j (by omega))]
  exact congrArg _ (suffix_run body u (i.val+1) (n-(i.val+1)) (s.after c)
    (fun j lo hi => ok.after j lo (by omega)) ((body i.val b u).gate.run s.state))

variable [LE R] {law : Law R Ω} {cmp : Comparison R}

/-- The source carries concrete gates and register addresses for each
branch. Coin and residual noise are supplied by the sample layout. -/
structure Branch (R C H : Type) [CommRing R] (xs : List X) (head : Nat) (i : Fin n)
    (tail : Nat) where
  Input : Type
  Output : Type
  ins : List Input
  outs : List Output
  site : Site R C H xs ins outs head i tail
  device : Device R C Input Output
  linear : ∀ b c, Linear (device.action b c)

def cut (g : Coherent.Circuit R Ω H xs) (body : Gates R Ω xs) (test : H → Bool)
    (head : Nat) (i : Fin n) (tail : Nat) (cmp : Comparison R) (layout : Layout law cmp)
    (localSite : ∀ y, Branch R (cmp.edit y).Coin H xs head i tail)
    (link : ∀ y j, ∀ k ∈ (layout.rest y j).atoms,
      Connected (localSite y).site (localSite y).device g body (layout.pack y j k) j)
    (read : ∀ y, (X → R) → (cmp.edit y).Out → R)
    (record : ∀ y v, prob xs (fun x => test ((localSite y).site.label x)) v =
      prob (cmp.edit y).ys (cmp.edit y).accept (read y v))
    (eval : ∀ y j b, read y (((localSite y).site.frame (localSite y).device).value
      head i n tail j b) = (if b then (cmp.edit y).right j else (cmp.edit y).left j).run
        (cmp.edit y).x) :
    Cut law (program body) ((g.segment body).start head)
      ((g.segment body).stop tail (g.measure test)) i cmp where
  toPartition := layout.partition
  readout y u v := read y (suffix (program g.reads) 0 tail u v)
  measure y j u hu v := by
    obtain ⟨k,hk,rfl⟩ := List.mem_map.mp hu
    unfold Stream.stop Coherent.Circuit.measure
    rw [(link y j k hk).label]
    exact record _ _
  run y j u hu b := by
    obtain ⟨k,hk,rfl⟩ := List.mem_map.mp hu
    exact (congrArg (read y) ((link y j k hk).run b ((localSite y).linear b j))).trans
      (eval y j b)

end
end Fastpq.Security.ObserverReal
