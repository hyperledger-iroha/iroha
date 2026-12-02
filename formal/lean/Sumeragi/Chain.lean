import Sumeragi.Safety

/-! Chain agreement and validity (Sumeragi §§1, 4, 7.5, 10).
A committed prefix determines the next verification context. At a common prefix,
both observers' certificates belong to the same execution history even when their
views, signers and local arrival times differ. -/

namespace Sumeragi.Chain

/-- One chain execution after an agreed genesis or authenticated checkpoint.
`past` lists certified values newest first. -/
structure Execution where
  committee : List Value → Committee
  history : (past : List Value) → History (committee past)
  rules : ∀ past, HonestRules (history past)

/-- Honest commit observes a verified CommitQC at the next height, then installs
the new prefix. The output suffix is ordered from oldest to newest. -/
inductive Committed (run : Execution) : List Value → List Value → Prop
  | stop {past} : Committed run past []
  | next {past x v rest} : CommitQC (run.history past) v x →
      Committed run (x :: past) rest → Committed run past (x :: rest)

/-- Finite ledgers rooted at the same anchor are prefix-comparable, including
across a change of committee selected by the agreed chain. -/
theorem prefixAgreement {run : Execution} {past a b} (left : Committed run past a)
    (right : Committed run past b) : a <+: b ∨ b <+: a := by
  induction left generalizing b with
  | stop => exact Or.inl List.nil_prefix
  | @next past x v rest first _ ih =>
    cases right with
    | stop => exact Or.inr List.nil_prefix
    | next second more =>
      cases agreement (run.rules past) first second
      rcases ih more with h | h
      · exact Or.inl (List.cons_prefix_cons.mpr ⟨rfl, h⟩)
      · exact Or.inr (List.cons_prefix_cons.mpr ⟨rfl, h⟩)

/-- Fields of a hash-bound block relevant to validity. -/
structure Block where
  parent : Value
  originView : Nat
  proposer : Nat
  payloadHash : Nat
  payload : List UInt8

/-- A unique opening per block hash abstracts hash binding. `execute` is the
deterministic application on the state reached by the certified prefix. -/
structure Application where
  anchor : Value
  openBlock : Nat → Option Block
  hashPayload : List UInt8 → Nat
  execute : List Value → Block → Option Nat
  leader : List Value → Nat → Nat
  /-- A genuine proposal signature in this prefix's signing context, by
  the named validator for the view and block hash. -/
  proposed : List Value → Nat → Nat → Nat → Prop

/-- Protocol checks at an honest Prepare. A re-proposal uses the genuine earlier
PrepareQC named by its previous-view TC, and an original proposal passes the
fresh-header origin checks (the Rust `header_defect` branches). -/
structure Admitted (app : Application) (run : Execution)
    (past : List Value) (v : Nat) (x : Value) (b : Block) : Prop where
  opened : app.openBlock x.blockHash = some b
  extendsParent : b.parent = past.headD app.anchor
  bodyMatches : app.hashPayload b.payload = b.payloadHash
  nonempty : b.payload ≠ []
  validResult : app.execute past b = some x.result
  signedProposal : app.proposed past (app.leader past v) v x.blockHash
  origin : (b.originView = v ∧ b.proposer = app.leader past v) ∨
    ∃ u < v, PrepareQC (run.history past) u x

def ExecuteBeforeVote (app : Application) (run : Execution) : Prop :=
  ∀ past p, (run.committee past).Honest p → ∀ t v x,
    (run.history past).events p t = .prepare v x → ∃ b, Admitted app run past v x b

/-- Every re-proposal traces back through decreasing views to a signed fresh
proposal. The origin remains bound to the same block throughout. -/
private theorem prepareValidity {run : Execution} {app : Application}
    (checked : ExecuteBeforeVote app run) {past v x} (qc : PrepareQC (run.history past) v x) :
    ∃ b, Admitted app run past v x b ∧ b.proposer = app.leader past b.originView ∧
      app.proposed past b.proposer b.originView x.blockHash := by
  induction v using Nat.strongRecOn with
  | ind v ih =>
    obtain ⟨p, honest, t, signed⟩ := qc.honestVote
    obtain ⟨b, admission⟩ := checked past p honest t v x signed
    refine ⟨b, admission, ?_⟩
    rcases admission.origin with ⟨origin, leader⟩ | ⟨u, earlier, high⟩
    · simpa [origin, leader] using And.intro leader admission.signedProposal
    · obtain ⟨prior, priorAdmission, leader, signedOrigin⟩ := ih u earlier high
      have eq : prior = b := Option.some.inj (priorAdmission.opened.symm.trans admission.opened)
      exact eq ▸ And.intro leader signedOrigin

/-- A CommitQC certifies a nonempty body extending the local agreed parent, the
deterministic execution result, and a proposal by the leader at its origin. -/
theorem commitValidity {run : Execution} {app : Application} (checked : ExecuteBeforeVote app run)
    {past v x} (qc : CommitQC (run.history past) v x) :
    ∃ b, app.openBlock x.blockHash = some b ∧ b.parent = past.headD app.anchor ∧
      app.hashPayload b.payload = b.payloadHash ∧ b.payload ≠ [] ∧
      app.execute past b = some x.result ∧ b.proposer = app.leader past b.originView ∧
      app.proposed past b.proposer b.originView x.blockHash := by
  obtain ⟨b, ok, leader, origin⟩ := prepareValidity checked (qc.honestPrepare (run.rules past))
  exact ⟨b, ok.opened, ok.extendsParent, ok.bodyMatches, ok.nonempty, ok.validResult, leader, origin⟩

end Sumeragi.Chain
