import Iroha.Isi.Runtime.Triggers

/-! RegisterTriggerC10V1 and RegisterCurrentBindingTriggerV1. Created events and the lifecycle journal
are events; the prepared-program cache holds no consensus value. A generation overflow panics in Rust,
so it has no successor here. -/

namespace Iroha.Isi.Runtime.Triggers
open Obligation (bindingOf blocking)

/-! ## C10 -/

/-- A new trigger requires the service and its own open registration binding in the
executing selection. The ordinary ABI is available even when this service is closed. -/
def c10RegistrationOpen (e : Env) (s : State) : Bool :=
  e.c10ServicesProfiles.contains s.executing.services &&
    (bindingOf s.executing e.triggerWire).any fun b =>
      e.c10Implementations.contains b.implementation &&
        !blocking s.executing b.interface s.height && !blocking s.executing b.implementation s.height

def c10Guards (e : Env) (ids : List Nat) (a : AccountId) (r : Action) (w : World State) : Guards :=
  (c10RegistrationOpen e w.fam, .closed) :: metadataGuards e ids false a r w ++
  [((w.fam.rows r.id).isNone && (w.fam.c10 r.id).isNone, .alreadyExists),
   ((prepare e false w.fam r).isSome, .policy), (decide (w.fam.generation < u64Max), .arithmetic)]

def c10After (e : Env) (a : AccountId) (r : Action) (s : State) : State :=
  { s with
    c10 := put s.c10 r.id (some (newRow a r s))
    candidates := if r.kind = .byCall then s.candidates else put s.candidates r.id (some r.kind)
    generation := s.generation + 1
    generations := put s.generations r.id (some (s.generation + 1))
    consents := match (prepare e false s r).join with
      | some x => put s.consents r.id (some x)
      | none => s.consents
    c10Mark := true }

def registerC10 (e : Env) (ids : List Nat) (a : AccountId) (r : Action) : Prog State Unit :=
  update (c10Guards e ids a r) (fun w => c10After e a r w.fam)

structure C10Ok (e : Env) (ids : List Nat) (a : AccountId) (r : Action) (w : World State) : Prop where
  registration : c10RegistrationOpen e w.fam = true
  metadata : ∀ g ∈ metadataGuards e ids false a r w, g.1 = true
  fresh : w.fam.rows r.id = none ∧ w.fam.c10 r.id = none
  consent : (prepare e false w.fam r).isSome = true
  generation : w.fam.generation < u64Max

