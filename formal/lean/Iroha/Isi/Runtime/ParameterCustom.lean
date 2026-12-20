import Iroha.Isi.Runtime.ParameterNative

/-! SetParameter for stored custom parameters. Identities with a native rule of their own are written
out; every other typed identity is checked by `typedOk` against its committed predecessor. Identities
that are commands (committee operation, catalog transition, data-space retirement) never reach the
store and are modelled separately. -/

namespace Iroha.Isi.Runtime.Parameters

def nposId : String := "sumeragi_npos_parameters"
def clockId : String := "governance_clock_v1"
def handshakeId : String := "consensus_handshake_meta"
def feesId : String := "root_fees_v1"
def codeCapId : String := "max_contract_code_bytes"
def childId : String := "runtime_child_foundation_v1"
def candidateId : String := "parliament_candidate_testing_v1"
def checkpointId : String := "runtime_checkpoint_policy_v1"
def operatorId : String := "sccp_test_network_operator"

/-- Policies with a strict payload schema. `typedOk` additionally checks the proposed
ballot budgets at the signed cadence against the retained live casting windows. -/
def policyIds : List String :=
  ["runtime_upgrade_policy_v1", "runtime_provenance_policy_v1", "runtime_emergency_panel_v1",
   "parliament_lifecycle_v1", "parliament_ballot_v1", "private_dataspace_admission_v1"]

/-- Never written by SetParameter. -/
def reservedIds : List String :=
  ["nexus_runtime_catalog_v1", "nexus_dataspace_retirements_v1", "iroha:validation_fee_policy_registry_v1",
   "iroha:validation_fee_policy_v1", "iroha:validation_fee_governance_keyset_v1", "iroha:fx_corridor_policies"]

/-- Commands dispatched to their own handlers, modelled separately. -/
def commandIds : List String :=
  ["validator_committee_operation_v1", "nexus_catalog_transition_v1", "nexus_dataspace_retirement_v1",
   "nexus_lane_lifecycle_v1"]

def isHijiri (id : String) : Bool :=
  id == "iroha:hijiri_parameters_v1" || "iroha:hijiri_account_risk_v1:".isPrefixOf id

/-- Declared pending upload bytes of every authority stay within the new cap, and the running sum is
a `u64`. -/
def uploadsFit (cap : Nat) (us : List (AccountId × Nat)) : Bool :=
  us.all fun u => decide (((us.filter (fun x => x.1 == u.1)).map Prod.snd).sum ≤ cap)

def nposGuards (e : Env) (p : Nat) (s : State) : Guards :=
  [((e.npos p).isSome, .malformed), (s.height == 1 || (s.custom nposId).isSome, .closed),
   ((s.custom nposId).all (fun old => (e.npos old).any (fun x => (e.npos p).any (fun y =>
      y.xor == x.xor && y.evidence == x.evidence && y.slashing == x.slashing &&
        y.epochLength == x.epochLength))), .policy)]

def clockGuards (e : Env) (p : Nat) (s : State) : Guards :=
  [((e.clock p).any (fun c => clockOk c s.sumeragi.drift s.sumeragi.cadence), .policy)]

def handshakeGuards (e : Env) (p : Nat) (s : State) : Guards :=
  [(s.height == 1, .closed), ((e.cadence p).isSome, .malformed),
   (!s.sccp || (e.cadence p).any (fun c => sccpEpoch s.sumeragi.epochLength c), .policy)]

def feeGuards (e : Env) (p : Nat) (s : State) : Guards :=
  [(s.feeScope.isSome, .policy), ((e.fee p).isSome, .malformed), (s.feeScope.any (fun sc => e.feeScopeOk p sc), .policy),
   (initialGenesis s || ((s.custom feesId).bind e.fee).all (fun old => e.fee p == some old), .policy)]

