import ParliamentUpgrade.RestoreSource

/-! What successful restoration of a certified attempt tells the enactment handler.
Complete certificate equality is checked before any proof projection erases fields. -/
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::fn validate_restored_bodies(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::fn build_certificate(

namespace ParliamentUpgrade.RestoreRust
open BallotBinding
open CertificateRust (SealInput BallotInput Payload)

private theorem guard_bind {p : Prop} [Decidable p] (x : Option α) :
    ((guard p : Option Unit) >>= fun _ => x) = some a ↔ p ∧ x = some a := by
  by_cases h : p <;> simp [guard, h, failure]

/-- Successful restoration checks the original proposal, both tables, the exact
certificate rebuilt from ordered results, and the native certificate validator. -/
theorem restored [DecidableEq S] [DecidableEq P] [DecidableEq H] [DecidableEq D] [DecidableEq R]
    {c : Calls S R} {d i o action network fields bodies results cert status aux check}
    (accepted : validate (P := P) (H := H) (D := D) c d i o action network fields bodies results
      (some cert) status aux check = some ()) :
    BindingRust.bindings d i (fields.origin o) action fields.attempt = some () ∧
    checkTables c (fields.origin o) fields.attempt network fields.risk bodies results = true ∧
    cert = build fields results ∧ check cert = true := by
  cases hp : aux.passed with
  | none => simp [validate, hp] at accepted
  | some passed =>
    simp [validate, hp] at accepted
    have parts {u : Option Unit} {f : Unit → Option Unit} :
        u.bind f = some () ↔ u = some () ∧ f () = some () := by cases u <;> simp
    have guarded {q : Prop} [Decidable q] : (guard q : Option Unit) = some () ↔ q := by
      by_cases h : q <;> simp [guard,h,failure]
    simp only [parts, guarded] at accepted
    exact ⟨accepted.1, accepted.2.1, accepted.2.2.2.2.2.2.1, accepted.2.2.2.2.2.2.2.1⟩

/-- A different retained certificate is rejected even if it is structurally valid on its own. -/
theorem substituted_packet_refused
    [DecidableEq S] [DecidableEq P] [DecidableEq H] [DecidableEq D] [DecidableEq R]
    {c : Calls S R} {fields : Metadata P H D} {results cert} (d i o action network bodies status aux check)
    (different : cert ≠ build fields results) :
    validate c d i o action network fields bodies results (some cert) status aux check = none := by
  cases run : validate c d i o action network fields bodies results (some cert) status aux check with
  | none => rfl
  | some u => cases u; exact False.elim (different (restored run).2.2.1)

theorem checked_row [DecidableEq S] {c : Calls S R} {o id network risk bodies results role r}
    (checked : checkTables c o id network risk bodies results = true)
    (row : (role, r) ∈ results) :
    sealedBody bodies role = some (c.sealOf r) ∧ validateResult c o id risk r = true ∧
    (∀ s b, c.view r = (s, .ballot b) →
      BindingRust.closure c.closure s.seal o id network b.closure = some ()) := by
  simp only [checkTables, Bool.and_eq_true] at checked
  have all := checked.2
  have one := List.all_eq_true.mp all (role, r) row
  simp only [Bool.and_eq_true, decide_eq_true_eq] at one
  refine ⟨one.1.1, one.1.2, ?_⟩
  intro s b eq
  have close := one.2
  rw [eq] at close
  cases hc : BindingRust.closure c.closure s.seal o id network b.closure with
  | some u => cases u; rfl
  | none => simp [hc] at close

/-- Every ballot in the retained certificate came from a World row whose closure
Core checked on the supplied network against this proposal and its frozen bindings. -/
theorem all_closures [DecidableEq S] {c : Calls S R} {o id network risk bodies results s b}
    (checked : checkTables c o id network risk bodies results = true)
    (member : (s, Payload.ballot b) ∈ (results.map Prod.snd).map c.view) :
    BindingRust.closure c.closure s.seal o id network b.closure = some () := by
  obtain ⟨r, row, eq⟩ := List.mem_map.mp member
  obtain ⟨⟨role, val⟩, mem, rfl⟩ := List.mem_map.mp row
  exact (checked_row checked mem).2.2 s b eq

/-- Attach the checked claim to a jury selected by the certificate scan. -/
def Represents (rows : List Row) (role : Nat) (j : Parliament.Jury) : Prop :=
  ∃ s b, (s, Payload.ballot b) ∈ rows ∧ s.role.val = role ∧ s.jury b.record b.position = j

private theorem option_ok {x : Option α} {f : α → Option β} {v : β} :
    (x >>= f) = some v ↔ ∃ a, x = some a ∧ f a = some v := by cases x <;> simp

open CertificateRust

private theorem body_selection {h content id risk s payload row}
    (ok : validateBody h content id risk s payload = some row) :
    match row.result with
    | .finding _ => True
    | .policy j _ => ∃ b, payload = .ballot b ∧ s.role.val = 8 ∧ s.jury b.record b.position = j
    | .confirmation j _ => ∃ b, payload = .ballot b ∧ s.role.val = 9 ∧ s.jury b.record b.position = j := by
  simp only [validateBody, guard_bind] at ok
  obtain ⟨_, _, ok⟩ := ok
  cases role : BallotRust.modelBody s.role <;> cases payload <;> simp only [role] at ok
  case publicBody.finding =>
    simp only [guard_bind, Option.pure_def, Option.some.injEq] at ok
    obtain ⟨_, rfl⟩ := ok
    trivial
  case publicBody.ballot => contradiction
  case policy.finding => contradiction
  case confirmation.finding => contradiction
  all_goals
    rename_i b
    simp only [option_ok, Option.pure_def, Option.some.injEq] at ok
    obtain ⟨_, _, _, _, _, _, _, _, rfl⟩ := ok
    simp only [reduceCtorEq, ↓reduceIte]
    refine ⟨b, rfl, ?_, rfl⟩
    unfold BallotRust.modelBody at role
    split at role <;> try contradiction
    split at role <;> first | contradiction | assumption | omega

/-- Recover the two native ballot rows from the validation result. No separate membership
or closure-validity premises are needed for Policy or Confirmation. -/
theorem validator_selects {h content id risk preamble required raw delay e}
    (ok : validateCertificate h content id risk preamble required raw delay = some e) :
    Represents raw 8 e.policy ∧ ∀ j, e.confirmation = some j → Represents raw 9 j := by
  simp only [validateCertificate, option_ok, Option.pure_def, Option.some.injEq] at ok
  obtain ⟨_, _, rows, mapped, ⟨p, n, c⟩, pass, rfl⟩ := ok
  obtain ⟨_, policy, confirm, _⟩ := validate_success pass
  have selected (r : Binding) (mem : r ∈ rows) :
      match r.result with
      | .finding _ => True
      | .policy j _ => Represents raw 8 j
      | .confirmation j _ => Represents raw 9 j := by
    obtain ⟨⟨s, payload⟩, m, accepted⟩ := mapM_outputs mapped r mem
    have obs := body_selection accepted
    cases result : r.result <;> simp only [result] at obs ⊢
    all_goals
      obtain ⟨b, rfl, tag, same⟩ := obs
      exact ⟨s, b, m, tag, same⟩
  constructor
  · cases found : lookup rows 8 with
    | none => simp [policyResult, found] at policy
    | some r =>
      have m := selected r (List.mem_of_find?_eq_some found)
      cases res : r.result <;> simp_all [evidence, policyResult]
  · intro j hj
    change c = some j at hj
    subst c
    cases found : lookup rows 9 with
    | none => simp [confirmationResult, found] at confirm
    | some r =>
      have m := selected r (List.mem_of_find?_eq_some found)
      cases res : r.result <;> simp_all [confirmationResult]

end ParliamentUpgrade.RestoreRust
