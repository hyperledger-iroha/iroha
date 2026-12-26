import Fastpq.Security.VerifierSchedule

/-! Specialize a successful translated verifier prefix to the eight field
challenges. Recorded responses are newest first. The dummy draw contributes
an empty vector and all other entries retain their full original tape label.
Interpreting the accepted limb lists in the quartic field commutes with
rejection sampling, including the OOD exclusion and the vector grouping. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn fields(transcript:
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn decode_tape(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_root(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_ood(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.DeepDraws
open Lean.Grind OracleStep VerifierSchedule
open DecoderRefinement (message roundWords)
noncomputable section
variable {A B K : Type}

private theorem map_read (n : Nat) (raw : List Nat) (f : A → B)
    (left : List Nat → Option A) (right : List Nat → Option B)
    (eq : ∀ l, right l = (left l).map f) :
    Tapes.read Game.p n raw right = (Tapes.read Game.p n raw left).map f := by
  induction raw generalizing n left right with
  | nil =>
    cases n
    · exact eq []
    · rfl
  | cons x raw ih =>
    cases n with
    | zero => exact eq []
    | succ n =>
      rw [Tapes.read,Tapes.read]
      split
      · exact ih n _ _ (fun l => eq (x::l))
      · exact ih _ _ _ eq

private theorem grouped (f : List Nat → A) (n : Nat) (raw : List Nat) :
    Tapes.groupLimbs f n raw = f ∘ Tapes.groupLimbs id n raw := by
  induction n generalizing raw with
  | zero => exact funext (fun i => i.elim0)
  | succ n ih =>
    funext i
    induction i using Fin.cases with
    | zero => rfl
    | succ i => exact congrFun (ih (raw.drop 4)) i

private theorem vector_map (f : List Nat → A) (n : Nat) (raw : List Nat) :
    (Tapes.vectorDraw f n).decode raw =
    ((Tapes.vectorDraw id n).decode raw).map (fun a => f ∘ a) := by
  apply map_read (4*n) raw (fun a => f ∘ a) (fun l => some (Tapes.groupLimbs id n l))
    (fun l => some (Tapes.groupLimbs f n l))
  exact fun l => congrArg some (grouped f n l)

private theorem scalar_map (f : List Nat → A) (raw : List Nat) :
    (Tapes.scalar f).decode raw = ((Tapes.scalar id).decode raw).map f :=
  map_read 4 raw f some (fun l => some (f l)) (fun _ => rfl)

private theorem ood_map (f : List Nat → A) (raw : List Nat) :
    (Tapes.ood f).decode raw = ((Tapes.ood id).decode raw).map f := by
  apply map_read 4 raw f (Tapes.nonbase id) (Tapes.nonbase f)
  intro l
  unfold Tapes.nonbase
  split <;> rfl

variable [Field K]

structure Decoded (g : K) (ctx : Nat) (ls : List Link) (rs : List VerifierSchedule.Vector) where
  alpha : Fin 923 → K
  z : K
  lam : K
  β0 : K
  β1 : K
  β2 : K
  β3 : K
  β4 : K
  l1 : Link
  l2 : Link
  l3 : Link
  l4 : Link
  l5 : Link
  l6 : Link
  l7 : Link
  l8 : Link
  l9 : Link
  linkEq : ls = [l9,l8,l7,l6,l5,l4,l3,l2,l1]
  responses : rs.reverse.map (List.map (Tapes.fp4 g)) =
    [[],List.ofFn alpha,[z],[lam],[β0],[β1],[β2],[β3],[β4]]
  alphaEq : (Tapes.coefficientDraw (Tapes.fp4 g)).decode
    (unpackWords (roundWords 2) l2.raw) = some alpha
  zEq : (Tapes.ood (Tapes.fp4 g)).decode (unpackWords (roundWords 3) l3.raw) = some z
  lamEq : (Tapes.scalar (Tapes.fp4 g)).decode (unpackWords (roundWords 4) l4.raw) = some lam
  β0Eq : (Tapes.scalar (Tapes.fp4 g)).decode (unpackWords (roundWords 5) l5.raw) = some β0
  β1Eq : (Tapes.scalar (Tapes.fp4 g)).decode (unpackWords (roundWords 6) l6.raw) = some β1
  β2Eq : (Tapes.scalar (Tapes.fp4 g)).decode (unpackWords (roundWords 7) l7.raw) = some β2
  β3Eq : (Tapes.scalar (Tapes.fp4 g)).decode (unpackWords (roundWords 8) l8.raw) = some β3
  β4Eq : (Tapes.scalar (Tapes.fp4 g)).decode (unpackWords (roundWords 9) l9.raw) = some β4

private def ResultAt (i n : Nat) (l : Link) (v : VerifierSchedule.Vector) :=
  unpack n (message i (unpackWords (roundWords i) l.raw)) = some v

private theorem coeff (f : List Nat → A) {l v} (h : ResultAt 2 923 l v) :
    ∃ a, v.map f = List.ofFn a ∧
      (Tapes.coefficientDraw f).decode (unpackWords (roundWords 2) l.raw) = some a := by
  let tape := unpackWords (roundWords 2) l.raw
  change unpack 923 (((Tapes.coefficientDraw id).decode tape).elim .exhausted
    (fun x => .fields (List.ofFn x))) = some v at h
  cases e : (Tapes.coefficientDraw id).decode tape with
  | none => rw [e] at h; contradiction
  | some a =>
    rw [e] at h
    change unpack 923 (.fields (List.ofFn a)) = some v at h
    rw [unpack,if_pos ⟨by decide,List.length_ofFn⟩,Option.some.injEq] at h
    subst v
    refine ⟨f ∘ a,List.map_ofFn,?_⟩
    change (Tapes.vectorDraw f 923).decode tape = _
    rw [vector_map]
    exact congrArg (Option.map (fun a => f ∘ a)) e

private theorem point (f : List Nat → A) {l v} (h : ResultAt 3 1 l v) :
    ∃ z, v.map f = [z] ∧ (Tapes.ood f).decode (unpackWords (roundWords 3) l.raw) = some z := by
  let tape := unpackWords (roundWords 3) l.raw
  change unpack 1 (((Tapes.ood id).decode tape).elim
    (if ((Tapes.scalar id).decode tape).isSome then .baseOod else .exhausted)
    (fun x => .fields [x])) = some v at h
  cases e : (Tapes.ood id).decode tape with
  | none =>
    rw [e,Option.elim_none] at h
    split at h <;> contradiction
  | some a =>
    rw [e] at h
    change some [a] = some v at h
    cases h
    exact ⟨f a,rfl,(ood_map f tape).trans (congrArg (Option.map f) e)⟩

private theorem scalar (f : List Nat → A) (i : Nat) (range : 4 ≤ i ∧ i ≤ 9)
    {l v} (h : ResultAt i 1 l v) :
    ∃ r, v.map f = [r] ∧ (Tapes.scalar f).decode
      (unpackWords (roundWords i) l.raw) = some r := by
  unfold ResultAt at h
  rw [message,if_neg (by omega),if_neg (by omega),if_neg (by omega),if_neg (by omega)] at h
  let tape := unpackWords (roundWords i) l.raw
  cases e : (Tapes.scalar id).decode tape with
  | none => rw [e] at h; contradiction
  | some a =>
    rw [e] at h
    change some [a] = some v at h
    cases h
    exact ⟨f a,rfl,(scalar_map f tape).trans (congrArg (Option.map f) e)⟩

private inductive Frames : List Nat → List Link → List VerifierSchedule.Vector → Prop where
  | nil : Frames [] [] []
  | cons {ns ls rs n l v} (result : ResultAt (ns.length+1) n l v) (tail : Frames ns ls rs) :
      Frames (n::ns) (l::ls) (v::rs)

variable {ctx : Nat} {d : Oracle.Table} {p : Proof}

private theorem frames {steps cur} (history : Prefix ctx d p steps cur) :
    Frames (steps.map Prod.fst).reverse cur.links cur.responses := by
  induction history with
  | zero => exact .nil
  | cons before _ _ result _ _ _ ih =>
    simp only [List.map_append,List.map_cons,List.map_nil,List.reverse_append,
      List.reverse_singleton,List.singleton_append]
    apply Frames.cons _ ih
    rw [List.length_reverse,List.length_map,← before.facts.1]
    exact result

private theorem peel {n ns ls rs} (h : Frames (n::ns) ls rs) :
    ∃ l v ll vv, ls = l::ll ∧ rs = v::vv ∧ ResultAt (ns.length+1) n l v ∧ Frames ns ll vv := by
  cases h with
  | cons e tail => exact ⟨_,_,_,_,rfl,rfl,e,tail⟩

private theorem extract (g : K) (c : Nat) {ls rs}
    (h : Frames [1,1,1,1,1,1,1,923,0] ls rs) : Nonempty (Decoded g c ls rs) := by
  obtain ⟨l9,v9,_,_,rfl,rfl,e9,t8⟩ := peel h
  obtain ⟨l8,v8,_,_,rfl,rfl,e8,t7⟩ := peel t8
  obtain ⟨l7,v7,_,_,rfl,rfl,e7,t6⟩ := peel t7
  obtain ⟨l6,v6,_,_,rfl,rfl,e6,t5⟩ := peel t6
  obtain ⟨l5,v5,_,_,rfl,rfl,e5,t4⟩ := peel t5
  obtain ⟨l4,v4,_,_,rfl,rfl,e4,t3⟩ := peel t4
  obtain ⟨l3,v3,_,_,rfl,rfl,e3,t2⟩ := peel t3
  obtain ⟨l2,v2,_,_,rfl,rfl,e2,t1⟩ := peel t2
  obtain ⟨l1,v1,_,_,rfl,rfl,e1,t0⟩ := peel t1
  cases t0
  have empty : some [] = some v1 := e1
  cases empty
  obtain ⟨a,r2,aEq⟩ := coeff (Tapes.fp4 g) e2
  obtain ⟨z,r3,zEq⟩ := point (Tapes.fp4 g) e3
  obtain ⟨lam,r4,lamEq⟩ := scalar (Tapes.fp4 g) 4 (by decide) e4
  obtain ⟨β0,r5,b0⟩ := scalar (Tapes.fp4 g) 5 (by decide) e5
  obtain ⟨β1,r6,b1⟩ := scalar (Tapes.fp4 g) 6 (by decide) e6
  obtain ⟨β2,r7,b2⟩ := scalar (Tapes.fp4 g) 7 (by decide) e7
  obtain ⟨β3,r8,b3⟩ := scalar (Tapes.fp4 g) 8 (by decide) e8
  obtain ⟨β4,r9,b4⟩ := scalar (Tapes.fp4 g) 9 (by decide) e9
  refine ⟨⟨a,z,lam,β0,β1,β2,β3,β4,l1,l2,l3,l4,l5,l6,l7,l8,l9,rfl,?_,
    aEq,zEq,lamEq,b0,b1,b2,b3,b4⟩⟩
  simp only [List.reverse_cons,List.reverse_nil,List.nil_append,List.cons_append,
    List.map_cons,List.map_nil,r2,r3,r4,r5,r6,r7,r8,r9]

/-- Successful prefixes already furnish every field challenge. No gate
or successful final query is needed for this extraction. -/
theorem of_prefix (g : K) {cur : Cursor} (history : Prefix ctx d p program cur) :
    Nonempty (Decoded g ctx cur.links cur.responses) := by
  have got := frames history
  rw [shape] at got
  exact extract g ctx got

theorem of_accepted (g : K) {o : Owners} {a : Receipt} (ok : Accepted ctx d p o a) :
    Nonempty (Decoded g ctx a.prior.links a.prior.responses) :=
  of_prefix g ok.history

private theorem targets {steps cur} (history : Prefix ctx d p steps cur) :
    cur.links.reverse.map (fun l => some l.root) =
      steps.map (fun t => VerifierSchedule.root d ctx p t.2) := by
  induction history with
  | zero => rfl
  | cons _ _ _ _ _ target _ ih =>
    simp only [List.reverse_cons,List.map_append,List.map_cons,List.map_nil,ih,target]

/-- Identify each recorded digest with the root supplied at that stage.
The OOD frame is a direct leaf lookup in its own position domain. -/
theorem roots {g : K} {cur : Cursor} (history : Prefix ctx d p program cur)
    (r : Decoded g ctx cur.links cur.responses) :
    r.l1.root = p.row ∧ r.l2.root = p.quotient ∧
    lookup d (.leaf ctx 5 p.oodPayload) = some r.l3.root ∧
    r.l4.root = p.fri 0 ∧ r.l5.root = p.fri 1 ∧ r.l6.root = p.fri 2 ∧
    r.l7.root = p.fri 3 ∧ r.l8.root = p.fri 4 ∧ r.l9.root = p.fri 5 := by
  have eq := targets history
  rw [r.linkEq] at eq
  change [some r.l1.root,some r.l2.root,some r.l3.root,some r.l4.root,some r.l5.root,
    some r.l6.root,some r.l7.root,some r.l8.root,some r.l9.root] =
    [some p.row,some p.quotient,lookup d (.leaf ctx 5 p.oodPayload),some (p.fri 0),
      some (p.fri 1),some (p.fri 2),some (p.fri 3),some (p.fri 4),some (p.fri 5)] at eq
  simp only [List.cons.injEq,Option.some.injEq,and_true] at eq
  obtain ⟨a,b,c,rest⟩ := eq
  exact ⟨a,b,c.symm,rest⟩

end
end Fastpq.Security.DeepDraws
