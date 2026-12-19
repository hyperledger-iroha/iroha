import Iroha.Isi.Runtime.ObligationHandlers

/-! RegisterContractRuntimeObligationV1. Native dispatch refuses it unconditionally; the executor
enters the kernel operation only with the authenticated contract frame. -/

namespace Iroha.Isi.Runtime.Obligation

/-- The native `Execute` implementation. -/
def registerContractNative (_ : AccountId) (_ : Request) : Prog State Unit := fail .closed

theorem native_refused (a q) (w : World State) : (registerContractNative a q).run w = .error .closed := rfl
theorem native_within (a q) : (registerContractNative a q).Within Effects.none := Prog.Within.fail _

/-- `ContractRuntimeExecutionContext`. -/
structure Frame where
  contract : Nat
  subject : AccountId

/-- Identity checks against the active lifecycle binding. -/
def frameGuards (e : Env) (a : AccountId) (f : Frame) (w : World State) : Guards :=
  let l := w.fam.lifecycles f.contract
  [(fetched w f.contract, .notFound),
   (f.subject == a && l.all (fun l => l.subject == a) && e.subjectOf f.contract == a &&
     w.fam.subjects a == some f.contract, .unauthorized),
   (l.all (fun l => l.activeHash.isSome), .policy), (!w.fam.pendingHook f.contract, .policy),
   ((l.bind Lifecycle.activeHash).all (fun h => (w.fam.manifests (f.contract, h)).any
     (fun m => m.1 == some h && m.2 == some e.lifecycleAbi)), .policy)]

/-- Ordinary admission of the instruction itself under the canonical selection. -/
def admissionGuards (e : Env) (s : State) : Guards :=
  [(decide (s.executing = s.canonical), .policy), ((bindingOf s.canonical e.contractWire).isSome, .policy),
   ((bindingOf s.canonical e.contractWire).all (fun b => !blocking s.canonical b.interface s.height &&
     !blocking s.canonical b.implementation s.height), .policy)]

def contractGuards (e : Env) (a : AccountId) (f : Option Frame) (q : Request) (w : World State) : Guards :=
  let s := w.fam
  (f.isSome, .unauthorized) :: (match f with | some f => frameGuards e a f w | none => []) ++
  admissionGuards e s ++ registrationGuards q.kind q.expiresMs s.nowMs ++ effectGuards q.effects ++
  captureGuards e s.defs s.canonical (wiresOf q.effects) s.height ++
  [(profilesOpen e s.canonical (captureOf e s.defs s.canonical (wiresOf q.effects)) s.height, .policy),
   (e.retained s.defs s.canonical (captureOf e s.defs s.canonical (wiresOf q.effects)), .policy)]

def contractRecord (e : Env) (a : AccountId) (f : Frame) (q : Request) (s : State) : Record :=
  ⟨a, some f.contract, q.kind, s.height, q.expiresMs,
   captureOf e s.defs s.canonical (wiresOf q.effects), committed q.effects⟩

def registerContract (e : Env) (a : AccountId) (f : Option Frame) (q : Request) : Prog State Unit :=
  update (contractGuards e a f q) fun w => match f with
    | some f => { w.fam with records := put w.fam.records a (some (contractRecord e a f q w.fam)) }
    | none => w.fam

structure ContractOk (e : Env) (a : AccountId) (f : Frame) (q : Request) (w : World State) : Prop where
  frame : ∀ g ∈ frameGuards e a f w, g.1 = true
  admission : ∀ g ∈ admissionGuards e w.fam, g.1 = true
  kind : ∀ g ∈ registrationGuards q.kind q.expiresMs w.fam.nowMs, g.1 = true
  effects : ∀ g ∈ effectGuards q.effects, g.1 = true
  capture : ∀ g ∈ captureGuards e w.fam.defs w.fam.canonical (wiresOf q.effects) w.fam.height, g.1 = true
  profiles : profilesOpen e w.fam.canonical
    (captureOf e w.fam.defs w.fam.canonical (wiresOf q.effects)) w.fam.height = true
  retained : e.retained w.fam.defs w.fam.canonical
    (captureOf e w.fam.defs w.fam.canonical (wiresOf q.effects)) = true

theorem registerContract_ok (e a f q) (w w' : World State) :
    (registerContract e a f q).run w = .ok ((), w') ↔
      ∃ x, f = some x ∧ ContractOk e a x q w ∧
        w' = { w with fam := { w.fam with
          records := put w.fam.records a (some (contractRecord e a x q w.fam)) } } := by
  rw [registerContract, update_ok]
  cases f with
  | none => simp [contractGuards]
  | some x =>
    simp only [contractGuards, List.forall_mem_append, List.forall_mem_cons, List.not_mem_nil,
      List.cons_append, false_implies, implies_true, and_true, and_assoc, Option.isSome_some,
      true_and, Option.some.injEq, exists_eq_left']
    constructor
    · rintro ⟨h1, h2, h3, h4, h5, h6, h7, rfl⟩; exact ⟨⟨h1, h2, h3, h4, h5, h6, h7⟩, rfl⟩
    · rintro ⟨k, rfl⟩
      exact ⟨k.frame, k.admission, k.kind, k.effects, k.capture, k.profiles, k.retained, rfl⟩

theorem registerContract_within (e a f q) : (registerContract e a f q).Within Effects.tables :=
  update_within _ _

/-- The record is owned by the exact authenticated subject of an active, unhooked contract whose
manifest names the lifecycle host profile. -/
theorem registerContract_authority {e a f q} {w w' : World State}
    (h : (registerContract e a f q).run w = .ok ((), w')) :
    ∃ x l, f = some x ∧ w.fam.lifecycles x.contract = some l ∧ x.subject = a ∧ l.subject = a ∧
      w.fam.subjects a = some x.contract ∧ w.fam.pendingHook x.contract = false ∧
      ∃ hash, l.activeHash = some hash ∧
        w.fam.manifests (x.contract, hash) = some (some hash, some e.lifecycleAbi) := by
  obtain ⟨x, rfl, k, _⟩ := (registerContract_ok ..).1 h
  have g := k.frame
  simp only [frameGuards, List.forall_mem_cons, List.not_mem_nil, false_implies, implies_true,
    and_true, Bool.and_eq_true, beq_iff_eq, Bool.not_eq_true'] at g
  obtain ⟨g1, ⟨⟨⟨g2, g3⟩, _⟩, g5⟩, g6, g7, g8⟩ := g
  cases hl : w.fam.lifecycles x.contract with
  | none => simp [fetched, hl] at g1
  | some l =>
    rw [hl] at g3 g6 g8
    simp only [Option.all_some, beq_iff_eq] at g3 g6
    cases hh : l.activeHash with
    | none => simp [hh] at g6
    | some hash =>
      simp only [Option.bind_some, hh, Option.all_some] at g8
      refine ⟨x, l, rfl, hl, g2, g3, g5, g7, hash, hh, ?_⟩
      cases hm : w.fam.manifests (x.contract, hash) with
      | none => simp [hm] at g8
      | some m =>
        simp only [hm, Option.any_some, Bool.and_eq_true, beq_iff_eq] at g8
        obtain ⟨m1, m2⟩ := m
        simp only at g8; rw [g8.1, g8.2]

/-- Without the opaque frame nothing is registered. -/
theorem registerContract_needs_frame (e a q) (w w' : World State) :
    (registerContract e a none q).run w ≠ .ok ((), w') := by
  intro h
  obtain ⟨x, hx, _⟩ := (registerContract_ok ..).1 h
  cases hx

end Iroha.Isi.Runtime.Obligation
