import ParliamentUpgrade.CertificateRules

/-! Source-derived guards for Confirmation and the validation of a public finding. The
enclosing certificate supplies the body roles and nonzero sealed seats. Identity verification
is observed through the provider's result with the exact native argument order. -/

-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/governance_certificate.rs::pub fn confirms(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/governance_certificate.rs::fn validate_public_finding_using<I: checked::Identities>(

namespace ParliamentUpgrade.CertificateRust
open Parliament

theorem rust_confirms_refines (pb cb : Body) (p c : Jury) :
    confirms pb cb p c = (decide (pb = .policy ∧ cb = .confirmation) && freshConfirmation p c) := by
  unfold confirms freshConfirmation
  by_cases h : c.sequence = 0 <;> simp [h] <;> grind

/-- Two-element windows check each adjacent pair. Transitivity gives the model's all-pairs order. -/
theorem windows_iff_pairwise (xs : List Nat) :
    windowsAll (fun a b => decide (a < b)) xs = true ↔ xs.Pairwise (· < ·) := by
  induction xs with
  | nil => simp [windowsAll]
  | cons x tail ih =>
    cases tail with
    | nil => simp [windowsAll]
    | cons y ys =>
      simp only [windowsAll, Bool.and_eq_true, decide_eq_true_eq]
      rw [ih]
      simp only [List.pairwise_cons, List.mem_cons, forall_eq_or_imp]
      constructor
      · rintro ⟨xy, hy, hs⟩
        exact ⟨⟨xy, fun b hb => Nat.lt_trans xy (hy b hb)⟩, hy, hs⟩
      · rintro ⟨⟨xy, _⟩, hy, hs⟩
        exact ⟨xy, hy, hs⟩

/-- For a nonempty sealed body, successful native validation is exactly the structural
finding in the Parliament model and the root/identity checks on the concrete certificate. -/
theorem rust_public_finding_refines (attempt instanceId resultRoot endorsementRoot : Nat)
    (compute : Nat → Nat → Nat → List Nat → Option Nat) (f : Finding)
    (seatsPositive : 0 < f.seats) (seatsWidth : f.seats < 2^16) :
    publicFinding attempt instanceId resultRoot endorsementRoot compute f = true ↔
      f.check = true ∧ resultRoot ≠ 0 ∧ endorsementRoot ≠ 0 ∧
      compute attempt instanceId resultRoot f.assignments = some endorsementRoot := by
  have hq := BallotRust.rust_quorum_of_lt (s := f.seats) (by omega)
  have qlt : quorum f.seats < 2^32 := by unfold quorum; omega
  unfold publicFinding Finding.check
  rw [hq]
  simp only [seatsPositive, true_and]
  by_cases cap : f.assignments.length ≥ 2^32
  · simp [cap]
    omega
  · cases hc : compute attempt instanceId resultRoot f.assignments with
    | none => simp [cap]
    | some root =>
      simp [cap, windows_iff_pairwise]
      grind

/-- Each successful per-body validation is observed at its own typed projection.
Jury results expose the exact stored narrow flag of the approval. -/
def BodyContract (emergency : Bool) (r : Binding) : Prop :=
  match r.result with
  | .finding f => f.check = true
  | .policy p n => decideBallot .policy emergency p.tally = some (.approved, n)
  | .confirmation c n => decideBallot .confirmation emergency c.tally = some (.approved, n)

private theorem bind_some_iff {x : Option α} {k : α → Option β} {out : β} :
    (x >>= k) = some out ↔ ∃ v, x = some v ∧ k v = some out := by
  cases x <;> simp

private theorem guard_ok_iff {prop : Prop} [Decidable prop] {k : Unit → Option β} {out : β} :
    ((guard prop : Option Unit) >>= k) = some out ↔ prop ∧ k () = some out := by
  by_cases h : prop <;> simp [guard, h, failure]

private theorem seal_role {s : SealInput} {content attempt : Nat} {b : BallotInput}
    (ok : BindingRust.matchesSeal s.seal content attempt b.closure = some ()) :
    b.record.body = s.role := by
  simp only [BindingRust.matchesSeal, guard_ok_iff] at ok
  exact Fin.ext ok.2.2.2.2.1

/-- Successful native per-body dispatch discharges the top-level body contract.
For the jury branch, the compiled tally is taken from the same record as the bound
role, seats and closing anchor. The finding branch uses the sealed body's count. -/
theorem rust_validate_body_refines {h content attempt risk s payload row}
    (ok : validateBody h content attempt risk s payload = some row) :
    BodyContract (decide (risk.val = 3)) row := by
  simp only [validateBody, guard_ok_iff, Bool.and_eq_true, decide_eq_true_eq] at ok
  obtain ⟨⟨_, seats⟩, _, ok⟩ := ok
  cases role : BallotRust.modelBody s.role <;> cases payload <;> simp only [role] at ok
  case publicBody.finding f root endorsed =>
    simp only [guard_ok_iff, Option.pure_def, Option.some.injEq] at ok
    obtain ⟨valid, rfl⟩ := ok
    have positive : 0 < (s.finding f).seats := by change 0 < s.seats.toNat; omega
    exact ((rust_public_finding_refines _ _ _ _ _ _ positive s.seats.toNat_lt).mp valid).1
  case publicBody.ballot => contradiction
  case policy.finding => contradiction
  case confirmation.finding => contradiction
  all_goals
    rename_i b
    simp only [bind_some_iff, Option.pure_def, Option.some.injEq] at ok
    obtain ⟨selected, _, u, validated, v, matched, _, _, rfl⟩ := ok
    cases u; cases v
    have roleEq := seal_role matched
    have decision := (BindingRust.closure_approval validated).1
    simpa [BodyContract, SealInput.jury, roleEq, role] using decision

/-- Each native ballot body accepted by the dispatcher uses its closure anchor's height
as the binding result height checked against certification. -/
theorem rust_ballot_body_height {h content attempt risk s b row}
    (ok : validateBody h content attempt risk s (.ballot b) = some row) :
    b.record.closeHeight = s.height := by
  simp only [validateBody, guard_ok_iff] at ok
  obtain ⟨_, _, ok⟩ := ok
  cases role : BallotRust.modelBody s.role <;> simp only [role] at ok
  · contradiction
  all_goals
    simp only [bind_some_iff] at ok
    obtain ⟨_, _, _, _, _, _, _, anchor, _⟩ := ok
    by_cases good : b.record.closeHeight = s.height
    · exact good
    · simp [guard, good, failure] at anchor

def lookupFinding (rows : List Binding) (role : Nat) : Option Finding := do
  let r ← lookup rows role
  let .finding f := r.result | none
  return f

/-- The abstraction reads findings in the frozen required-body order. -/
def evidence (required : List Nat) (rows : List Binding) (p : Jury) (c : Option Jury) : Evidence :=
  let roles := required.filter (· < 8)
  ⟨roles, roles.filterMap (lookupFinding rows), p, c⟩

private theorem scan_contract {preamble check required rows} (ok : scan preamble check required rows = true) :
    (∀ r ∈ rows, check r = true) ∧
    (∀ role ∈ required, role < 8 → ∃ r, lookup rows role = some r) := by
  simp [scan, List.all_eq_true] at ok
  constructor
  · grind
  · intro role mem bound
    cases h : lookup rows role with
    | none => have := ok.2 role mem; simp [h] at this; omega
    | some r => exact ⟨r, rfl⟩

private theorem finding_found {rows : List Binding} {role : Nat} (lt : role < 8)
    (found : ∃ r, lookup rows role = some r) :
    ∃ f r, lookupFinding rows role = some f ∧ r ∈ rows ∧ r.result = .finding f ∧ f.role = role := by
  obtain ⟨r, hr⟩ := found
  have hm : r ∈ rows := List.mem_of_find?_eq_some hr
  have roleEq : r.role = role := by simpa using List.find?_some (p := fun r : Binding => r.role == role) hr
  cases h : r.result with
  | finding f =>
    exact ⟨f, r, by simp [lookupFinding, hr, h], hm, h, by simpa [Binding.role, h] using roleEq⟩
  | policy j n => simp [Binding.role, h] at roleEq; omega
  | confirmation j n => simp [Binding.role, h] at roleEq; omega

private theorem findings_project {rows : List Binding} {roles : List Nat} {height : Nat}
    (found : ∀ role ∈ roles, ∃ f, lookupFinding rows role = some f ∧ f.role = role ∧
      f.check = true ∧ f.resultHeight ≤ height) :
    ((roles.filterMap (lookupFinding rows)).map Finding.role = roles) ∧
      (roles.filterMap (lookupFinding rows)).all (fun f => f.check && decide (f.resultHeight ≤ height)) = true := by
  induction roles with
  | nil => simp
  | cons a tail ih =>
    obtain ⟨f, hf, hr, hv, hh⟩ := found a (by simp)
    obtain ⟨ht, hs⟩ := ih (fun b hb => found b (by simp [hb]))
    simp [hf, hr, hv, hh, ht, hs]

theorem validate_success {preamble check required rows delay p n c}
    (ok : validate preamble check required rows delay = some (p, n, c)) :
    scan preamble check required rows = true ∧ policyResult rows = some (p, n) ∧
    confirmationResult rows = some c ∧ finish rows p n c delay = true := by
  cases sc : scan preamble check required rows <;> cases hp : policyResult rows <;>
    cases hc : confirmationResult rows <;> simp [validate, sc, hp, hc, guard, failure, Alternative.failure] at ok ⊢
  split at ok <;> simp_all <;> grind

private theorem checked_policy {e : Bool} {rows : List Binding} {p : Jury} {n : Bool}
    (body : ∀ r ∈ rows, BodyContract e r) (hp : policyResult rows = some (p, n)) :
    decideBallot .policy e p.tally = some (.approved, n) ∧ ∃ r ∈ rows, r.resultHeight = p.resultHeight := by
  cases hr : lookup rows 8 with
  | none => simp [policyResult, hr] at hp
  | some r =>
    have hm : r ∈ rows := List.mem_of_find?_eq_some hr
    have facts := body r hm
    cases tag : r.result <;> simp_all [policyResult, BodyContract]
    exact ⟨r, hm, by simp [Binding.resultHeight, tag]⟩

private theorem checked_confirm {e : Bool} {rows : List Binding} {c : Jury}
    (body : ∀ r ∈ rows, BodyContract e r) (hc : confirmationResult rows = some (some c)) :
    ∃ narrow, decideBallot .confirmation e c.tally = some (.approved, narrow) := by
  cases hr : lookup rows 9 with
  | none => simp [confirmationResult, hr] at hc
  | some r =>
    have facts := body r (List.mem_of_find?_eq_some hr)
    cases tag : r.result <;> simp_all [confirmationResult, BodyContract]

/-- Every successful source-derived top-level certificate validation projects to a
valid Parliament certificate when its successful native body validations satisfy their
typed contracts. Purpose, frozen policy and context validation are included in the
preamble. The projection omits native identifiers, root encodings and signatures. -/
theorem rust_certificate_refines {emergency preamble check required rows delay p n c}
    (body : ∀ r ∈ rows, check r = true → BodyContract emergency r)
    (ok : validate preamble check required rows delay = some (p, n, c)) :
    certificateOK emergency (evidence required rows p c) = true := by
  obtain ⟨sc, hp, hc, finishOk⟩ := validate_success ok
  obtain ⟨checks, found⟩ := scan_contract sc
  have facts := fun r hr => body r hr (checks r hr)
  obtain ⟨policy, rp, rpm, rpHeight⟩ := checked_policy facts hp
  simp only [finish, Bool.and_eq_true, Bool.not_eq_true', List.any_eq_false,
    decide_eq_true_eq, Nat.not_lt] at finishOk
  have height := finishOk.1.2
  have pub : publicFindingsOK (evidence required rows p c) = true := by
    simp only [publicFindingsOK, Bool.and_eq_true, decide_eq_true_eq]
    apply findings_project
    intro role mem
    obtain ⟨inReq, lt⟩ := List.mem_filter.mp mem
    obtain ⟨f, r, hf, hr, kind, name⟩ := finding_found (of_decide_eq_true lt) (found role inReq (of_decide_eq_true lt))
    have valid := facts r hr
    have onTime := height r hr
    exact ⟨f, hf, name, by simpa [BodyContract, kind] using valid,
      by simpa [Binding.resultHeight, kind, evidence, Evidence.certifiedHeight, Evidence.certifying] using onTime⟩
  unfold certificateOK
  rw [pub, Bool.true_and]
  change (match decideBallot .policy emergency p.tally with
    | some (.approved, narrow) => confirmationOK emergency p c narrow
    | _ => false) = true
  rw [policy]
  cases c with
  | none => cases n <;> simp_all [confirmationOK]
  | some jury =>
    obtain ⟨narrow, h⟩ := checked_confirm facts hc
    have ph := height rp rpm
    cases n <;> simp_all [confirmationOK, rust_confirms_refines]

/-- Compose the source-derived per-body dispatcher with the source-derived certificate scan.
The witnesses relate each projected binding to the raw native seal and payload which
produced it, under the same proposal, attempt, risk tier and identity providers. -/
theorem rust_validated_rows_refine {h content attempt risk preamble check required rows delay p n c}
    (fromNative : ∀ r ∈ rows, check r = true →
      ∃ s payload, validateBody h content attempt risk s payload = some r)
    (ok : validate preamble check required rows delay = some (p, n, c)) :
    certificateOK (decide (risk.val = 3)) (evidence required rows p c) = true := by
  apply rust_certificate_refines _ ok
  intro r hr valid
  obtain ⟨_, _, checked⟩ := fromNative r hr valid
  exact rust_validate_body_refines checked

/-- Observable success when the Rust validator receives the original list of seals and
payloads. Collecting the pure per-body results before the global checks preserves the
success projection. The native implementation can report its first rejection earlier. -/
def validateCertificate (h : BodyCalls) (content attempt : Nat) (risk : Fin 4) (preamble : Bool)
    (required : List Nat) (raw : List (SealInput × Payload)) (delay : Nat) : Option Evidence := do
  guard preamble
  let rows ← raw.mapM (fun (s, payload) => validateBody h content attempt risk s payload)
  let (p, _, c) ← validate true (fun _ => true) required rows delay
  return evidence required rows p c

theorem mapM_outputs {xs : List α} {ys : List β} {f : α → Option β}
    (mapped : xs.mapM f = some ys) : ∀ y ∈ ys, ∃ x ∈ xs, f x = some y := by
  induction xs generalizing ys with
  | nil => simp at mapped; subst ys; simp
  | cons a tail ih =>
    cases head : f a <;> cases rest : tail.mapM f <;> simp_all [List.mapM_cons]
    grind

/-- Starting from all raw typed body payloads, successful certificate validation
produces exactly the projected evidence checked by the Parliament model. The caller
supplies concrete observations for identity encoding, frozen policy construction and
sealed-body validation. No validity premise on any jury vote or finding is needed. -/
theorem rust_raw_certificate_refines {h content attempt risk preamble required raw delay e}
    (ok : validateCertificate h content attempt risk preamble required raw delay = some e) :
    certificateOK (decide (risk.val = 3)) e = true := by
  simp only [validateCertificate, bind_some_iff, Option.pure_def, Option.some.injEq] at ok
  obtain ⟨_, _, rows, mapped, ⟨p, n, c⟩, scanOk, rfl⟩ := ok
  apply rust_validated_rows_refine (h := h) (content := content) (attempt := attempt) _ scanOk
  intro r hr _
  obtain ⟨⟨s, payload⟩, _, produced⟩ := mapM_outputs mapped r hr
  exact ⟨s, payload, produced⟩

end ParliamentUpgrade.CertificateRust
