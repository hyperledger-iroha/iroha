import Iroha.Isi.Runtime.ChildActions
import Iroha.Isi.Runtime.TairaActivation

/-! AttestChildRuntimeSupportV1: the validator attestation through the child's sole-source gate. -/

namespace Iroha.Isi.Runtime.ChangeSets

def childAttestGuards (c : Crypto) (k : Keys) (a : Attestation) (s : State) : Guards :=
  consumeGuards attestTag (k.attFingerprint a) s ++ authorityGuards s ++
  [(s.admin.all (fun m => a.network == m.root.network && a.root == .dataspace m.root.dataspace), .policy)] ++
  attestGuards c a s

def attestChild (c : Crypto) (k : Keys) (_ : AccountId) (a : Attestation) : Prog State Unit :=
  update (fun w => childAttestGuards c k a w.fam)
    (fun w => { attestAfter a w.fam with childEntry := none })

structure ChildSupports (c : Crypto) (k : Keys) (a : Attestation) (m : Admin) (r : Record) (s : State) :
    Prop where
  source : ∀ g ∈ consumeGuards attestTag (k.attFingerprint a) s, g.1 = true
  service : ∀ g ∈ authorityGuards s, g.1 = true
  admin : s.admin = some m
  network : a.network = m.root.network
  root : a.root = .dataspace m.root.dataspace
  found : s.records a.changeSet = some r
  supports : Supports c s a r

theorem attestChild_ok (c k who a) (w w' : World State) :
    (attestChild c k who a).run w = .ok ((), w') ↔
      ∃ m r, ChildSupports c k a m r w.fam ∧
        w' = { w with fam := { attestAfter a w.fam with childEntry := none } } := by
  rw [attestChild, update_ok]
  simp only [childAttestGuards, List.forall_mem_append, attestGuards_ok, List.forall_mem_cons,
    List.not_mem_nil, false_implies, implies_true, and_true]
  constructor
  · rintro ⟨⟨⟨⟨h1, h2⟩, h3⟩, r, hr, sup⟩, rfl⟩
    have hs := h2 (w.fam.admin.isSome, .policy) (by simp [authorityGuards])
    cases hm : w.fam.admin with
    | none => simp [hm] at hs
    | some m =>
      simp only [hm, Option.all_some, Bool.and_eq_true, beq_iff_eq] at h3
      exact ⟨m, r, ⟨h1, h2, hm, h3.1, h3.2, hr, sup⟩, rfl⟩
  · rintro ⟨m, r, q, rfl⟩
    exact ⟨⟨⟨⟨q.source, q.service⟩, by simp [q.admin, q.network, q.root]⟩, r, q.found, q.supports⟩, rfl⟩

theorem attestChild_within (c k who a) : (attestChild c k who a).Within Effects.tables :=
  update_within _ _

/-- The validator of the current child committee signed it, for the authenticated child root, as the
sole signed instruction of its transaction. -/
theorem attestChild_authority {c k who a} {w w' : World State}
    (h : (attestChild c k who a).run w = .ok ((), w')) :
    c.verify a = true ∧ a.validator ∈ w.fam.committee ∧
      w.fam.childEntry = some (attestTag, k.attFingerprint a) ∧
      ∃ m, w.fam.admin = some m ∧ w.fam.identity = some m.root ∧ a.root = .dataspace m.root.dataspace := by
  obtain ⟨m, r, q, _⟩ := (attestChild_ok ..).1 h
  have id := q.service (w.fam.admin.all (fun m => w.fam.identity == some m.root), .policy)
    (by simp [authorityGuards])
  refine ⟨q.supports.verified, q.supports.member, ?_, m, q.admin, by simpa [q.admin] using id, q.root⟩
  have src := q.source
  simp only [consumeGuards, List.forall_mem_cons, List.not_mem_nil, false_implies, implies_true,
    and_true, Bool.and_eq_true] at src
  cases he : w.fam.childEntry with
  | none => simp [he] at src
  | some e =>
    simp only [he, Option.any_some, beq_iff_eq] at src
    obtain ⟨_, ⟨_, e1⟩, e2⟩ := src
    rw [← e1, ← e2]

/-- The source token is spent: the same transaction cannot attest again. -/
theorem attestChild_once {c k who a} {w w' : World State}
    (h : (attestChild c k who a).run w = .ok ((), w')) (b : Attestation) :
    (attestChild c k who b).run w' = .error .unauthorized := by
  obtain ⟨m, r, _, rfl⟩ := (attestChild_ok ..).1 h
  simp [attestChild, update, childAttestGuards, consumeGuards, enforce]

theorem attestAfter_records {a : Attestation} {s : State} {id : Nat} :
    (attestAfter a s).records id =
      (s.records id).map fun r => if id = a.changeSet
        then { r with attestations := recordAtt a r.attestations } else r := by
  unfold attestAfter
  cases h : s.records a.changeSet with
  | none =>
    by_cases e : id = a.changeSet
    · subst e; simp [h]
    · cases s.records id <;> simp [e]
  | some r =>
    by_cases e : id = a.changeSet
    · subst e; simp [h]
    · simp only [put_ne e, if_neg e]; cases s.records id <;> rfl

theorem attestAfter_admin (a : Attestation) (s : State) :
    (attestAfter a s).admin = s.admin ∧ (attestAfter a s).receipts = s.receipts := by
  unfold attestAfter; split <;> exact ⟨rfl, rfl⟩

end Iroha.Isi.Runtime.ChangeSets