def classGuards (e : Env) (a : AccountId) (id : String) (p : Nat) (s : State) : Guards :=
  [(!reservedIds.contains id, .closed), (!commandIds.contains id, .malformed),
   (id != operatorId || (initialGenesis s && s.authenticatedGlobalInput && (s.custom id).isNone), .policy),
   (id != operatorId || (e.operatorAccount p).isSome, .malformed),
   (id != candidateId || (!s.callback && (s.custom candidateId).isNone && s.candidate == some (p, a)), .unauthorized),
   (id != childId || !s.childFounded || s.genesisChild == some p, .policy),
   (!policyIds.contains id || e.policyOk id p, .malformed),
   (id != checkpointId || !s.lifecycleInstalled || e.policyOk id p, .malformed),
   (!s.recognized.contains id || e.policyOk id p, .malformed),
   (e.typedOk id s (s.custom id) p, .policy),
   (id != codeCapId || (e.codeCap p).any (fun c => decide (c ≤ portableCodeMax) && uploadsFit c s.uploads), .policy)] ++
  (if id = nposId then nposGuards e p s else []) ++ (if id = clockId then clockGuards e p s else []) ++
  (if id = handshakeId then handshakeGuards e p s else []) ++ (if id = feesId then feeGuards e p s else [])

def settlementId : String := "private_settlement_policy_v1"

/-- The payload that is stored: a private-settlement update carries the executing height. -/
def stored (e : Env) (id : String) (p : Nat) (s : State) : Nat := if id = settlementId then e.schedule s.height p else p

/-- The stored successor. Genesis handshake metadata also fixes the cadence. -/
def withCustom (e : Env) (id : String) (p : Nat) (s : State) : State :=
  { s with custom := put s.custom id (some (stored e id p s))
           sumeragi := if id = handshakeId then { s.sumeragi with cadence := (e.cadence p).getD s.sumeragi.cadence }
                       else s.sumeragi
           candidate := if id = candidateId then none else s.candidate }

def permFor (id : String) : Perm := if isHijiri id then canSetHijiri else canSet

def setCustom (e : Env) (a : AccountId) (id : String) (p : Nat) : Prog State Unit :=
  update (fun w => admission (permFor id) a w ++ classGuards e a id p w.fam ++ [(e.admits (withCustom e id p w.fam), .policy)])
    (fun w => withCustom e id p w.fam)

theorem setCustom_ok (e a id p) (w w' : World State) : (setCustom e a id p).run w = .ok ((), w') ↔
    Admitted (permFor id) a w ∧ (∀ g ∈ classGuards e a id p w.fam, g.1 = true) ∧
      e.admits (withCustom e id p w.fam) = true ∧ w' = { w with fam := withCustom e id p w.fam } := by
  rw [setCustom, update_ok]
  simp only [List.forall_mem_append, admission_ok, List.forall_mem_cons, List.not_mem_nil, false_implies,
    implies_true, and_true, and_assoc]
theorem setCustom_within (e a id p) : (setCustom e a id p).Within Effects.tables := update_within _ _
theorem setCustom_authority {e a id p} {w w' : World State} (h : (setCustom e a id p).run w = .ok ((), w')) :
    Admitted (permFor id) a w := ((setCustom_ok ..).1 h).1

