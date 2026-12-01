import Iroha.Isi.Nexus.FeeState

/-! Program creation, pause, closing and beneficiary enrollment. -/

namespace Iroha.Isi.Nexus.Fee

def State.setProgram (s : State) (p : ProgramId) (r : Program) : State :=
  { s with programs := s.programs.put p r }

/-! ## Create -/

/-- `CreateFeeSponsorProgram`: the whole record is the caller's. -/
def Create.guards (a : AccountId) (r : Program) (w : W) : Guards :=
  [(manages w a r.id, .unauthorized), (w.ledger.account r.id.sponsor, .notFound),
   (w.ledger.account r.payout, .notFound),
   (r.lifecycle == .staged && r.active.isNone && r.staged.isNone && r.scheduled.isNone, .malformed),
   ((w.fam.programs.get r.id).isNone, .alreadyExists)]

def Create.exec (a : AccountId) (r : Program) : Prog State Unit := do
  let w ← view
  checkAll (Create.guards a r w)
  setFam (w.fam.setProgram r.id r)

theorem Create.ok_iff (a : AccountId) (r : Program) (w w' : W) :
    (Create.exec a r).run w = .ok ((), w') ↔
      (Create.guards a r w).hold ∧ w' = { w with fam := w.fam.setProgram r.id r } := by
  isi_ok [Create.exec, checkAll_ok]

theorem Create.within (a : AccountId) (r : Program) :
    (Create.exec a r).Within Effects.tables := by
  unfold Create.exec; effects [checkAll_within]

theorem Create.authority {a r w w'} (h : (Create.exec a r).run w = .ok ((), w')) :
    manages w a r.id = true := ((ok_iff ..).1 h).1.nth 0 rfl

/-- An identifier is created once: closed programs stay as tombstones. -/
theorem Create.fresh {a r w w'} (h : (Create.exec a r).run w = .ok ((), w')) :
    w.fam.programs.get r.id = none ∧ w'.fam.programs.get r.id = some r ∧
      r.lifecycle = .staged ∧ r.active = none ∧ r.staged = none ∧ r.scheduled = none := by
  obtain ⟨hg, rfl⟩ := (ok_iff ..).1 h
  have h1 := hg.nth 4 rfl
  have h2 := hg.nth 3 rfl
  simp only [Option.isNone_iff_eq_none, Bool.and_eq_true, beq_iff_eq] at h1 h2
  exact ⟨h1, by simp [State.setProgram], h2.1.1.1, h2.1.1.2, h2.1.2, h2.2⟩

/-! ## Pause and begin closing -/

/-- A lifecycle change of a managed program. -/
def change (a : AccountId) (p : ProgramId) (from_ : Lifecycle) (f : Program → Program) :
    Prog State Unit := do
  let w ← view
  require (manages w a p) .unauthorized
  let r ← expect (w.fam.programs.get p) .notFound
  require (r.lifecycle == from_) .policy
  setFam (w.fam.setProgram p (f r))

theorem change_ok {a p from_ f} {w w' : W} : (change a p from_ f).run w = .ok ((), w') ↔
    manages w a p = true ∧ ∃ r, w.fam.programs.get p = some r ∧ r.lifecycle = from_ ∧
      w' = { w with fam := w.fam.setProgram p (f r) } := by
  isi_ok [change]

theorem change_within {a p from_ f} : (change a p from_ f).Within Effects.tables := by
  unfold change; effects

def Program.pause (r : Program) : Program := { r with lifecycle := .paused, scheduled := none }

/-- `PauseFeeSponsorProgram`: an active program stops paying; a scheduled switch is cancelled. -/
def Pause.exec (a : AccountId) (p : ProgramId) : Prog State Unit := change a p .active Program.pause

