import Iroha.Isi.Soracloud.AgentBase

/-!
# Apartment wallet spends

`RequestSoracloudAgentWalletSpend` and `ApproveSoracloudAgentWalletSpend` keep an allowance book: a
request id is used once, a pending request is approved once, and the approved total of a UTC day
stays within the daily limit. Neither instruction moves any asset.
-/

namespace Iroha.Isi.Soracloud.Agent

/-- `wallet_day_bucket`. -/
def day (s : State) : Nat := s.env.rawMs / 86400000

/-- `wallet_day_spent`. -/
def spentOn (r : Apartment) (d : AssetDefId) (t : Nat) : Nat :=
  ((r.spend.find? fun e => e.asset == d && e.day == t).map (·.spent)).getD 0

/-- `wallet_record_spend`. -/
def recordSpend (r : Apartment) (d : AssetDefId) (t v : Nat) : Apartment :=
  { r with spend := ⟨d, t, v⟩ :: r.spend.filter fun e => !(e.asset == d && e.day == t) }

theorem spentOn_record (r : Apartment) (d d' : AssetDefId) (t t' v : Nat) :
    spentOn (recordSpend r d t v) d' t' = if d' = d ∧ t' = t then v else spentOn r d' t' := by
  unfold spentOn recordSpend
  by_cases h : d' = d ∧ t' = t
  · rw [List.find?_cons_of_pos (by simp [h.1, h.2]), if_pos h]; rfl
  · rw [List.find?_cons_of_neg (by simp; intro e1 e2; exact h ⟨e1.symm, e2.symm⟩), if_neg h,
      List.find?_filter]
    congr 2
    refine congrArg (List.find? · r.spend) (funext fun e => ?_)
    by_cases he : e.asset = d' ∧ e.day = t'
    · have : (e.asset == d && e.day == t) = false := by
        cases hc : (e.asset == d && e.day == t) with
        | false => rfl
        | true =>
          simp only [Bool.and_eq_true, beq_iff_eq] at hc
          exact absurd ⟨he.1.symm.trans hc.1, he.2.symm.trans hc.2⟩ h
      have h2 : (e.asset == d' && e.day == t') = true := by simp [he.1, he.2]
      simp only [this, h2, Bool.not_false, and_self, decide_true]
    · have : (e.asset == d' && e.day == t') = false := by
        simpa using fun e1 => fun e2 => he ⟨e1, e2⟩
      simp [this]

/-- `agent_spend_limit_for_asset_definition`: the first limit whose literal resolves to the asset at
this block. -/
def limitFor (s : State) (r : Apartment) (d : AssetDefId) : Option SpendLimit :=
  r.manifest.limits.find? fun l => s.env.resolveAsset l.asset == some d

/-- A wallet request id of this apartment appears in the audit history. -/
def usedBefore (s : State) (apartment id : Nat) : Bool :=
  s.agents.events.any fun e => e.apartment == apartment && e.requestId == some id &&
    (e.action == .walletRequested || e.action == .walletApproved)

def spendEvent (s : State) (r : Apartment) (action : AgentAction) (n id : Nat) (d : AssetDefId)
    (q : Nat) : AgentEvent :=
  { event s r action n with requestId := some id, asset := some d, amount := some q
                            walletLimit := limitFor s r d }

/-- Replay checks the committed limit without consulting a later alias mapping.
Hash equality is modeled by equality of the committed fields. -/
def spendBound (e : AgentEvent) (r : Apartment) (bucket : Nat) : Prop :=
  ∃ d q l, e.asset = some d ∧ e.amount = some q ∧ e.walletLimit = some l ∧
    l ∈ r.manifest.limits ∧ q ≤ l.perTx ∧ spentOn r d bucket + q ≤ l.perDay

