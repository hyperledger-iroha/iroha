import FastpqCaptureTrace

/-! Core checks live incarnations in the immutable pre-movement view.
After the callback, each retirement must be terminal for its definition
and incarnation. Project those group checks to each point in the original
write sequence without assuming a live world for every prefix. -/
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture.rs::fn prepare_resolved_quantity_inputs<'a, const FROZEN_SINGLETON: bool, Inputs>(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture.rs::impl QuantityLifecycleOrder {
namespace Fastpq.Security.CaptureGroup
open CaptureLedger (World Writes Row visit plan)
open CaptureEffects (Live Empty)
open CaptureTrace (History)
open FundedTape (Op Effect Tape)
open FundedKey (Asset Port)
open TransferWire (Definition)
open GrantLookup (Key)
set_option maxHeartbeats 1600000
set_option maxRecDepth 8192

def owner : WritePermits.WorldKey → Definition
  | .balance k => k.definition
  | .supply d => d
  | .retire a => a.definition

def unchanged (w v : World) (d : Definition) :=
  v.token d = w.token d ∧ v.supply d = w.supply d ∧
    ∀ k : Key, k.definition = d → v.balances k = w.balances k

variable {w v u : World} {xs : List CaptureLedger.Row} {d : Definition} {t : Tape}
    {e : Effect} {a : Asset}

private theorem off {α β : Type} [DecidableEq α] {x y : α} {a b : β}
    (ne : x ≠ y) : (if x = y then a else b) = b := by simp [ne]

theorem away (run : Writes w xs v) (skip : ∀ r ∈ xs, owner r.key ≠ d) :
    unchanged w v d := by
  induction run with
  | nil => exact ⟨rfl,rfl,fun _ _ => rfl⟩
  | @cons w m v act r rs one _ ih =>
    obtain ⟨token,supply,balances⟩ := ih (fun x mem => skip x (List.mem_cons_of_mem _ mem))
    have neq := skip r List.mem_cons_self
    unfold unchanged
    rw [token,supply]
    refine ⟨?_,?_,fun k eq => ?_⟩
    · cases act <;> simp only [CaptureLedger.mutate] at one <;> try split at one
      all_goals cases one
      all_goals first | rfl | exact off (Ne.symm neq)
    · cases act <;> simp only [CaptureLedger.mutate] at one <;> try split at one
      all_goals cases one
      all_goals first | rfl | exact off (Ne.symm neq)
    · rw [balances k eq]
      cases act <;> simp only [CaptureLedger.mutate] at one <;> try split at one
      all_goals cases one
      all_goals first | rfl | exact off (fun h => neq ((congrArg GrantLookup.Key.definition h).symm.trans eq))

def Ready (w : World) (e : Effect) :=
  w.token e.asset.definition = some e.asset.token ∧ e.asset = e.op.ports.2.asset ∧
    (e.op.ports.1 = e.op.ports.2 → e.op.values.after₀.raw = e.op.values.before₁.raw)

/-- Equivalent to testing that the last ordinal in every retired asset
group is the only retirement in that group. -/
def Terminal : Tape → Prop
  | [] => True
  | e::es => (∀ a, e.op = .retire a → ∀ f ∈ es, f.asset ≠ a) ∧ Terminal es

def Cleared (v : World) (t : Tape) :=
  ∀ e ∈ t, ∀ a, e.op = .retire a → Empty v a.definition

theorem same_definition {a₁ : Effect} (x : Ready w e) (y : Ready w a₁)
    (eq : e.asset.definition = a₁.asset.definition) : e.asset = a₁.asset := by
  have tokens := x.1.symm.trans ((congrArg w.token eq).trans y.1)
  exact (Asset.mk.injEq ..).mpr ⟨eq,Option.some.inj tokens⟩

