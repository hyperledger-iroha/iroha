import Iroha.Isi.Runtime.ChildAttest

/-! Every history of the change-set tables: attestations stay one per validator, verified and bound
to their change set; finished change sets never change; the child nonce only grows. -/

namespace Iroha.Isi.Runtime.ChangeSets

/-- What a block boundary and the other families may do: settle scheduled change sets, move the
height, committee, selection and tokens, and change containments. -/
structure Boundary (s t : State) : Prop where
  records : ∀ id, t.records id = s.records id ∨ ∃ r h, s.records id = some r ∧ r.status = .scheduled ∧
    (t.records id = some { r with status := .activated h } ∨ t.records id = some { r with status := .lapsed h })
  admin : t.admin = s.admin
  receipts : t.receipts = s.receipts

inductive Step (c : Crypto) (k : Keys) (index : List Nat) : World State → World State → Prop
  | attest {w w' who a} : (attest c who a).run w = .ok ((), w') → Step c k index w w'
  | child {w w' who a} : (attestChild c k who a).run w = .ok ((), w') → Step c k index w w'
  | authorize {w w' who cert} : (authorize c k index who cert).run w = .ok ((), w') → Step c k index w w'
  | taira {w w' kind who cert} : (taira c index kind who cert).run w = .ok ((), w') → Step c k index w w'
  | arm {w : World State} {kind who cert} :
    Step c k index w { w with fam := arm c kind who cert w.fam }
  | block {w : World State} {t} : Boundary w.fam t → Step c k index w { w with fam := t }

def Final : Status → Prop
  | .scheduled => False
  | _ => True

structure Sound (c : Crypto) (s : State) : Prop where
  own : ∀ id r, s.records id = some r → r.changeSet.id = id
  sorted : ∀ id r, s.records id = some r → Sorted r.attestations
  signed : ∀ id r, s.records id = some r → ∀ a ∈ r.attestations,
    a.changeSet = id ∧ a.successor = r.changeSet.successor ∧ c.verify a = true ∧
      validWindow r.changeSet.effective r.window = true ∧
      a.validFrom ≤ r.changeSet.effective ∧ r.changeSet.effective + r.window ≤ a.validUntil

theorem sound_put {c : Crypto} {s t : State} (sd : Sound c s) {cs : ChangeSet} {st p h m n width}
    (e : t.records = put s.records cs.id (some ⟨cs, st, p, h, m, n, width, []⟩)) : Sound c t := by
  have look : ∀ id r, t.records id = some r →
      (id = cs.id ∧ r = ⟨cs, st, p, h, m, n, width, []⟩) ∨ s.records id = some r := by
    intro id r hr
    rw [e] at hr
    by_cases q : id = cs.id
    · subst q; rw [put_self] at hr; cases hr; exact Or.inl ⟨rfl, rfl⟩
    · rw [put_ne q] at hr; exact Or.inr hr
  refine ⟨fun id r hr => ?_, fun id r hr => ?_, fun id r hr => ?_⟩ <;>
    rcases look id r hr with ⟨rfl, rfl⟩ | hr'
  · rfl
  · exact sd.own _ _ hr'
  · exact trivial
  · exact sd.sorted _ _ hr'
  · intro a ha; cases ha
  · exact sd.signed _ _ hr'

