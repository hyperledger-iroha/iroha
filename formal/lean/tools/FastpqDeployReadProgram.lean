import FastpqDeployAliasStore

/-! One synchronous lookup can perform several decodes of the same
key. Each read can consume state or stop execution before entering
the next continuation. The recorded path is derived from the lookup
program. Its order is not a separately supplied transcript. -/
-- Rust: crates/iroha_core/src/sns.rs::fn resolve_active_dataspace_by_id(
-- Rust: crates/iroha_core/src/sns.rs::fn decode_record_for_selector(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn unique_account_dataspace_hint(
namespace Fastpq.Security.DeployReadProgram
open Iroha
open DeployAliasStore (Record Read)
set_option maxHeartbeats 650000
set_option maxRecDepth 8000

abbrev Entry := String × Read

inductive Program (α : Type) where
  | finish (r : Except Err α)
  | request (key : String) (stored : Read) (next : Record → Program α)

def Program.thenDo : Program α → (α → Program β) → Program β
  | .finish (.ok a), f => f a
  | .finish (.error e), _ => .finish (.error e)
  | .request k v next, f => .request k v fun row => (next row).thenDo f

instance : Monad Program where
  pure a := .finish (.ok a)
  bind := Program.thenDo

def ask (key : String) (v : Read) : Program Record := .request key v pure
def done (r : Except Err α) : Program α := .finish r

/-- Forget the refusal owner only at the old, two-outcome ISI boundary.
Both a local refusal and a malformed read prevent success there. -/
def erase : Program α → Except Err α
  | .finish r => r
  | .request _ (.record r) k => erase (k r)
  | .request _ _ _ => .error .malformed

def path : Program α → List Entry
  | .finish _ => []
  | .request k r next =>
    (k,r) :: (match r with | .record row => path (next row) | _ => [])

theorem erase_ask (k v) : erase (ask k v) =
    (match v with | .record r => .ok r | _ => .error .malformed) := by
  cases v <;> rfl

theorem erase_bind (p : Program α) (k : α → Program β) :
    erase (p >>= k) = (erase p >>= fun a => erase (k a)) := by
  induction p with
  | finish r => cases r <;> rfl
  | request key v next ih =>
    cases v with
    | record row => exact ih row
    | _ => rfl

theorem erase_done (r : Except Err α) : erase (done r) = r := rfl
theorem erase_pure (r : α) : erase (pure r) = pure r := rfl

/-- An enclosing budget can refuse any individual invocation. The native
observer supplies the transition and its original local handle. The
stored read can itself carry a decoder refusal on a funded invocation. -/
abbrev Gate (σ : Type) := σ → String → σ × Option Nat

def allow : Gate σ := fun s _ => (s,none)

inductive Answer (α : Type) where
  | completed (r : Except Err α)
  | deferred (key : String) (owner : Nat)

/-- The call thread stops immediately on a local refusal. Missing keys
and catalog-only lookups do not issue decode requests. -/
def run (g : Gate σ) (s : σ) : Program α → σ × Answer α
  | .finish r => (s,.completed r)
  | .request k v next =>
    let (s',reply) := g s k
    match reply with
    | some owner => (s',.deferred k owner)
    | none =>
      match v with
      | .deferred owner => (s',.deferred k owner)
      | .malformed => (s',.completed (.error .malformed))
      | .record row => run g s' (next row)

def refusal (r : Read) : Option Nat :=
  match r with | .deferred o => some o | _ => none

def step (g : Gate σ) (s : σ) (e : Entry) :=
  let p := g s e.1
  (p.1,p.2.orElse fun _ => refusal e.2)

def first (g : Gate σ) (s : σ) : List Entry → σ × Option (String × Nat)
  | [] => (s,none)
  | e::es =>
    match step g s e with
    | (t,none) => first g t es
    | (t,some o) => (t,some (e.1,o))

def result (out : σ × Option (String × Nat)) (r : Except Err α) : σ × Answer α :=
  match out with
  | (t,none) => (t,.completed r)
  | (t,some (k,o)) => (t,.deferred k o)

theorem ordered (g : Gate σ) (s : σ) (p : Program α) :
    run g s p = result (first g s (path p)) (erase p) := by
  induction p generalizing s with
  | finish => rfl
  | request k v next ih =>
    cases h : g s k with
    | mk t q =>
      cases q <;> cases v <;> simp only [run,path,first,step,h,Option.orElse,refusal]
      all_goals first | rfl | exact ih _ _

theorem pass {g : Gate σ} {s t : σ} {p : Program α} {r} :
    run g s p = (t,.completed r) ↔ first g s (path p) = (t,none) ∧ erase p = r := by
  rw [ordered]
  rcases h : first g s (path p) with ⟨_,_|⟨k,o⟩⟩ <;> simp [result]

theorem stopped {g : Gate σ} {s t : σ} {p : Program α} {k o} :
    run g s p = (t,.deferred k o) ↔ first g s (path p) = (t,some (k,o)) := by
  rw [ordered]
  rcases h : first g s (path p) with ⟨_,_|⟨k,o⟩⟩ <;> simp [result]

/-- An accepted ledger result cannot have used a locally deferred
stored row. Resource checks can still stop that very call at run time. -/
theorem funded (p : Program α) (s : σ) {a} (ok : erase p = .ok a) :
    run allow s p = (s,.completed (.ok a)) := by
  induction p with
  | finish r => cases ok; rfl
  | request k v next ih =>
    cases v with
    | record r => exact ih r ok
    | _ => cases ok

/-- Characterization by a completed prefix and the next, refused
occurrence. The state depends on the prefix, even for repeated keys. -/
theorem prefix_iff (g : Gate σ) (s t : σ) (es : List Entry) (k : String) (o : Nat) :
    first g s es = (t,some (k,o)) ↔ ∃ xs r ys mid,
      es = xs ++ (k,r) :: ys ∧ first g s xs = (mid,none) ∧
      step g mid (k,r) = (t,some o) := by
  constructor
  · induction es generalizing s with
    | nil => intro h; cases h
    | cons e es ih =>
      rw [first]
      rcases h : step g s e with ⟨z,_|a⟩
      · intro rest
        obtain ⟨xs,r,ys,u,rfl,done,ref⟩ := ih z rest
        exact ⟨e::xs,r,ys,u,rfl,by rw [first,h]; exact done,ref⟩
      · intro eq
        simp only [Prod.mk.injEq,Option.some.injEq] at eq
        rcases e with ⟨j,r⟩
        obtain ⟨rfl,rfl,rfl⟩ := eq
        exact ⟨[],r,es,s,rfl,rfl,h⟩
  · rintro ⟨xs,r,ys,u,rfl,done,ref⟩
    induction xs generalizing s with
    | nil =>
      cases done
      rw [List.nil_append,first,ref]
    | cons e xs ih =>
      rw [List.cons_append,first]
      rw [first] at done
      rcases h : step g s e with ⟨z,_|a⟩ <;> rw [h] at done
      · exact ih z done
      · cases done

#print axioms erase_ask
#print axioms erase_bind
#print axioms ordered
#print axioms pass
#print axioms stopped
#print axioms funded
#print axioms prefix_iff
end Fastpq.Security.DeployReadProgram
