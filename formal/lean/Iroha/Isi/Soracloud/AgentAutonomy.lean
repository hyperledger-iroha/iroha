import Iroha.Isi.Soracloud.AgentBase

/-!
# Apartment autonomy

`AllowSoracloudAgentAutonomyArtifact`, `RunSoracloudAgentAutonomy` and
`RecordSoracloudAgentAutonomyExecution`. A run id `<apartment>:autonomy:<sequence>` and its checkpoint
key are represented by the sequence.
-/

namespace Iroha.Isi.Soracloud.Agent

namespace Allow
structure Args where
  apartment : Nat
  artifact : Nat
  provenance : Option Nat
  signed : AccountId → Bool
  fmtOk : Bool

def row (r : Apartment) (x : Args) (n : Nat) : Apartment :=
  Apartment.touch { r with
    allowlist := ⟨x.artifact, x.provenance, n⟩ :: r.allowlist.filter (·.artifact != x.artifact) } n

def after (s : State) (r : Apartment) (x : Args) (n : Nat) : State :=
  s.commitAgent (row r x n) (event s r .artifactAllowed n)

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require x.fmtOk .malformed
  require (x.signed a) .verification
  let w ← view
  let n ← expect w.fam.next .policy
  let r ← expect (w.fam.agents.apartments x.apartment) .notFound
  require (r.live w.fam.env.height) .policy
  require (r.can governanceAudit || r.can autonomyAllow) .policy
  require (!r.allowlist.any (fun u => u.artifact == x.artifact && u.provenance == x.provenance))
    .alreadyExists
  require (accepts (row r x n) (event w.fam r .artifactAllowed n)) .malformed
  setFam (after w.fam r x n)

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔
    w.authz.holds a manage = true ∧ x.fmtOk = true ∧ x.signed a = true ∧
    ∃ n, w.fam.next = some n ∧ ∃ r, w.fam.agents.apartments x.apartment = some r ∧
    r.live w.fam.env.height = true ∧ (r.can governanceAudit = true ∨ r.can autonomyAllow = true) ∧
    (r.allowlist.any fun u => u.artifact == x.artifact && u.provenance == x.provenance) = false ∧
    accepts (row r x n) (event w.fam r .artifactAllowed n) = true ∧
    w' = { w with fam := after w.fam r x n } := by
  isi_ok [exec]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true := ⟨((ok ..).1 h).1, ((ok ..).1 h).2.2.1⟩

/-- Exactly one rule of the artifact remains, the new one; budget and state are untouched. -/
theorem allows {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) (hk : Keyed w.fam) :
    ∃ r r', w.fam.agents.apartments x.apartment = some r ∧
      w'.fam.agents.apartments x.apartment = some r' ∧
      r'.allowlist.find? (·.artifact == x.artifact) = some ⟨x.artifact, x.provenance, w'.fam.seq⟩ ∧
      r'.remaining = r.remaining ∧ (Accounted r → Accounted r') ∧ w'.fam.seq = w.fam.seq + 1 := by
  obtain ⟨_, _, _, n, hn, r, hr, _, _, _, _, rfl⟩ := (ok ..).1 h
  refine ⟨r, row r x n, hr, ?_, List.find?_cons_of_pos (by simp), rfl,
    fun q => ⟨q.bytes, q.quota, q.budget⟩, (State.next_eq hn).2⟩
  rw [← hk _ _ hr]; exact upd_same _ _ _
end Allow

namespace Run
structure Args where
  apartment : Nat
  artifact : Nat
  provenance : Option Nat
  budget : Nat
  label : Nat
  /-- `autonomy_checkpoint_value_size` of the instruction's text. -/
  size : Nat
  signed : AccountId → Bool
  fmtOk : Bool

def keySize (r : Apartment) (k : Nat) : Nat := (mapGet r.keySizes k).getD 0

/-- `projected_agent_persistent_state_total_bytes`. -/
def projected (r : Apartment) (k size : Nat) : Option Nat :=
  addMax maxU64 (r.totalBytes - keySize r k) size

def row (r : Apartment) (x : Args) (total n : Nat) : Apartment :=
  Apartment.touch { r with
    remaining := r.remaining - x.budget
    runs := r.runs ++ [⟨n, x.artifact, x.provenance, x.budget, x.label, r.process, n⟩]
    totalBytes := total, keySizes := mapPut r.keySizes n x.size, lastCheckpoint := some n
    checkpoints := min (r.checkpoints + 1) maxU32 } n

