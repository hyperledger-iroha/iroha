import Iroha.Isi.Soracloud.AgentBase

/-!
# Apartment lifecycle

`DeploySoracloudAgentApartment`, `RenewSoracloudAgentLease`, `RestartSoracloudAgentApartment` and
`RevokeSoracloudAgentPolicy`. None of them moves value.
-/

namespace Iroha.Isi.Soracloud.Agent

namespace Deploy
structure Args where
  manifest : Manifest
  blocks : Nat
  budget : Nat
  signed : AccountId → Bool
  /-- `AgentApartmentManifestV1::validate`. -/
  fmtOk : Bool

def row (s : State) (x : Args) (n expires : Nat) : Apartment :=
  { manifest := x.manifest, deployedSeq := n, leaseStarted := s.env.height, leaseExpires := expires
    lastRenewed := s.env.height, restarts := 0, lastRestart := none, process := 1, processSeq := n
    lastActive := n, lastCheckpoint := none, checkpoints := 0, totalBytes := 0, keySizes := []
    revoked := [], pending := [], spend := [], mailbox := [], ceiling := x.budget
    remaining := x.budget, allowlist := [], runs := [] }

def after (s : State) (x : Args) (n expires : Nat) : State :=
  s.commitAgent (row s x n expires) (event s (row s x n expires) .deploy n)

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require (x.signed a) .verification
  require (x.fmtOk && decide (0 < x.blocks) && decide (0 < x.budget)) .malformed
  let w ← view
  expectNone (w.fam.agents.apartments x.manifest.name) .alreadyExists
  let e ← expect (addMax maxU64 w.fam.env.height x.blocks) .malformed
  let n ← expect w.fam.next .policy
  require (accepts (row w.fam x n e) (event w.fam (row w.fam x n e) .deploy n)) .malformed
  setFam (after w.fam x n e)

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔
    w.authz.holds a manage = true ∧ x.signed a = true ∧ x.fmtOk = true ∧ 0 < x.blocks ∧
    0 < x.budget ∧ w.fam.agents.apartments x.manifest.name = none ∧
    ∃ e, addMax maxU64 w.fam.env.height x.blocks = some e ∧ ∃ n, w.fam.next = some n ∧
    accepts (row w.fam x n e) (event w.fam (row w.fam x n e) .deploy n) = true ∧
    w' = { w with fam := after w.fam x n e } := by
  isi_ok [exec]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true := ⟨((ok ..).1 h).1, ((ok ..).1 h).2.1⟩