theorem owners (ready : Ready w e) (r : CaptureLedger.Row) (mem : r ∈ visit e.op) :
    owner r.key = e.asset.definition := by
  have eq := ready.2.1
  unfold Effect.asset at eq ⊢
  cases h : e.op <;> rw [h] at eq mem
  all_goals simp only [Op.ports,Port.asset,Asset.mk.injEq] at eq ⊢
  all_goals simp only [visit] at mem
  all_goals try split at mem
  all_goals simp only [List.mem_cons,List.not_mem_nil,or_false] at mem
  all_goals first | subst r; rfl | rcases mem with rfl | rfl <;> first | rfl | exact eq.1.symm

theorem token {op : Op} (run : Writes w (visit op) u)
    (skip : ∀ a, op = .retire a → a.definition ≠ d) :
    u.token d = w.token d := by
  have fixed : ∀ x ∈ visit op, ∀ a, x.key = .retire a → a.definition ≠ d := by
    cases op <;> simp only [visit] <;> try split
    all_goals simp_all
  generalize visit op = rs at run fixed
  induction run with
  | nil => rfl
  | @cons w m v act r rs one tail ih =>
    rw [ih (fun s mem => fixed s (List.mem_cons_of_mem _ mem))]
    have own := fixed r List.mem_cons_self
    cases act <;> simp only [CaptureLedger.mutate] at one <;> try split at one
    all_goals cases one
    all_goals first | rfl | exact off (Ne.symm (own _ rfl))

theorem next (seen : Writes w (visit e.op) u)
    (ready : ∀ f ∈ e::t, Ready w f) (last : Terminal (e::t)) :
    ∀ f ∈ t, Ready u f := by
  intro f mem
  have initial := ready e List.mem_cons_self
  have old := ready f (List.mem_cons_of_mem e mem)
  refine ⟨?_,old.2⟩
  rw [token seen,old.1]
  intro a eq same
  have ha : e.asset = a := by simp [FundedTape.Effect.asset,eq,Op.ports,Port.asset]
  exact last.1 a eq f mem ((same_definition initial old
    ((congrArg Asset.definition ha).trans same)).symm.trans ha)

theorem live (seen : Writes w (visit e.op) u) (tail : Writes u (plan t) v)
    (ready : ∀ f ∈ e::t, Ready w f) (last : Terminal (e::t)) (empty : Cleared v (e::t)) :
    Live w e.op := by
  have initial := ready e List.mem_cons_self
  refine ⟨initial.1,initial.2.1,initial.2.2,?_⟩
  intro a eq
  have ha : e.asset = a := by simp [FundedTape.Effect.asset,eq,Op.ports,Port.asset]
  have no : ∀ r ∈ plan t, owner r.key ≠ a.definition := by
    intro r mem
    obtain ⟨f,hit,occ⟩ := List.mem_flatMap.mp mem
    have old := ready f (List.mem_cons_of_mem e hit)
    rw [owners old r occ]
    intro same
    exact last.1 a eq f hit ((same_definition old initial
      (same.trans (congrArg Asset.definition ha.symm))).trans ha)
  have same := (away tail no).2.2
  rw [eq] at seen
  have endState := (CaptureLedger.retired seen).2.2
  intro k hk
  have clean := empty e List.mem_cons_self a eq k hk
  rw [same k hk,endState] at clean
  exact clean

theorem replay (seen : Writes w (plan t) v) (ready : ∀ e ∈ t, Ready w e)
    (last : Terminal t) (empty : Cleared v t) : CaptureTrace.History w t v := by
  induction t generalizing w with
  | nil => cases seen; exact .nil _
  | cons e t ih =>
    change Writes w (visit e.op ++ plan t) v at seen
    obtain ⟨u,one,tail⟩ := CaptureLedger.split seen
    exact .cons (CaptureEffects.actual (live one tail ready last empty) one)
      (ih tail (next one ready last) last.2 (fun f hit => empty f (List.mem_cons_of_mem e hit)))

theorem append {xs ys : Tape} (a : CaptureTrace.History w xs u) (b : CaptureTrace.History u ys v) :
    CaptureTrace.History w (xs ++ ys) v := by
  induction a with
  | nil => exact b
  | cons step _ ih => exact .cons step (ih b)

end Fastpq.Security.CaptureGroup