def ev (s : State) (r : Apartment) (n : Nat) : AgentEvent :=
  { event s r .runApproved n with requestId := some n, run := some n }

def after (s : State) (r : Apartment) (x : Args) (total n : Nat) : State :=
  s.commitAgent (row r x total n) (ev s r n)

/-- The allow rule admits this provenance. -/
def ruleOk (u : AllowRule) (x : Args) : Bool := u.provenance.isNone || u.provenance == x.provenance

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require x.fmtOk .malformed
  require (x.signed a) .verification
  require (decide (0 < x.budget)) .malformed
  let w ← view
  let n ← expect w.fam.next .policy
  let r ← expect (w.fam.agents.apartments x.apartment) .notFound
  require (r.live w.fam.env.height) .policy
  require (r.can autonomyRun) .policy
  let u ← expect (r.allowlist.find? (·.artifact == x.artifact)) .policy
  require (ruleOk u x) .policy
  require (decide (x.budget ≤ r.remaining)) .policy
  let t ← expect (projected r n x.size) .malformed
  require (decide (t ≤ r.manifest.quota)) .policy
  require (accepts (row r x t n) (ev w.fam r n)) .malformed
  setFam (after w.fam r x t n)

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  w.authz.holds a manage = true ∧ x.fmtOk = true ∧ x.signed a = true ∧ 0 < x.budget ∧
  ∃ n, w.fam.next = some n ∧ ∃ r, w.fam.agents.apartments x.apartment = some r ∧
  r.live w.fam.env.height = true ∧ r.can autonomyRun = true ∧
  ∃ u, r.allowlist.find? (·.artifact == x.artifact) = some u ∧ ruleOk u x = true ∧
  x.budget ≤ r.remaining ∧ ∃ t, projected r n x.size = some t ∧ t ≤ r.manifest.quota ∧
  accepts (row r x t n) (ev w.fam r n) = true ∧ w' = { w with fam := after w.fam r x t n }

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, Step]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true := ⟨((ok ..).1 h).1, ((ok ..).1 h).2.2.1⟩

/-- The run spends at most the remaining budget, the spent and remaining budgets always add up to the
ceiling, and the state bytes equal the recorded key sizes inside the quota. -/
theorem spends {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) (hk : Keyed w.fam)
    (hfresh : ∀ r, w.fam.agents.apartments x.apartment = some r →
      ∀ q ∈ r.keySizes, q.1 ≤ w.fam.seq) :
    ∃ r r', w.fam.agents.apartments x.apartment = some r ∧
      w'.fam.agents.apartments x.apartment = some r' ∧ r'.remaining + x.budget = r.remaining ∧
      (Accounted r → Accounted r') ∧ w'.fam.seq = w.fam.seq + 1 := by
  obtain ⟨_, _, _, _, n, hn, r, hr, _, _, u, _, _, hb, t, ht, hq, _, rfl⟩ := (ok ..).1 h
  have hlt : w.fam.seq < n := by rw [(State.next_eq hn).2]; exact Nat.lt_succ_self _
  have hno : ∀ q ∈ r.keySizes, q.1 ≠ n := fun q hq => by have := hfresh r hr q hq; omega
  have hdel : mapDel r.keySizes n = r.keySizes :=
    List.filter_eq_self.2 fun q hq => by simpa using hno q hq
  have hget : keySize r n = 0 := by
    unfold keySize mapGet
    rw [List.find?_eq_none.2 fun q hq => by simpa using hno q hq]; rfl
  refine ⟨r, row r x t n, hr, ?_, Nat.sub_add_cancel hb, fun q => ⟨?_, hq, ?_⟩,
    (State.next_eq hn).2⟩
  · rw [← hk _ _ hr]; exact upd_same _ _ _
  · unfold projected at ht
    rw [hget] at ht
    have := (addMax_eq_some.1 ht).2
    show t = ((mapPut r.keySizes n x.size).map (·.2)).sum
    unfold mapPut
    rw [hdel, List.map_cons, List.sum_cons, ← q.bytes]
    omega
  · show r.remaining - x.budget + ((r.runs ++ [(⟨n, x.artifact, x.provenance, x.budget, x.label,
      r.process, n⟩ : Iroha.Isi.Soracloud.Run)]).map (·.budget)).sum = r.ceiling
    rw [List.map_append, List.sum_append, ← q.budget]
    simp only [List.map_cons, List.map_nil, List.sum_cons, List.sum_nil]
    omega
end Run

end Iroha.Isi.Soracloud.Agent
