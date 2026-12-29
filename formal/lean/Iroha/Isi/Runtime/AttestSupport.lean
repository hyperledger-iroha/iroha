import Iroha.Isi.Runtime.ChangeSets

/-! AttestRuntimeSupportV1 and the Parliament-facing enactment helper (`change_set::enact`). -/

namespace Iroha.Isi.Runtime.ChangeSets

/-! ## AttestRuntimeSupportV1 -/

def attest (c : Crypto) (_ : AccountId) (a : Attestation) : Prog State Unit :=
  update (fun w => attestGuards c a w.fam) (fun w => attestAfter a w.fam)

theorem attest_ok (c : Crypto) (who : AccountId) (a : Attestation) (w w' : World State) :
    (attest c who a).run w = .ok ((), w') ↔
      ∃ r, w.fam.records a.changeSet = some r ∧ Supports c w.fam a r ∧
        w' = { w with fam := { w.fam with
          records := put w.fam.records a.changeSet (some { r with attestations := recordAtt a r.attestations }) } } := by
  rw [attest, update_ok, attestGuards_ok]
  constructor
  · rintro ⟨⟨r, hr, sup⟩, rfl⟩
    exact ⟨r, hr, sup, by simp [attestAfter, hr]⟩
  · rintro ⟨r, hr, sup, rfl⟩
    exact ⟨⟨r, hr, sup⟩, by simp [attestAfter, hr]⟩

theorem attest_within (c who a) : (attest c who a).Within Effects.tables := update_within _ _

/-- The validator's own signature is the authority, and the validator is in the current
committee. The statement names its validator, not the committee, so it keeps counting for any
later activation committee that still contains the validator. -/
theorem attest_authority {c who a} {w w' : World State}
    (h : (attest c who a).run w = .ok ((), w')) :
    c.verify a = true ∧ a.validator ∈ w.fam.committee := by
  obtain ⟨_, _, sup, _⟩ := (attest_ok ..).1 h
  exact ⟨sup.verified, sup.member⟩

theorem attest_permissionless (c : Crypto) (x y : AccountId) (a) (w : World State) :
    (attest c x a).run w = (attest c y a).run w := rfl

/-- Repeating an attestation changes nothing further: it is counted once. -/
theorem attest_idempotent {c who a} {w w' : World State}
    (h : (attest c who a).run w = .ok ((), w')) {r : Record}
    (hr : w'.fam.records a.changeSet = some r) (s : Sorted r.attestations) :
    a ∈ r.attestations ∧ (r.attestations.filter (fun x => x.validator == a.validator)).length = 1 := by
  obtain ⟨old, _, _, rfl⟩ := (attest_ok ..).1 h
  have e : r = { old with attestations := recordAtt a old.attestations } := by
    simpa using hr.symm
  have m : a ∈ r.attestations := by
    rw [e]; exact List.mem_append.2 (Or.inr List.mem_cons_self)
  refine ⟨m, ?_⟩
  have le := sorted_count s a.validator
  have ge : 0 < (r.attestations.filter (fun x => x.validator == a.validator)).length :=
    List.length_pos_iff.2 (List.ne_nil_of_mem (List.mem_filter.2 ⟨m, by simp⟩))
  omega

/-! ## `change_set::enact` of a Schedule action, as the Taira activations call it -/

/-- `scheduled_records` due before a height, in effective-height then identity order. The finite
table is enumerated by the parameter `index`. -/
def due (s : State) (index : List Nat) (effective : Nat) : List (Nat × Record) :=
  index.filterMap fun i => match s.records i with
    | some r => if r.status = .scheduled ∧ r.changeSet.effective < effective then some (i, r) else none
    | none => none

/-- `admit` with the one-block floor, then the already-recorded check. -/
def enactGuards (c : Crypto) (index : List Nat) (cs : ChangeSet) (s : State) : Guards :=
  [(cs.network == s.network, .policy), (cs.root == .universal, .policy),
   (decide (satAdd s.height 1 ≤ cs.effective), .policy),
   (c.projects (admissionEngine s.height) s.selection (due s index cs.effective) cs, .policy),
   (validWindow cs.effective 1, .policy),
   ((s.records cs.id).isNone, .alreadyExists)]

def enactAfter (cs : ChangeSet) (n : Notice) (s : State) : State :=
  { s with
    records := put s.records cs.id
      (some ⟨cs, .scheduled, s.nowMs, s.height, s.nowMs, n, 1, []⟩)
    containments := reviewed s cs }

structure Enactable (c : Crypto) (index : List Nat) (cs : ChangeSet) (s : State) : Prop where
  network : cs.network = s.network
  root : cs.root = .universal
  later : satAdd s.height 1 ≤ cs.effective
  projects : c.projects (admissionEngine s.height) s.selection (due s index cs.effective) cs = true
  valid : validWindow cs.effective 1 = true
  fresh : s.records cs.id = none

/-- After genesis every enactment needs the committed engine, even with an earlier
scheduled change set that would install a different engine. -/
theorem Enactable.committed_after_genesis {c : Crypto} {index : List Nat} {cs : ChangeSet} {s : State}
    (h : Enactable c index cs s) (later : 1 < s.height) :
    c.projects .committed s.selection (due s index cs.effective) cs = true := by
  simpa only [admissionEngine_after_genesis later] using h.projects

theorem enactGuards_ok {c : Crypto} {index : List Nat} {cs : ChangeSet} {s : State} :
    (∀ g ∈ enactGuards c index cs s, g.1 = true) ↔ Enactable c index cs s := by
  simp only [enactGuards, List.forall_mem_cons, List.not_mem_nil, false_implies, implies_true,
    and_true, beq_iff_eq, decide_eq_true_eq, Option.isNone_iff_eq_none]
  constructor
  · rintro ⟨h1, h2, h3, h4, h5, h6⟩; exact ⟨h1, h2, h3, h4, h5, h6⟩
  · intro k; exact ⟨k.network, k.root, k.later, k.projects, k.valid, k.fresh⟩

end Iroha.Isi.Runtime.ChangeSets
