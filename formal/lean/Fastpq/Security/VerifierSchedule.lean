import Fastpq.Security.DecoderRefinement
import Fastpq.Security.Verifier

/-! The successful control flow of `verify_bound` in the typed ideal oracle
model. Specialize the ten round alphabets to the actual whole tapes.
Independent authentication and arithmetic owners remain callbacks. Failure
branches project to rejection, and raw tapes always retain their suffix. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn fields(transcript:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const CONSTRAINTS:
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn new(context:
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge(&mut
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn decode_tape(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_root(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_ood(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_digest(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn chain(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn hash_ood(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.VerifierSchedule
open Oracle OracleStep DecoderRefinement

def width : Address → Nat
  | .draw _ i _ => roundWords i
  | _ => 4

theorem short (a : Address) : 4 ≤ width a := by
  cases a <;> try exact Nat.le_refl _
  simp only [width]
  unfold roundWords
  split <;> decide

/-- The first word occupies the high block of the address-specific response
register. Bits within each word retain their little-endian interpretation.
A fixed permutation of word blocks commutes with bitwise XOR. -/
def pack : Nat → List Nat → Nat
  | 0, _ => 0
  | n+1, ws => ws.headD 0 * (2^64)^n + pack n ws.tail

def unpackWords : Nat → Nat → List Nat
  | 0, _ => []
  | n+1, y => y / (2^64)^n :: unpackWords n (y % (2^64)^n)

private theorem blocks (n m : Nat) : (List.range n).flatMap
    (fun i => (List.range m).map (i*m + ·)) = List.range (n*m) := by
  induction n with
  | zero => simp
  | succ n ih =>
    rw [List.range_succ,List.flatMap_append,ih,Nat.succ_mul,List.range_add]
    simp

private theorem packed (n : Nat) :
    (Sampling.rawTapes n).map (pack n) = List.range ((2^64)^n) := by
  induction n with
  | zero => rfl
  | succ n ih =>
    change ((List.range (2^64)).flatMap fun a => (Sampling.rawTapes n).map (a::·)).map _ = _
    rw [List.map_flatMap,Nat.pow_succ (2^64) n,Nat.mul_comm ((2^64)^n),← blocks (2^64) ((2^64)^n)]
    simp only [List.map_map]
    apply congrArg (fun f : Nat → List Nat => (List.range (2^64)).flatMap f)
    funext a
    rw [← ih,List.map_map]
    rfl

private theorem unpack_packed {n : Nat} {ws : List Nat} (h : ws ∈ Sampling.rawTapes n) :
    unpackWords n (pack n ws) = ws := by
  induction n generalizing ws with
  | zero =>
    simp [Sampling.rawTapes,Sampling.tapes] at h
    subst ws; rfl
  | succ n ih =>
    obtain ⟨x,_,m⟩ := List.mem_flatMap.mp h
    obtain ⟨ys,hy,rfl⟩ := List.mem_map.mp m
    have b : pack n ys < (2^64)^n := by
      apply List.mem_range.mp
      rw [← packed]
      exact List.mem_map_of_mem hy
    change unpackWords (n+1) (x*(2^64)^n + pack n ys) = _
    rw [unpackWords,Nat.mul_add_mod_self_right,Nat.mod_eq_of_lt b,ih hy,
      Nat.mul_comm x,Nat.mul_add_div (Nat.pow_pos (by decide)),Nat.div_eq_of_lt b,Nat.add_zero]

def bits (a : Address) := 64 * width a

def alphabet : Alphabet where
  values a := List.range (2 ^ bits a)
  unique _ := List.nodup_range
  size a := by
    rw [List.length_range]
    apply Nat.pow_le_pow_right (by decide)
    unfold bits
    have := short a
    omega

def raw (a : Address) (y : Nat) := unpackWords (width a) y

theorem alphabet_range (a : Address) :
    alphabet.values a = List.range (2 ^ bits a) := rfl

private theorem enumeration (a : Address) :
    alphabet.values a = (Sampling.rawTapes (width a)).map (pack (width a)) := by
  rw [packed,← Nat.pow_mul]
  rfl

theorem inverse {a : Address} {y : Nat}
    (mem : y ∈ alphabet.values a) : pack (width a) (raw a y) = y := by
  rw [enumeration] at mem
  obtain ⟨ws,h,rfl⟩ := List.mem_map.mp mem
  exact congrArg (pack (width a)) (unpack_packed h)

/-- No distributional assumption is needed to identify the raw reads. -/
theorem all_raw (a : Address) :
    (alphabet.values a).map (raw a) = Sampling.rawTapes (width a) := by
  rw [enumeration,List.map_map]
  exact List.map_congr_left (fun _ m => unpack_packed m) |>.trans (List.map_id _)

def materialize (i y : Nat) := bytesOf (unpackWords (roundWords i) y)

abbrev Views := Option (List (Link × View))

structure Policy where
  legal : Address → Views → Nat → History → Prop
  reject : ∀ a v y, legal a v y (.stop false)

def interpret (p : Policy) : Interpreter alphabet := fun a v =>
  ⟨raw a,pack (width a),fun _ h => inverse (a := a) h,p.legal a v,p.reject a v,0,.head _,[]⟩

/-- The checked callbacks capture the relation, the proof frame, and the
binding object. OOD receives alpha and z. The final chain check receives
lambda, betas and the plan's verified initial positions. -/
abbrev Fp4 := List Nat
abbrev Vector := List Fp4

structure Owners where
  plans : List Nat → Bool
  geometry : Bool
  ood : Vector → Fp4 → Bool
  authenticate : Bool
  chains : Vector → Fp4 → Fp4 → Vector → List Nat → Bool

structure Proof where
  row : Nat
  quotient : Nat
  oodPayload : Nat
  fri : Nat → Nat

inductive Target where
  | row | quotient | ood | fri (n : Nat) | terminal
  deriving DecidableEq

abbrev Step := Nat × Target

def lookup (d : Table) (a : Address) : Option Nat :=
  (d.find? (fun c => decide (c.1 = a))).map Prod.snd

private theorem found {d : Table} {a : Address} {y : Nat} (h : lookup d a = some y) :
    (a,y) ∈ d := by
  obtain ⟨⟨b,z⟩,e,rfl⟩ := Option.map_eq_some_iff.mp h
  have eq : b = a := by simpa using List.find?_some e
  subst b
  exact List.mem_of_find?_eq_some e

/-- Column zero is the dummy message. The later messages pass through
the field-count check before the next commitment. -/
def unpack (n : Nat) : Result → Option Vector
  | .dummy => if n = 0 then some [] else none
  | .fields vals => if 0 < n ∧ vals.length = n then some vals else none
  | _ => none

structure Cursor where
  links : List Link
  responses : List Vector

structure Receipt where
  prior : Cursor
  final : Nat
  queries : List Nat

-- Begin translated verifier.
def program : List Step :=
  [(0,.row),(923,.quotient),(1,.ood)] ++
  ((List.range 5).map (fun j => (1,.fri j))) ++ [(1,.terminal)]

def expected (i : Nat) : Option Target :=
  if i = 1 then some .row else if i = 2 then some .quotient
  else if i = 3 then some .ood
  else if 4 ≤ i ∧ i ≤ 8 then some (.fri (i-4))
  else if i = 9 then some .terminal else none

def root (d : Table) (ctx : Nat) (p : Proof) : Target → Option Nat
  | .row => some p.row
  | .quotient => some p.quotient
  | .ood => lookup d (.leaf ctx 5 p.oodPayload)
  | .fri j => some (p.fri j)
  | .terminal => some (p.fri 5)

def advance (ctx : Nat) (d : Table) (p : Proof) (s : Cursor) (step : Step) :
    Option Cursor := do
  let i := s.links.length + 1
  let y ← lookup d (draw ctx s.links)
  let vals ← unpack step.1 (run i (materialize i y))
  if expected i ≠ some step.2 then none else
    let r ← root d ctx p step.2
    let digest ← lookup d (.chain ctx i y r)
    return ⟨⟨y,r,digest⟩ :: s.links,vals :: s.responses⟩

def gate (o : Owners) (rs : List Vector) (qs : List Nat) : Bool :=
  match rs.reverse with
  | [[],alpha,[z],[lam],[b0],[b1],[b2],[b3],[b4]] =>
    o.plans qs && o.geometry && o.ood alpha z && o.authenticate &&
      o.chains alpha z lam [b0,b1,b2,b3,b4] qs
  | _ => false

def finish (s : Cursor) (y : Nat) (o : Owners) : Result → Option Receipt
  | .queries qs => if gate o s.responses qs then some ⟨s,y,qs⟩ else none
  | _ => none

def verify (ctx : Nat) (d : Table) (p : Proof) (o : Owners) : Option Receipt := do
  let s ← program.foldlM (advance ctx d p) (Cursor.mk [] [])
  let y ← lookup d (draw ctx s.links)
  finish s y o (run 10 (materialize 10 y))
-- End translated verifier.

theorem phases : (program.map Prod.snd).map some =
    (List.range 9).map (fun j => expected (j+1)) := by decide

theorem shape : program.map Prod.fst = [0,923,1,1,1,1,1,1,1] := by decide

theorem bytes : ((List.range 10).map (fun j => extent (j+1))).sum = 30920 := by decide

def Typed (d : Table) : Prop := ∀ z ∈ d, z.2 ∈ alphabet.values z.1

private theorem decoded {i ctx y s : Nat} (range : 1 ≤ i ∧ i ≤ 10)
    (mem : y ∈ alphabet.values (.draw ctx i s)) :
    run i (materialize i y) = message i (raw (.draw ctx i s) y) ∧
    raw (.draw ctx i s) y ∈ Sampling.rawTapes (roundWords i) := by
  have h : raw (.draw ctx i s) y ∈ Sampling.rawTapes (roundWords i) := by
    have h := List.mem_map_of_mem (f := raw (.draw ctx i s)) mem
    rw [all_raw] at h
    exact h
  exact ⟨on_tapes range h,h⟩

variable {ctx : Nat} {d : Table} {p : Proof} {o : Owners}

/-- Record the decoder result at each step and its actual commitment.
The log grows newest first, the chronological program grows on the right. -/
inductive Prefix (ctx : Nat) (d : Table) (p : Proof) : List Step → Cursor → Prop where
  | zero : Prefix ctx d p [] ⟨[],[]⟩
  | cons {prev cur step y vals r digest}
      (before : Prefix ctx d p prev cur)
      (tape : (draw ctx cur.links,y) ∈ d)
      (valid : raw (draw ctx cur.links) y ∈ Sampling.rawTapes (roundWords (cur.links.length+1)))
      (result : unpack step.1
        (message (cur.links.length+1) (raw (draw ctx cur.links) y)) = some vals)
      (phase : expected (cur.links.length+1) = some step.2)
      (target : root d ctx p step.2 = some r)
      (link : (.chain ctx (cur.links.length+1) y r,digest) ∈ d) :
      Prefix ctx d p (prev ++ [step]) ⟨⟨y,r,digest⟩ :: cur.links,vals :: cur.responses⟩

theorem Prefix.facts {prev s} (log : Prefix ctx d p prev s) :
    s.links.length = prev.length ∧ cells ctx s.links ⊆ d := by
  induction log with
  | zero => simp [cells]
  | cons _ tape _ _ _ _ link ih =>
    refine ⟨by simp [ih.1],?_⟩
    intro z hz
    rcases List.mem_cons.mp hz with rfl | rest
    · exact link
    rcases List.mem_cons.mp rest with rfl | tail
    · exact tape
    exact ih.2 tail

private theorem step_ok {prev s t step} (typed : Typed d) (log : Prefix ctx d p prev s)
    (small : prev.length < 9) (ok : advance ctx d p s step = some t) :
    Prefix ctx d p (prev ++ [step]) t := by
  unfold advance at ok
  obtain ⟨y,ey,rest⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨vals,ev,tail⟩ := Option.bind_eq_some_iff.mp rest
  split at tail
  · contradiction
  next phase =>
    obtain ⟨r,er,chain⟩ := Option.bind_eq_some_iff.mp tail
    obtain ⟨digest,eh,eq⟩ := Option.bind_eq_some_iff.mp chain
    cases eq
    have tape := found ey
    have bound : 1 ≤ s.links.length+1 ∧ s.links.length+1 ≤ 10 := by rw [log.facts.1];omega
    have dec := decoded bound (typed _ tape)
    rw [dec.1] at ev
    exact .cons log tape dec.2 ev (Classical.byContradiction phase) er (found eh)

theorem prefix_log {xs prev : List Step} {s t : Cursor} (typed : Typed d)
    (log : Prefix ctx d p prev s) (small : prev.length + xs.length ≤ 9)
    (ok : xs.foldlM (advance ctx d p) s = some t) :
    Prefix ctx d p (prev ++ xs) t := by
  induction xs generalizing prev s with
  | nil =>
    rw [List.foldlM_nil] at ok
    cases ok
    simpa using log
  | cons x xs ih =>
    rw [List.foldlM_cons] at ok
    obtain ⟨u,first,rest⟩ := Option.bind_eq_some_iff.mp ok
    rw [List.length_cons] at small
    simpa using ih (step_ok typed log (by omega) first) (by simp;omega) rest

structure Accepted (ctx : Nat) (d : Table) (p : Proof) (o : Owners) (a : Receipt) : Prop where
  history : Prefix ctx d p program a.prior
  nine : a.prior.links.length = 9
  recorded : transcript ctx a.prior.links a.final ⊆ d
  query : QuerySampler.decode (raw (draw ctx a.prior.links) a.final) = some a.queries
  checked : gate o a.prior.responses a.queries = true

set_option maxRecDepth 4096 in
theorem accepted {a : Receipt} (typed : Typed d) (ok : verify ctx d p o = some a) :
    Accepted ctx d p o a := by
  unfold verify at ok
  obtain ⟨s,prior,rest⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨y,ey,tail⟩ := Option.bind_eq_some_iff.mp rest
  have log := prefix_log typed .zero (by decide) prior
  have nine : s.links.length = 9 := log.facts.1
  have final := found ey
  have last := typed _ final
  rw [draw,nine] at last
  have dec := decoded (i := 10) (by decide) last
  have eq : run 10 (materialize 10 y) =
      (QuerySampler.decode (raw (.draw ctx 10 (headDigest s.links)) y)).elim
        Result.exhausted Result.queries := dec.1
  rw [eq] at tail
  cases h : QuerySampler.decode (raw (.draw ctx 10 (headDigest s.links)) y) with
  | none => rw [h] at tail; contradiction
  | some qs =>
    rw [h] at tail
    change (if gate o s.responses qs then some ⟨s,y,qs⟩ else none) = some a at tail
    split at tail
    · next check =>
      cases tail
      refine ⟨log,nine,?_,?_,check⟩
      · exact List.cons_subset.mpr ⟨final,log.facts.2⟩
      · change QuerySampler.decode (raw (draw ctx s.links) y) = some qs
        rw [draw,nine]
        exact h
    · cases tail

open Lean.Grind FixedAirInputs QuerySampler
variable {B K : Type} [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
  [DecidableEq K] {a : Receipt}

def trace (v : Verifier.Profile B K) (policy : Policy) (pub : PublicData K)
    (bad : ¬ Compiled.Satisfiable v.m pub) (typed : Typed d)
    (ok : verify ctx d p o = some a)
    (legal : (d.map output).Nodup →
      Semantics (interpret policy) d ctx a.prior.links a.final (Compiled.Continuation v.m pub v.g)) :
    Verifier.Trace v (interpret policy) d :=
  let h := accepted typed ok
  ⟨ctx,pub,bad,a.prior.links,h.nine,a.final,h.recorded,fun _ hz => typed _ (h.recorded hz),legal⟩

/-- Adaptive fresh oracle reads, including those used to verify a chosen proof.
The accepting leaf supplies the execution and its legal continuation semantics.
History length, membership, message decoding and the alphabet are derived. -/
inductive Execution (v : Verifier.Profile B K) (policy : Policy) :
    Nat → Table → Game.Tree Nat → Prop where
  | reject {n d} : Execution v policy n d (.stop false)
  | accept {n ctx d p o a} (pub : PublicData K) (bad : ¬ Compiled.Satisfiable v.m pub)
      (ok : verify ctx d p o = some a)
      (legal : (d.map output).Nodup → Semantics (interpret policy) d ctx a.prior.links
        a.final (Compiled.Continuation v.m pub v.g)) :
      Execution v policy n d (.stop true)
  | read {n d next} (addr : Address) (pos : 0 < (alphabet.values addr).length)
      (fresh : addr ∉ d.map Prod.fst)
      (branches : ∀ y ∈ alphabet.values addr, Execution v policy n ((addr,y)::d) (next y)) :
      Execution v policy (n+1) d (.read (alphabet.values addr) pos next)

variable {v : Verifier.Profile B K} {policy : Policy}

omit [IsCharP K modulus] in
theorem Execution.run {n tree} (exec : Execution v policy n d tree) (typed : Typed d) :
    Verifier.Classical v (interpret policy) n d tree := by
  induction exec with
  | reject => exact .finish (by simp)
  | accept pub bad ok legal => exact .finish (fun _ => ⟨trace v policy pub bad typed ok legal⟩)
  | read addr pos fresh _ ih =>
    apply Verifier.Classical.read addr pos fresh
    intro y h
    apply ih y h
    intro z hz
    rcases List.mem_cons.mp hz with rfl|m
    · exact h
    exact typed z m

theorem classical {t tree} (exec : Execution v policy t [] tree) :
    Game.prob tree ≤ min 1 ((t:Rat)*delta Game.costs.sum t) :=
  Verifier.classical v (exec.run (by simp [Typed]))

end Fastpq.Security.VerifierSchedule
