import Fastpq.Security.DeepMessages
import Fastpq.Security.LeafReader
import Fastpq.Security.VerifierSchedule

/-! A parser for q77. Replay the fixed commitments from oldest to newest,
including each previous raw draw. At the current challenge the parser
allows every possible continuation of the reconstructed protocol. It
never consults a future tape or takes a legality predicate as an input. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_digest(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.DeepReplay
open Oracle OracleStep DeepScript
open LeafReader (Message)
open VerifierSchedule (alphabet interpret Policy raw width all_raw unpackWords)
open DecoderRefinement (roundWords)
noncomputable section
open scoped Classical

abbrev Program := Script Message
abbrev Cursor := Nat → Program

def advance (n : Nat) (msg : Message) : Program → Option Cursor
  | .done _ => none
  | .draw k enabled child =>
    if k = n ∧ enabled msg then some (fun y => child msg (unpackWords n y)) else none

def replay (p : Program) : List (Link × Message) → Option Cursor
  | [] => some (fun _ => p)
  | (l,msg) :: rest => do
    let prev ← replay p rest
    advance (roundWords (rest.length+2)) msg (prev l.raw)

/-- A single interpreter works for every public context. -/
def policy (p : Nat → Program) : Policy where
  legal a views y h := Legal (match a,views with
    | .draw ctx _ _, some vs =>
      ((replay (p ctx) (vs.map (fun z => (z.1,LeafReader.read ctx z.2)))).getD
        (fun _ => .done False)) y
    | _,_ => .done False) h
  reject _ _ _ := .reject

def atPrefix (p : Nat → Program) (ctx : Nat) (d : Table) (ls : List Link) :=
  replay (p ctx) (ls.map (fun l => (l,LeafReader.fixed ctx d l)))

/-- A successful replay is a single path, fixed by the table and final
raw draw. Its last test is the query verifier on the recovered leaves. -/
def Accepts (p : Nat → Program) (ctx : Nat) (d : Table) (ls : List Link) (y : Nat) :=
  ∃ (c : Cursor) (test : Prop), atPrefix p ctx d ls = some c ∧ c y = .done test ∧ test

variable {p : Nat → Program} {ctx : Nat} {d : Table} {ls : List Link} {c : Cursor}

theorem previous {l : Link} (atNext : atPrefix p ctx d (l::ls) = some c) :
    ∃ prev, atPrefix p ctx d ls = some prev ∧
      advance (width (draw ctx (l::ls))) (LeafReader.fixed ctx d l) (prev l.raw) = some c := by
  unfold atPrefix at atNext
  rw [List.map_cons,replay,List.length_map] at atNext
  exact Option.bind_eq_some_iff.mp atNext

theorem suffix {prev : List Link} (sub : prev <:+ ls) (ok : atPrefix p ctx d ls = some c) :
    ∃ k, atPrefix p ctx d prev = some k := by
  obtain ⟨more,rfl⟩ := sub
  induction more generalizing c with
  | nil => exact ⟨_,ok⟩
  | cons l more ih =>
    obtain ⟨prior,h,_⟩ := previous (l := l) (ls := more ++ prev) ok
    exact ih h

private theorem scheduled (a : Address) (f : Frontier alphabet a) (n : Nat) :
    (schedule n f).legal = f.legal ∧ (schedule n f).raw = f.raw := by
  unfold schedule
  split <;> exact ⟨rfl,rfl⟩

theorem legal (size : ls.length ≤ 9) (ok : atPrefix p ctx d ls = some c)
    (y : Nat) (h : History) :
    (direct (interpret (policy p)) d ctx ls).legal y h ↔ Legal (c y) h := by
  rw [direct,(scheduled _ _ _).1]
  change Legal (((replay (p ctx) ((roots d (ls.length+1) ls 44).map
    (fun z => (z.1,LeafReader.read ctx z.2)))).getD (fun _ => .done False)) y) h ↔ _
  rw [LeafReader.stable ctx d ls size]
  unfold atPrefix at ok
  rw [ok]
  rfl

private theorem ask_eq (f : Frontier alphabet a) (k : List Nat → History)
    (eq : f.raw = raw a) :
    f.ask k = .read (Sampling.rawTapes (width a)) (positive _) k := by
  have h := (congrArg (List.map · (alphabet.values a)) eq).trans (all_raw a)
  unfold Frontier.ask
  simp only [h]

theorem assemble {s : Program} {m : Message} {n : Nat} {k : List Nat → History}
    (go : advance n m s = some c)
    (branches : ∀ r ∈ Sampling.rawTapes n, ∃ y, unpackWords n y = r ∧ Legal (c y) (k r)) :
    Legal s (.read (Sampling.rawTapes n) (positive _) k) := by
  cases s with
  | done => contradiction
  | draw j e next =>
    rw [advance] at go
    split at go
    · next enabled =>
      obtain ⟨rfl,valid⟩ := enabled
      cases go
      apply Legal.ask m valid
      intro r hr
      obtain ⟨y,rfl,hit⟩ := branches r hr
      exact hit
    · contradiction

/-- Extending a prefix preserves legality for every branch on the
raw support. Earlier roots give the same messages even at smaller fuel. -/
theorem semantic {y : Nat} {initial : History → Prop} (nine : ls.length = 9)
    (ok : Accepts p ctx d ls y) (start : ∀ h, Legal (p ctx) h → initial h) :
    Semantics (interpret (policy p)) d ctx ls y initial := by
  obtain ⟨last,test,endAt,done,yes⟩ := ok
  constructor
  · intro z _ h lh
    exact start h ((legal (p := p) (ctx := ctx) (d := d) (ls := [])
      (c := fun _ => p ctx) (by simp) rfl z h).mp lh)
  · intro l prev sub k choices
    have len := sub.length_le
    rw [nine] at len
    obtain ⟨next,ok'⟩ := suffix sub endAt
    obtain ⟨prior,before,go⟩ := previous ok'
    have le : prev.length ≤ 9 := by rw [List.length_cons] at len; omega
    apply (legal le before l.raw _).mpr
    have readEq : (direct (interpret (policy p)) d ctx (l::prev)).raw =
        raw (draw ctx (l::prev)) := (scheduled _ _ _).2
    rw [ask_eq _ _ readEq]
    apply assemble go
    intro r hr
    rw [← all_raw] at hr
    obtain ⟨z,hz,rfl⟩ := List.mem_map.mp hr
    have chosen := choices z hz
    rw [readEq] at chosen
    exact ⟨z,rfl,(legal len ok' z _).mp chosen⟩
  · apply (legal (Nat.le_of_eq nine) endAt y _).mpr
    rw [done]
    exact .accept yes

end
end Fastpq.Security.DeepReplay