/-- Reserved and command identities are never stored by SetParameter. -/
theorem setCustom_reserved {e a id p} {w w' : World State} (r : id ∈ reservedIds ∨ id ∈ commandIds) :
    (setCustom e a id p).run w ≠ .ok ((), w') := by
  intro h
  have g := ((setCustom_ok ..).1 h).2.1
  simp only [classGuards, List.forall_mem_append, List.forall_mem_cons] at g
  rcases r with r | r
  · have := g.1.1.1.1.1; simp [r] at this
  · have := g.1.1.1.1.2.1; simp [r] at this

/-- Installing the test-network operator requires the authenticated Global genesis input, a vacant
slot and a decodable account. Even an identical second assignment fails the vacancy check. -/
theorem setCustom_operator_once {e a p} {w w' : World State}
    (h : (setCustom e a operatorId p).run w = .ok ((), w')) :
    initialGenesis w.fam = true ∧ w.fam.authenticatedGlobalInput = true ∧
      w.fam.custom operatorId = none ∧ ∃ account, e.operatorAccount p = some account := by
  have g := ((setCustom_ok ..).1 h).2.1
  have slot := g (initialGenesis w.fam && w.fam.authenticatedGlobalInput && (w.fam.custom operatorId).isNone, .policy)
    (by simp [classGuards])
  have payload := g ((e.operatorAccount p).isSome, .malformed) (by simp [classGuards])
  obtain ⟨auth, empty⟩ := Bool.and_eq_true_iff.mp slot
  obtain ⟨gen, source⟩ := Bool.and_eq_true_iff.mp auth
  exact ⟨gen, source, by simpa using empty, Option.isSome_iff_exists.mp payload⟩

/-- Once a block is committed, even a height-one header preserves the fee asset and sponsor custody. -/
theorem setCustom_fees_preserve_identity {e : Env} {a p old} {w w' : World State}
    (history : w.fam.noHistory = false)
    (original : (w.fam.custom feesId).bind e.fee = some old)
    (h : (setCustom e a feesId p).run w = .ok ((), w')) :
    e.fee p = some old := by
  have g := ((setCustom_ok ..).1 h).2.1
  have identity := g (initialGenesis w.fam ||
      ((w.fam.custom feesId).bind e.fee).all (fun prior => e.fee p == some prior), .policy)
    (by simp [classGuards, feeGuards])
  simpa [initialGenesis, history, original] using identity

/-- The signed handshake metadata and the cadence it fixes are immutable after genesis. -/
theorem setCustom_handshake {e a id p} {w w' : World State} (hg : w.fam.height ≠ 1)
    (h : (setCustom e a id p).run w = .ok ((), w')) :
    id ≠ handshakeId ∧ w'.fam.custom handshakeId = w.fam.custom handshakeId ∧ w'.fam.sumeragi = w.fam.sumeragi := by
  obtain ⟨_, g, _, rfl⟩ := (setCustom_ok ..).1 h
  have ne : id ≠ handshakeId := by
    intro e1; subst e1
    have := g (w.fam.height == 1, .closed) (by simp [classGuards, handshakeGuards])
    exact hg (by simpa using this)
  have ne' : handshakeId ≠ id := fun q => ne q.symm
  exact ⟨ne, by simp [withCustom, put_ne ne'], by simp [withCustom, ne]⟩

/-- An installed NPoS policy keeps its XOR asset, evidence horizon, slashing delay and epoch length. -/
theorem setCustom_npos {e a p} {w w' : World State} (h : (setCustom e a nposId p).run w = .ok ((), w'))
    {old : Nat} {x : Npos} (ho : w.fam.custom nposId = some old) (hx : e.npos old = some x) :
    ∃ y, e.npos p = some y ∧ y.xor = x.xor ∧ y.evidence = x.evidence ∧ y.slashing = x.slashing ∧
      y.epochLength = x.epochLength := by
  obtain ⟨_, g, _, _⟩ := (setCustom_ok ..).1 h
  have hn : ∀ q ∈ nposGuards e p w.fam, q.1 = true := fun q m => g q (by simp [classGuards, m])
  simp only [nposGuards, List.forall_mem_cons, List.not_mem_nil, false_implies, implies_true, and_true,
    ho, hx, Option.all_some, Option.any_some, beq_iff_eq, Option.any_eq_true, Bool.and_eq_true] at hn
  obtain ⟨_, _, y, hy, ⟨⟨⟨a1, a2⟩, a3⟩, a4⟩⟩ := hn
  exact ⟨y, hy, a1, a2, a3, a4⟩

end Iroha.Isi.Runtime.Parameters