theorem registerC10_ok (e ids a r) (w w' : World State) :
    (registerC10 e ids a r).run w = .ok ((), w') ↔
      C10Ok e ids a r w ∧ w' = { w with fam := c10After e a r w.fam } := by
  rw [registerC10, update_ok]
  simp only [c10Guards, List.cons_append, List.forall_mem_cons, List.forall_mem_append,
    List.not_mem_nil, false_implies, implies_true, and_true, Bool.and_eq_true,
    Option.isNone_iff_eq_none, decide_eq_true_eq, and_assoc]
  constructor
  · rintro ⟨h1, h2, h3, h4, h5, h6, rfl⟩; exact ⟨⟨h1, h2, ⟨h3, h4⟩, h5, h6⟩, rfl⟩
  · rintro ⟨k, rfl⟩; exact ⟨k.registration, k.metadata, k.fresh.1, k.fresh.2, k.consent, k.generation, rfl⟩

theorem registerC10_selected {e ids a r} {w w' : World State}
    (h : (registerC10 e ids a r).run w = .ok ((), w')) :
    w.fam.executing.services ∈ e.c10ServicesProfiles ∧
      ∃ b, bindingOf w.fam.executing e.triggerWire = some b ∧
        b.implementation ∈ e.c10Implementations ∧
        blocking w.fam.executing b.interface w.fam.height = false ∧
        blocking w.fam.executing b.implementation w.fam.height = false := by
  have gate := ((registerC10_ok ..).1 h).1.registration
  cases hb : bindingOf w.fam.executing e.triggerWire <;>
    simp [c10RegistrationOpen, hb, and_assoc] at gate ⊢
  exact gate

theorem registerC10_within (e ids a r) : (registerC10 e ids a r).Within Effects.tables := update_within _ _

/-! ## Baseline trigger with explicit current-binding consent -/

def storeGuards (s : State) (ids : List Nat) (r : Action) : Guards :=
  (match r.kind with
   | .data => [((s.rows r.id).isNone, .alreadyExists), (decide (baselineCount s ids .data < 4096), .policy),
       (decide (ownedCount s ids r.owner < 64), .policy)]
   | .time => [(decide (baselineCount s ids .time < 4096) || (s.rows r.id).isSome, .policy)]
   | _ => []) ++
  [((s.rows r.id).isNone, .alreadyExists), (!r.proved, .closed),
   (r.ivm.all (fun h => decide (s.blobs h < u64Max)), .arithmetic), (decide (s.generation < u64Max), .arithmetic)]

def currentGuards (e : Env) (ids : List Nat) (a : AccountId) (r : Action) (w : World State) : Guards :=
  requireEnabled e w.fam ++ metadataGuards e ids true a r w ++
  [((w.fam.c10 r.id).isNone, .alreadyExists), ((prepare e true w.fam r).isSome, .policy)] ++ storeGuards w.fam ids r

def isActive (r : Action) : Bool := r.repeats != some 0 && r.enabled

def currentAfter (e : Env) (a : AccountId) (r : Action) (s : State) : State :=
  { s with
    rows := put s.rows r.id (some (newRow a r s))
    active := put s.active r.id (isActive r)
    indexed := if r.kind = .data then put s.indexed r.id (some r.filter) else s.indexed
    generation := s.generation + 1
    generations := put s.generations r.id (some (s.generation + 1))
    eligibility := if r.kind = .data
      then put s.eligibility r.id (some (if isActive r then s.generation + 1 else u64Max)) else s.eligibility
    blobs := match r.ivm with
      | some h => put s.blobs h (s.blobs h + 1)
      | none => s.blobs
    consents := match (prepare e true s r).join with
      | some x => put s.consents r.id (some x)
      | none => s.consents }

def registerCurrent (e : Env) (ids : List Nat) (a : AccountId) (r : Action) : Prog State Unit :=
  update (currentGuards e ids a r) (fun w => currentAfter e a r w.fam)

structure CurrentOk (e : Env) (ids : List Nat) (a : AccountId) (r : Action) (w : World State) : Prop where
  enabled : service e w.fam = some true ∧ currentExecution w.fam = true
  metadata : ∀ g ∈ metadataGuards e ids true a r w, g.1 = true
  fresh : w.fam.c10 r.id = none
  consent : (prepare e true w.fam r).isSome = true
  store : ∀ g ∈ storeGuards w.fam ids r, g.1 = true

theorem registerCurrent_ok (e ids a r) (w w' : World State) :
    (registerCurrent e ids a r).run w = .ok ((), w') ↔
      CurrentOk e ids a r w ∧ w' = { w with fam := currentAfter e a r w.fam } := by
  rw [registerCurrent, update_ok]
  simp only [currentGuards, requireEnabled, List.forall_mem_cons, List.forall_mem_append,
    List.not_mem_nil, false_implies, implies_true, and_true, beq_iff_eq,
    Option.isNone_iff_eq_none, and_assoc]
  constructor
  · rintro ⟨h1, h2, h3, h4, h5, h6, rfl⟩; exact ⟨⟨⟨h1, h2⟩, h3, h4, h5, h6⟩, rfl⟩
  · rintro ⟨k, rfl⟩; exact ⟨k.enabled.1, k.enabled.2, k.metadata, k.fresh, k.consent, k.store, rfl⟩

theorem registerCurrent_within (e ids a r) : (registerCurrent e ids a r).Within Effects.tables :=
  update_within _ _

/-! ## Authority and consent -/

theorem metadata_authority {e ids cur a r} {w : World State}
    (h : ∀ g ∈ metadataGuards e ids cur a r w, g.1 = true) :
    w.fam.height = 1 ∨ a = r.owner ∨ w.authz.holds a (registerPerm r.owner) = true := by
  have := h (mayRegister w a r, .unauthorized) (by simp [metadataGuards])
  simpa [mayRegister, Bool.or_eq_true, or_assoc] using this

theorem metadata_admitted {e ids cur a r} {w : World State}
    (h : ∀ g ∈ metadataGuards e ids cur a r w, g.1 = true) :
    w.fam.height = 1 ∨ w.fam.registrars = .absent ∨ ∃ l, w.fam.registrars = .listed l ∧ a ∈ l := by
  have := h (admitted w.fam a, .unauthorized) (by simp [metadataGuards])
  simpa [admitted, Registry.TriggerPolicy.admitted_iff] using this

theorem metadata_scope {e ids cur a r} {w : World State}
    (h : ∀ g ∈ metadataGuards e ids cur a r w, g.1 = true) (hd : r.kind = .data) :
    (w.fam.ownsScope r.owner r.filter = true ∨ globalPerm r.owner ∈ w.authz.direct a) ∧
      total w.fam ids .data < 4096 ∧ ownedCount w.fam ids r.owner + ownedCandidates w.fam ids r.owner < 64 := by
  have hs : ∀ g ∈ scopeGuards w ids a r, g.1 = true := fun g m => h g (by simp [metadataGuards, m])
  simpa [scopeGuards, hd] using hs

theorem registerC10_authority {e ids a r} {w w' : World State}
    (h : (registerC10 e ids a r).run w = .ok ((), w')) :
    w.fam.height = 1 ∨ a = r.owner ∨ w.authz.holds a (registerPerm r.owner) = true :=
  metadata_authority ((registerC10_ok ..).1 h).1.metadata
theorem registerCurrent_authority {e ids a r} {w w' : World State}
    (h : (registerCurrent e ids a r).run w = .ok ((), w')) :
    w.fam.height = 1 ∨ a = r.owner ∨ w.authz.holds a (registerPerm r.owner) = true :=
  metadata_authority ((registerCurrent_ok ..).1 h).1.metadata
/-- Both instructions ask the committed list about the submitting account, after the checks that open
them and before every other registration rule. -/
theorem registerC10_admitted {e ids a r} {w w' : World State}
    (h : (registerC10 e ids a r).run w = .ok ((), w')) :
    w.fam.height = 1 ∨ w.fam.registrars = .absent ∨ ∃ l, w.fam.registrars = .listed l ∧ a ∈ l :=
  metadata_admitted ((registerC10_ok ..).1 h).1.metadata
theorem registerCurrent_admitted {e ids a r} {w w' : World State}
    (h : (registerCurrent e ids a r).run w = .ok ((), w')) :
    w.fam.height = 1 ∨ w.fam.registrars = .absent ∨ ∃ l, w.fam.registrars = .listed l ∧ a ∈ l :=
  metadata_admitted ((registerCurrent_ok ..).1 h).1.metadata
theorem registerC10_scope {e ids a r} {w w' : World State} (h : (registerC10 e ids a r).run w = .ok ((), w'))
    (hd : r.kind = .data) : (w.fam.ownsScope r.owner r.filter = true ∨ globalPerm r.owner ∈ w.authz.direct a) ∧
      total w.fam ids .data < 4096 ∧ ownedCount w.fam ids r.owner + ownedCandidates w.fam ids r.owner < 64 :=
  metadata_scope ((registerC10_ok ..).1 h).1.metadata hd
theorem registerCurrent_scope {e ids a r} {w w' : World State} (h : (registerCurrent e ids a r).run w = .ok ((), w'))
    (hd : r.kind = .data) : (w.fam.ownsScope r.owner r.filter = true ∨ globalPerm r.owner ∈ w.authz.direct a) ∧
      total w.fam ids .data < 4096 ∧ ownedCount w.fam ids r.owner + ownedCandidates w.fam ids r.owner < 64 :=
  metadata_scope ((registerCurrent_ok ..).1 h).1.metadata hd

/-- The stored consent always belongs to the trigger's owner; explicit current-binding registration
always stores one, and only when no retained execution context is borrowed. -/
theorem registerCurrent_consent {e ids a r} {w w' : World State}
    (h : (registerCurrent e ids a r).run w = .ok ((), w')) :
    currentExecution w.fam = true ∧ ∃ x, e.identity r = some x ∧
      w'.fam.consents r.id = some ⟨r.owner, x, .currentBindings⟩ := by
  obtain ⟨k, rfl⟩ := (registerCurrent_ok ..).1 h
  refine ⟨k.enabled.2, ?_⟩
  have c := k.consent
  simp only [prepare, k.enabled.1, k.enabled.2, if_true] at c
  cases hi : e.identity r with
  | none => simp [hi] at c
  | some x => exact ⟨x, rfl, by simp [currentAfter, prepare, k.enabled.1, k.enabled.2, hi]⟩

end Iroha.Isi.Runtime.Triggers
