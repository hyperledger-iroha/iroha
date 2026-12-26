import Fastpq.Security.DeepPayload
import Fastpq.Security.DeepEndToEnd
import Fastpq.Security.DeepOOD
import Fastpq.Security.TerminalSource

/-! Canonical q77 payloads and their paths in the verifier log. The public
position functions do not depend on the proof. The only per-opening
conditions here are the computed tree root, the exact encoded payload at
the given index, and the arithmetic on its typed values. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn hash_ood(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn hash_leaf(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::const GROUP_LEAVES:

namespace Fastpq.Security.DeepWire
open Lean.Grind FieldRealization DeepPayload DeepGeometry QueryPaths QueryPathsAlgebra
open FixedView FixedAirInputs FixedColumnGeometry
open VerifierLog (Tree Attempt route)
open VerifierSchedule (Receipt Proof)
open DeepFrames (nextBatch)
open LeafReader (Key)
noncomputable section

abbrev Position := Nat → Nat → Nat
structure Labels where
  row : Position
  pair : Position
  fri : Stage → Position
  last : Position

def blank (pos : Position) : Tree := ⟨pos,fun _ => 0,fun _ _ => 0⟩

def key (pos : Position) (height i : Nat) : Key :=
  ⟨pos 0 i,route (blank pos) (min height 23) 0 i [],by
    rw [VerifierLog.route_length,List.length_nil,Nat.add_zero]
    exact Nat.min_le_right _ _⟩

def keys (p : Labels) : DeepReader.Keys where
  row i := key p.row 23 i.val
  pair i := key p.pair 23 i.val
  ood := ⟨5,[],by decide⟩
  group s i := key (p.fri s) s.width.log2 i.val
  terminal := key p.last 1 0

private theorem same {x y : Tree} (pos : x.pos = y.pos)
    (height n i : Nat) (path : OracleStep.Route) :
    route x height n i path = route y height n i path := by
  induction height generalizing n i path with
  | zero => rfl
  | succ h ih => rw [route,route,pos,ih]

theorem read {A : Type} {p : Position} {tree : Tree} {h i : Nat}
    (height : h ≤ 23) (pos : tree.pos = p) (c : Codec A) (a : A)
    (payload : tree.payload i = c.encode a) :
    DeepLog.Read tree h i (key p h i) c.decode a := by
  refine ⟨by simp only [key,pos],?_,c.exact.mpr payload.symm⟩
  change route (blank p) (min h 23) 0 i [] = _
  rw [Nat.min_eq_left height]
  exact same pos.symm _ _ _ _

/-- The five trees have different widths. No round identifier or path
direction is supplied with the expansion of a group. -/
structure Layer (p : Labels) (t : Tree) (root : Nat) (s : Stage) (β : Extension)
    (r : Frame Extension) (known : Samples Extension) : Prop where
  pos : t.pos = p.fri s
  width : r.width = s.width
  arity : r.arity = s.arity
  fold : r.fold = (oracle s [] β (fun _ => true)).fold
  target : t.digest s.width.log2 0 = root
  bytes : ∀ j ∈ r.indices, j < s.width ∧ ∃ v : Fin s.arity → Extension,
    expand r known j = List.ofFn v ∧ t.payload j = (group s).encode v

variable {p : Labels} {s : Stage} {t : Tree} {root : Nat}
  {β : Extension} {r : Frame Extension} {known : Samples Extension}

theorem layer (height : s.width.log2 ≤ 23) (raw : Layer p t root s β r known) :
    DeepGroupLog.Layer (keys p) decoders t root s β r known := by
  refine ⟨raw.width,raw.arity,raw.fold,by rw [raw.width]; exact raw.target,?_⟩
  intro i hi
  obtain ⟨lt,v,eq,payload⟩ := raw.bytes i hi
  have pin := read height raw.pos (group s) v payload
  exact ⟨lt,v,pin.pos,by rw [raw.width]; exact pin.path,pin.value,eq⟩

section
variable {B K : Type} [Field B] [Field K] [IsCharP B QuerySampler.modulus]
  [DecidableEq K]
  (row : Codec (Fin 301 → B)) (quotient : Codec (DeepTables.Pair K))
  (ood : Codec (OodAnswers K)) (terminal : Codec (Fin 128 → K))
  (v : Verifier.Profile B K) (pub : Nat → PublicData K)
  (s : Attempt K) (q : Receipt)
  (a : DeepDraws.Decoded v.g s.context q.prior.links q.prior.responses)

/-- Payload and host equations use only opened positions. The OOD loop
is the actual ordered dot product of 923 compiled residues. -/
structure Data (p : Labels) : Prop where
  firstRoot : s.proof.row = s.trees.row.digest 23 0
  secondRoot : s.proof.quotient = s.trees.quotient.digest 23 0
  finalRoot : s.proof.fri 5 = s.trees.last.digest 1 0
  pos1 : s.trees.row.pos = p.row
  pos2 : s.trees.quotient.pos = p.pair
  pos9 : s.trees.last.pos = p.last
  input : ∃ o : OodAnswers K, s.proof.oodPayload = ood.encode o ∧
    s.base.ood = DeepOOD.ood v.m (pub s.context) v.g o ∧
    ∀ i ∈ q.queries, ∃ (x : Fin 301 → B) (r : DeepTables.Pair K),
      s.trees.row.payload i = row.encode x ∧ s.trees.quotient.payload i = quotient.encode r ∧
      s.chain.valueAt i = r.mask + CompositionView.batched a.z (v.m.apply (rotation : B)*a.z)
        a.lam ((DeepVerifier.start v.m).position i) (fun j => v.m.apply (x j)) (r.low,r.high) o
  final : ∃ x, s.trees.last.payload 0 = terminal.encode x ∧ s.chain.terminal = List.ofFn x
  degree : s.chain.degree = TerminalSource.run s.chain.terminal

/-- Keep the word counts symbolic during the arithmetic proof. This
also avoids normalizing a full 19,328-byte frame inside the kernel. -/
private theorem from_bytes (raw : Data row quotient ood terminal v pub s q a p)
    (groups : (s : Stage) → Nat → Option (Fin s.arity → K)) :
    DeepLog.Inputs (keys p) ⟨row.decode,quotient.decode,ood.decode,groups,terminal.decode⟩
      v.m pub s q a := by
  refine ⟨raw.firstRoot,raw.secondRoot,raw.finalRoot,rfl,rfl,?_,?_,
    raw.degree.trans (TerminalSource.check_eq _)⟩
  · obtain ⟨o,label,impl,entries⟩ := raw.input
    refine ⟨o,ood.exact.mpr label.symm,DeepOOD.callback v.m pub (q := q) s.base a o impl,?_⟩
    intro i hi _
    obtain ⟨x,r,rowLabel,pairLabel,eq⟩ := entries i hi
    exact ⟨x,r,read (h := 23) (by decide) raw.pos1 row x rowLabel,
      read (h := 23) (by decide) raw.pos2 quotient r pairLabel,eq⟩
  · obtain ⟨x,label,eq⟩ := raw.final
    exact ⟨x,read (h := 1) (by decide) raw.pos9 terminal x label,eq⟩

end

variable (v : Verifier.Profile Base Extension) (pub : Nat → PublicData Extension)
  (s : Attempt Extension) (q : Receipt)
  (a : DeepDraws.Decoded v.g s.context q.prior.links q.prior.responses)

abbrev Initial (p : Labels) := Data row quotient ood terminal v pub s q a p

theorem inputs (raw : Initial v pub s q a p) :
    DeepLog.Inputs (keys p) decoders v.m pub s q a :=
  from_bytes row quotient ood terminal v pub s q a raw (fun stage => (group stage).decode)

end
end Fastpq.Security.DeepWire