/-- An apartment is created once, at process generation one, with its full budget and no state. -/
theorem creates {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.fam.agents.apartments x.manifest.name = none ∧ w'.fam.seq = w.fam.seq + 1 ∧
      ∃ r, w'.fam.agents.apartments x.manifest.name = some r ∧ r.process = 1 ∧ Accounted r ∧
        r.leaseExpires = w.fam.env.height + x.blocks := by
  obtain ⟨_, _, _, _, _, hf, e, he, n, hn, _, rfl⟩ := (ok ..).1 h
  exact ⟨hf, (State.next_eq hn).2, row w.fam x n e, upd_same _ _ _, rfl,
    ⟨rfl, Nat.zero_le _, rfl⟩, (addMax_eq_some.1 he).2⟩

theorem no_replay {a a' x y} {w w' w'' : W} (h : (exec a x).run w = .ok ((), w'))
    (e : y.manifest.name = x.manifest.name) : (exec a' y).run w' ≠ .ok ((), w'') := by
  intro h2
  obtain ⟨_, _, r, hr, _⟩ := creates h
  have := (creates h2).1
  rw [e, hr] at this; cases this
end Deploy

namespace Renew
structure Args where
  apartment : Nat
  blocks : Nat
  signed : AccountId → Bool
  fmtOk : Bool

def row (s : State) (r : Apartment) (n expires : Nat) : Apartment :=
  Apartment.touch { r with leaseExpires := expires, lastRenewed := s.env.height } n

def after (s : State) (r : Apartment) (n expires : Nat) : State :=
  s.commitAgent (row s r n expires) (event s r .leaseRenew n)

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require (x.signed a) .verification
  require (x.fmtOk && decide (0 < x.blocks)) .malformed
  let w ← view
  let r ← expect (w.fam.agents.apartments x.apartment) .notFound
  let e ← expect (addMax maxU64 (max r.leaseExpires w.fam.env.height) x.blocks) .malformed
  let n ← expect w.fam.next .policy
  require (accepts (row w.fam r n e) (event w.fam r .leaseRenew n)) .malformed
  setFam (after w.fam r n e)

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔
    w.authz.holds a manage = true ∧ x.signed a = true ∧ x.fmtOk = true ∧ 0 < x.blocks ∧
    ∃ r, w.fam.agents.apartments x.apartment = some r ∧
    ∃ e, addMax maxU64 (max r.leaseExpires w.fam.env.height) x.blocks = some e ∧
    ∃ n, w.fam.next = some n ∧ accepts (row w.fam r n e) (event w.fam r .leaseRenew n) = true ∧
    w' = { w with fam := after w.fam r n e } := by
  isi_ok [exec]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true := ⟨((ok ..).1 h).1, ((ok ..).1 h).2.1⟩

/-- Renewal strictly extends the lease and changes neither the budget nor the process. -/
theorem extends_ {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) (hk : Keyed w.fam) :
    ∃ r r', w.fam.agents.apartments x.apartment = some r ∧
      w'.fam.agents.apartments x.apartment = some r' ∧ r.leaseExpires < r'.leaseExpires ∧
      r'.process = r.process ∧ r'.remaining = r.remaining ∧ (Accounted r → Accounted r') ∧
      w'.fam.seq = w.fam.seq + 1 := by
  obtain ⟨_, _, _, hb, r, hr, e, he, n, hn, _, rfl⟩ := (ok ..).1 h
  refine ⟨r, row w.fam r n e, hr, ?_, ?_, rfl, rfl, fun q => ⟨q.bytes, q.quota, q.budget⟩,
    (State.next_eq hn).2⟩
  · rw [← hk _ _ hr]; exact upd_same _ _ _
  · show r.leaseExpires < e
    have := (addMax_eq_some.1 he).2
    have := Nat.le_max_left r.leaseExpires w.fam.env.height
    omega
end Renew

namespace Restart
structure Args where
  apartment : Nat
  signed : AccountId → Bool
  /-- Nonblank reason. -/
  fmtOk : Bool

def row (r : Apartment) (n : Nat) : Apartment :=
  Apartment.touch { r with restarts := min (r.restarts + 1) maxU32, lastRestart := some n
                           process := max (min (r.process + 1) maxU64) 1, processSeq := n } n

def after (s : State) (r : Apartment) (n : Nat) : State :=
  s.commitAgent (row r n) (event s r .restart n)

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require x.fmtOk .malformed
  require (x.signed a) .verification
  let w ← view
  let n ← expect w.fam.next .policy
  let r ← expect (w.fam.agents.apartments x.apartment) .notFound
  require (r.live w.fam.env.height) .policy
  require (accepts (row r n) (event w.fam r .restart n)) .malformed
  setFam (after w.fam r n)

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔
    w.authz.holds a manage = true ∧ x.fmtOk = true ∧ x.signed a = true ∧
    ∃ n, w.fam.next = some n ∧ ∃ r, w.fam.agents.apartments x.apartment = some r ∧
    r.live w.fam.env.height = true ∧ accepts (row r n) (event w.fam r .restart n) = true ∧
    w' = { w with fam := after w.fam r n } := by
  isi_ok [exec]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true := ⟨((ok ..).1 h).1, ((ok ..).1 h).2.2.1⟩

/-- A live apartment restarts with the next process generation, below the word bound. -/
theorem advances {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) (hk : Keyed w.fam) :
    ∃ r r', w.fam.agents.apartments x.apartment = some r ∧ r.live w.fam.env.height = true ∧
      w'.fam.agents.apartments x.apartment = some r' ∧
      (r.process < maxU64 → r'.process = r.process + 1) ∧ r'.remaining = r.remaining ∧
      (Accounted r → Accounted r') ∧ w'.fam.seq = w.fam.seq + 1 := by
  obtain ⟨_, _, _, n, hn, r, hr, hl, _, rfl⟩ := (ok ..).1 h
  refine ⟨r, row r n, hr, hl, ?_, fun hp => ?_, rfl, fun q => ⟨q.bytes, q.quota, q.budget⟩,
    (State.next_eq hn).2⟩
  · rw [← hk _ _ hr]; exact upd_same _ _ _
  · show max (min (r.process + 1) maxU64) 1 = _
    omega
end Restart

namespace Revoke
structure Args where
  apartment : Nat
  capability : Nat
  signed : AccountId → Bool
  fmtOk : Bool

def row (r : Apartment) (c n : Nat) : Apartment :=
  Apartment.touch { r with revoked := c :: r.revoked } n

def after (s : State) (r : Apartment) (c n : Nat) : State :=
  s.commitAgent (row r c n) (event s r .policyRevoked n)

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require x.fmtOk .malformed
  require (x.signed a) .verification
  let w ← view
  let n ← expect w.fam.next .policy
  let r ← expect (w.fam.agents.apartments x.apartment) .notFound
  require (r.manifest.capabilities.contains x.capability) .policy
  require (!r.revoked.contains x.capability) .policy
  require (accepts (row r x.capability n) (event w.fam r .policyRevoked n)) .malformed
  setFam (after w.fam r x.capability n)

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔
    w.authz.holds a manage = true ∧ x.fmtOk = true ∧ x.signed a = true ∧
    ∃ n, w.fam.next = some n ∧ ∃ r, w.fam.agents.apartments x.apartment = some r ∧
    r.manifest.capabilities.contains x.capability = true ∧
    r.revoked.contains x.capability = false ∧
    accepts (row r x.capability n) (event w.fam r .policyRevoked n) = true ∧
    w' = { w with fam := after w.fam r x.capability n } := by
  isi_ok [exec]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true := ⟨((ok ..).1 h).1, ((ok ..).1 h).2.2.1⟩

/-- A revoked capability is inactive, and no other capability changes. -/
theorem revokes {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) (hk : Keyed w.fam) :
    ∃ r r', w.fam.agents.apartments x.apartment = some r ∧ r.can x.capability = true ∧
      w'.fam.agents.apartments x.apartment = some r' ∧ r'.can x.capability = false ∧
      (∀ c, c ≠ x.capability → r'.can c = r.can c) ∧ (Accounted r → Accounted r') ∧
      w'.fam.seq = w.fam.seq + 1 := by
  obtain ⟨_, _, _, n, hn, r, hr, hc, hv, _, rfl⟩ := (ok ..).1 h
  refine ⟨r, row r x.capability n, hr, ?_, ?_, ?_, fun c hne => ?_,
    fun q => ⟨q.bytes, q.quota, q.budget⟩, (State.next_eq hn).2⟩
  · unfold Apartment.can; rw [hc, hv]; rfl
  · rw [← hk _ _ hr]; exact upd_same _ _ _
  · simp [Apartment.can, row, Apartment.touch]
  · simp [Apartment.can, row, Apartment.touch, hne]
end Revoke

end Iroha.Isi.Soracloud.Agent