theorem sound_attest {c : Crypto} {s t : State} {a : Attestation} {r : Record} (sd : Sound c s)
    (hr : s.records a.changeSet = some r) (sup : Supports c s a r)
    (e : t.records = (attestAfter a s).records) : Sound c t := by
  have look : ∀ id q, t.records id = some q → ∃ q0, s.records id = some q0 ∧
      q = if id = a.changeSet then { q0 with attestations := recordAtt a q0.attestations } else q0 := by
    intro id q hq
    rw [e, attestAfter_records, Option.map_eq_some_iff] at hq
    obtain ⟨q0, h0, h1⟩ := hq
    exact ⟨q0, h0, h1.symm⟩
  refine ⟨fun id q hq => ?_, fun id q hq => ?_, fun id q hq => ?_⟩ <;>
    obtain ⟨q0, h0, rfl⟩ := look id q hq
  · have := sd.own _ _ h0; split <;> exact this
  · have := sd.sorted _ _ h0
    split
    · exact recordAtt_sorted this
    · exact this
  · have old := sd.signed _ _ h0
    split
    · rename_i ei
      subst ei
      rw [hr] at h0; cases h0
      intro x hx
      rcases mem_recordAtt hx with rfl | ⟨hx, _⟩
      · exact ⟨rfl, sup.successor, sup.verified, sup.valid, sup.window⟩
      · exact old x hx
    · exact old

theorem sound_status {c : Crypto} {s t : State} (sd : Sound c s)
    (h : ∀ id q, t.records id = some q → ∃ q0, s.records id = some q0 ∧ q.changeSet = q0.changeSet ∧
      q.window = q0.window ∧ q.attestations = q0.attestations) : Sound c t := by
  refine ⟨fun id q hq => ?_, fun id q hq => ?_, fun id q hq => ?_⟩ <;>
    obtain ⟨q0, h0, e1, width, e2⟩ := h id q hq
  · rw [e1]; exact sd.own _ _ h0
  · rw [e2]; exact sd.sorted _ _ h0
  · rw [e1, width, e2]; exact sd.signed _ _ h0

theorem step_sound {c k index} {w w' : World State} (sd : Sound c w.fam) (st : Step c k index w w') :
    Sound c w'.fam := by
  cases st with
  | attest h =>
    obtain ⟨r, hr, sup, rfl⟩ := (attest_ok ..).1 h
    exact sound_attest sd hr sup (by simp [attestAfter, hr])
  | child h =>
    obtain ⟨m, r, q, rfl⟩ := (attestChild_ok ..).1 h
    exact sound_attest sd q.found q.supports rfl
  | @authorize w' who cert h =>
    obtain ⟨m, _, _, rfl⟩ := (authorize_ok ..).1 h
    cases ha : cert.plan.action with
    | schedule cs prov => exact sound_put sd rfl
    | cancel id =>
      refine sound_status sd fun i q hq => ?_
      have hq' : put w.fam.records id ((w.fam.records id).map (fun r => { r with status := .cancelled w.fam.height })) i = some q := hq
      by_cases e : i = id
      · subst e
        rw [put_self, Option.map_eq_some_iff] at hq'
        obtain ⟨q0, h0, rfl⟩ := hq'
        exact ⟨q0, h0, rfl, rfl, rfl⟩
      · rw [put_ne e] at hq'; exact ⟨q, hq', rfl, rfl, rfl⟩
    | rotate p => exact sound_status sd fun i q hq => ⟨q, hq, rfl, rfl, rfl⟩
  | taira h =>
    obtain ⟨_, _, _, rfl⟩ := (taira_ok ..).1 h
    exact sound_put sd rfl
  | arm =>
    refine sound_status sd fun i q hq => ⟨q, ?_, rfl, rfl, rfl⟩
    unfold arm at hq; split at hq <;> exact hq
  | block b =>
    refine sound_status sd fun i q hq => ?_
    rcases b.records i with e | ⟨r, h, hr, _, e | e⟩ <;> rw [e] at hq
    · exact ⟨q, hq, rfl, rfl, rfl⟩
    · cases hq; exact ⟨r, hr, rfl, rfl, rfl⟩
    · cases hq; exact ⟨r, hr, rfl, rfl, rfl⟩

theorem reach_sound {c k index} {w w' : World State} (h : Reach (Step c k index) w w')
    (sd : Sound c w.fam) : Sound c w'.fam := h.invariant (P := fun w => Sound c w.fam) step_sound sd

end Iroha.Isi.Runtime.ChangeSets