theorem spendEvent_bound {s : State} {r : Apartment} {d : AssetDefId} {l : SpendLimit}
    {q t : Nat} (action : AgentAction) (n id : Nat)
    (hl : limitFor s r d = some l) (hp : q ≤ l.perTx)
    (ht : checkedAdd (spentOn r d (day s)) q = some t) (hd : t ≤ l.perDay) :
    spendBound (spendEvent s r action n id d q) r (day s) := by
  refine ⟨d, q, l, rfl, rfl, hl, List.mem_of_find?_eq_some hl, hp, ?_⟩
  rw [← (checkedAdd_eq_some.1 ht).2]
  exact hd

namespace Request
structure Args where
  apartment : Nat
  id : Nat
  asset : Nat
  amount : Nat
  signed : AccountId → Bool
  /-- Canonical request id and asset literal text. -/
  fmtOk : Bool

def row (s : State) (r : Apartment) (x : Args) (d : AssetDefId) (total n : Nat) : Apartment :=
  Apartment.touch (if r.can walletAutoApprove then recordSpend r d (day s) total
    else { r with pending := ⟨x.id, d, x.amount, n⟩ :: r.pending }) n

def action (r : Apartment) : AgentAction :=
  if r.can walletAutoApprove then .walletApproved else .walletRequested

def ev (s : State) (r : Apartment) (x : Args) (d : AssetDefId) (n : Nat) : AgentEvent :=
  spendEvent s r (action r) n x.id d x.amount

def after (s : State) (r : Apartment) (x : Args) (d : AssetDefId) (total n : Nat) : State :=
  s.commitAgent (row s r x d total n) (ev s r x d n)

/-- Both limits and the amount fit the asset's numeric specification. -/
def specOk (sp : NumericSpec) (l : SpendLimit) : Bool := sp.admits l.perTx && sp.admits l.perDay

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require x.fmtOk .malformed
  require (x.signed a) .verification
  require (decide (0 < x.amount)) .malformed
  let w ← view
  let d ← expect (w.fam.env.resolveAsset x.asset) .malformed
  let sp ← expect (w.ledger.spec d) .notFound
  require (sp.admits x.amount) .spec
  let n ← expect w.fam.next .policy
  let r ← expect (w.fam.agents.apartments x.apartment) .notFound
  require (!(r.pending.any (·.id == x.id) || usedBefore w.fam x.apartment x.id)) .alreadyExists
  require (r.live w.fam.env.height) .policy
  require (r.can walletSign) .policy
  let l ← expect (limitFor w.fam r d) .policy
  require (specOk sp l) .spec
  require (decide (x.amount ≤ l.perTx)) .policy
  let t ← expect (checkedAdd (spentOn r d (day w.fam)) x.amount) .arithmetic
  require (decide (t ≤ l.perDay)) .policy
  require (accepts (row w.fam r x d t n) (ev w.fam r x d n)) .malformed
  setFam (after w.fam r x d t n)

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  w.authz.holds a manage = true ∧ x.fmtOk = true ∧ x.signed a = true ∧ 0 < x.amount ∧
  ∃ d, w.fam.env.resolveAsset x.asset = some d ∧ ∃ sp, w.ledger.spec d = some sp ∧
  sp.admits x.amount = true ∧ ∃ n, w.fam.next = some n ∧
  ∃ r, w.fam.agents.apartments x.apartment = some r ∧
  (r.pending.any (·.id == x.id) || usedBefore w.fam x.apartment x.id) = false ∧
  r.live w.fam.env.height = true ∧ r.can walletSign = true ∧ ∃ l, limitFor w.fam r d = some l ∧
  specOk sp l = true ∧ x.amount ≤ l.perTx ∧
  ∃ t, checkedAdd (spentOn r d (day w.fam)) x.amount = some t ∧ t ≤ l.perDay ∧
  accepts (row w.fam r x d t n) (ev w.fam r x d n) = true ∧
  w' = { w with fam := after w.fam r x d t n }

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, Step]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true := ⟨((ok ..).1 h).1, ((ok ..).1 h).2.2.1⟩