theorem Pause.ok_iff (a : AccountId) (p : ProgramId) (w w' : W) :
    (Pause.exec a p).run w = .ok ((), w') ↔
    manages w a p = true ∧ ∃ r, w.fam.programs.get p = some r ∧ r.lifecycle = .active ∧
      w' = { w with fam := w.fam.setProgram p r.pause } := change_ok

theorem Pause.within (a : AccountId) (p : ProgramId) :
    (Pause.exec a p).Within Effects.tables := change_within

theorem Pause.authority {a p w w'} (h : (Pause.exec a p).run w = .ok ((), w')) :
    manages w a p = true := ((ok_iff ..).1 h).1

def Program.beginClose (r : Program) : Program :=
  { r with lifecycle := .closing, staged := none, scheduled := none }

/-- `BeginCloseFeeSponsorProgram`: only from paused. -/
def BeginClose.exec (a : AccountId) (p : ProgramId) : Prog State Unit :=
  change a p .paused Program.beginClose

theorem BeginClose.ok_iff (a : AccountId) (p : ProgramId) (w w' : W) :
    (BeginClose.exec a p).run w = .ok ((), w') ↔
    manages w a p = true ∧ ∃ r, w.fam.programs.get p = some r ∧ r.lifecycle = .paused ∧
      w' = { w with fam := w.fam.setProgram p r.beginClose } := change_ok

theorem BeginClose.within (a : AccountId) (p : ProgramId) :
    (BeginClose.exec a p).Within Effects.tables := change_within

theorem BeginClose.authority {a p w w'} (h : (BeginClose.exec a p).run w = .ok ((), w')) :
    manages w a p = true := ((ok_iff ..).1 h).1

/-! ## Close -/

/-- `fee_sponsor_program_has_unsettled_relay_usage`. -/
def State.unsettled (s : State) (p : ProgramId) : Bool :=
  s.allocs.any fun e => e.2.program == p && decide (s.settled e.2.lease < s.executed e.2.lease)

def State.hasEnrollment (s : State) (p : ProgramId) : Bool :=
  s.enrollments.any fun e => e.1.1 == p

def Program.close (r : Program) : Program :=
  { r with lifecycle := .closed, active := none, staged := none, scheduled := none }

/-- `CloseFeeSponsorProgram`. -/
def Close.exec (a : AccountId) (p : ProgramId) : Prog State Unit := do
  let w ← view
  require (manages w a p) .unauthorized
  let r ← expect (w.fam.programs.get p) .notFound
  checkAll [(r.lifecycle == .closing, .policy),
    (!w.fam.hasEnrollment p && !w.fam.vaults.any (fun e => e.1.1 == p && e.2 != 0), .policy),
    (!w.fam.unsettled p, .policy)]
  setFam (w.fam.setProgram p r.close)

theorem Close.ok_iff (a : AccountId) (p : ProgramId) (w w' : W) :
    (Close.exec a p).run w = .ok ((), w') ↔
    manages w a p = true ∧ ∃ r, w.fam.programs.get p = some r ∧
      Guards.hold [(r.lifecycle == .closing, .policy),
        (!w.fam.hasEnrollment p && !w.fam.vaults.any (fun e => e.1.1 == p && e.2 != 0), .policy),
        (!w.fam.unsettled p, .policy)] ∧
      w' = { w with fam := w.fam.setProgram p r.close } := by
  isi_ok [Close.exec, checkAll_ok]

theorem Close.within (a : AccountId) (p : ProgramId) :
    (Close.exec a p).Within Effects.tables := by
  unfold Close.exec; effects [checkAll_within]

theorem Close.authority {a p w w'} (h : (Close.exec a p).run w = .ok ((), w')) :
    manages w a p = true := ((ok_iff ..).1 h).1

/-- A closed program holds no vault balance and no enrolled beneficiary. -/
theorem Close.empty {a p w w'} (h : (Close.exec a p).run w = .ok ((), w')) :
    (∀ d q, w'.fam.vaults.get (p, d) = some q → q = 0) ∧
      (∀ b n, w'.fam.enrollments.get (p, b) ≠ some n) := by
  obtain ⟨_, r, _, hg, rfl⟩ := (ok_iff ..).1 h
  have hg := hg.nth 1 rfl
  simp only [Bool.and_eq_true, Bool.not_eq_true', State.hasEnrollment, List.any_eq_false] at hg
  refine ⟨fun d q hq => ?_, fun b n hn => ?_⟩
  · have := hg.2 _ (Table.mem_of_get hq); simpa using this
  · have := hg.1 _ (Table.mem_of_get hn); simp at this

/-! ## Enrollment -/

def Enroll.after (p : ProgramId) (b : AccountId) (s : State) : State :=
  if (s.enrollments.get (p, b)).isNone then
    { s with enrollments := s.enrollments.put (p, b) s.height } else s

/-- `EnrollFeeSponsorBeneficiary`: idempotent; the beneficiary account need not exist. -/
def Enroll.exec (a : AccountId) (p : ProgramId) (b : AccountId) : Prog State Unit := do
  let w ← view
  require (enrolls w a p) .unauthorized
  let r ← expect (w.fam.programs.get p) .notFound
  require (r.lifecycle != .closed) .policy
  setFam (Enroll.after p b w.fam)

theorem Enroll.ok_iff (a : AccountId) (p : ProgramId) (b : AccountId) (w w' : W) :
    (Enroll.exec a p b).run w = .ok ((), w') ↔
    enrolls w a p = true ∧ ∃ r, w.fam.programs.get p = some r ∧ r.lifecycle ≠ .closed ∧
      w' = { w with fam := Enroll.after p b w.fam } := by
  isi_ok [Enroll.exec, bne_iff_ne]

theorem Enroll.within (a : AccountId) (p : ProgramId) (b : AccountId) :
    (Enroll.exec a p b).Within Effects.tables := by unfold Enroll.exec; effects

theorem Enroll.authority {a p b w w'} (h : (Enroll.exec a p b).run w = .ok ((), w')) :
    enrolls w a p = true := ((ok_iff ..).1 h).1

/-- Enrolling again keeps the original height. -/
theorem Enroll.idempotent (p : ProgramId) (b : AccountId) (s : State) :
    Enroll.after p b (Enroll.after p b s) = Enroll.after p b s := by
  unfold after
  cases h : s.enrollments.get (p, b) <;> simp [h]

theorem Enroll.enrolled {a p b w w'} (h : (Enroll.exec a p b).run w = .ok ((), w')) :
    (w'.fam.enrollments.get (p, b)).isSome := by
  obtain ⟨_, r, _, _, rfl⟩ := (ok_iff ..).1 h
  cases hb : w.fam.enrollments.get (p, b) <;> simp [after, hb]

/-- `UnenrollFeeSponsorBeneficiary`: removes the row if present, in every lifecycle. -/
def Unenroll.exec (a : AccountId) (p : ProgramId) (b : AccountId) : Prog State Unit := do
  let w ← view
  require (enrolls w a p) .unauthorized
  let _ ← expect (w.fam.programs.get p) .notFound
  setFam { w.fam with enrollments := w.fam.enrollments.del (p, b) }

theorem Unenroll.ok_iff (a : AccountId) (p : ProgramId) (b : AccountId) (w w' : W) :
    (Unenroll.exec a p b).run w = .ok ((), w') ↔
    enrolls w a p = true ∧ (∃ r, w.fam.programs.get p = some r) ∧
      w' = { w with fam := { w.fam with enrollments := w.fam.enrollments.del (p, b) } } := by
  isi_ok [Unenroll.exec]

theorem Unenroll.within (a : AccountId) (p : ProgramId) (b : AccountId) :
    (Unenroll.exec a p b).Within Effects.tables := by unfold Unenroll.exec; effects

theorem Unenroll.authority {a p b w w'} (h : (Unenroll.exec a p b).run w = .ok ((), w')) :
    enrolls w a p = true := ((ok_iff ..).1 h).1

theorem Unenroll.removed {a p b w w'} (h : (Unenroll.exec a p b).run w = .ok ((), w')) :
    w'.fam.enrollments.get (p, b) = none := by
  obtain ⟨_, _, rfl⟩ := (ok_iff ..).1 h
  simp

end Iroha.Isi.Nexus.Fee