/-- No asset moves, whatever is requested or auto-approved. -/
theorem no_value {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) : w'.ledger = w.ledger := by
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, rfl⟩ := (ok ..).1 h
  rfl

theorem replay_bound {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    ∃ r e, w.fam.agents.apartments x.apartment = some r ∧
      w'.fam.agents.events.head? = some e ∧ spendBound e r (day w.fam) := by
  obtain ⟨_, _, _, _, d, _, _, _, _, n, _, r, hr, _, _, _, l, hl, _, hp, t, ht, hd, _, rfl⟩ :=
    (ok ..).1 h
  exact ⟨r, ev w.fam r x d n, hr, rfl, spendEvent_bound _ _ _ hl hp ht hd⟩

/-- The accepted amount is inside both limits of the resolved asset, the book of the day stays
inside the daily limit, and the request id was fresh and is used afterwards. -/
theorem within_limits {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) (hk : Keyed w.fam) :
    ∃ d r l r', w.fam.agents.apartments x.apartment = some r ∧ limitFor w.fam r d = some l ∧
      r.can walletSign = true ∧ x.amount ≤ l.perTx ∧
      w'.fam.agents.apartments x.apartment = some r' ∧
      (r.can walletAutoApprove = true → spentOn r' d (day w.fam) =
        spentOn r d (day w.fam) + x.amount ∧ spentOn r' d (day w.fam) ≤ l.perDay) ∧
      (r.can walletAutoApprove = false → r'.spend = r.spend) ∧
      usedBefore w.fam x.apartment x.id = false ∧ usedBefore w'.fam x.apartment x.id = true ∧
      w'.fam.seq = w.fam.seq + 1 := by
  obtain ⟨_, _, _, _, d, _, sp, _, _, n, hn, r, hr, hu, _, hc, l, hl, _, hp, t, ht, hd, _, rfl⟩ :=
    (ok ..).1 h
  have hname := hk _ _ hr
  simp only [Bool.or_eq_false_iff] at hu
  refine ⟨d, r, l, row w.fam r x d t n, hr, hl, hc, hp, ?_, fun hauto => ?_, fun hauto => ?_, hu.2,
    ?_, (State.next_eq hn).2⟩
  · rw [← hname]
    show upd _ (row w.fam r x d t n).manifest.name _ _ = _
    have : (row w.fam r x d t n).manifest = r.manifest := by
      unfold row; split <;> rfl
    rw [this]; exact upd_same _ _ _
  · have e : spentOn (row w.fam r x d t n) d (day w.fam) = t := by
      show spentOn (row w.fam r x d t n) _ _ = _
      unfold row
      rw [if_pos hauto]
      exact (spentOn_record r d d _ _ t).trans (if_pos ⟨rfl, rfl⟩)
    rw [e]
    exact ⟨(checkedAdd_eq_some.1 ht).2, hd⟩
  · unfold row; rw [if_neg (by simp [hauto])]; rfl
  · show ((ev w.fam r x d n) :: w.fam.agents.events).any _ = true
    rw [List.any_cons, Bool.or_eq_true]
    refine Or.inl ?_
    unfold ev spendEvent event action
    split <;> simp [hname]

/-- A request id cannot be used again for the same apartment. -/
theorem no_replay {a a' x y} {w w' w'' : W} (h : (exec a x).run w = .ok ((), w'))
    (hk : Keyed w.fam) (e1 : y.apartment = x.apartment) (e2 : y.id = x.id) :
    (exec a' y).run w' ≠ .ok ((), w'') := by
  intro h2
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, hu, _⟩ := within_limits h hk
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, _, hf, _⟩ := (ok ..).1 h2
  simp only [Bool.or_eq_false_iff] at hf
  rw [e1, e2, hu] at hf
  cases hf.2
end Request

end Iroha.Isi.Soracloud.Agent
