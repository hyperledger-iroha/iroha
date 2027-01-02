import Iroha.Isi.Runtime.ParameterNative

/-! SetParameter for stored custom parameters. Identities with a native rule of their own are written
out; every other typed identity is checked by `typedOk` against its committed predecessor. A staking
policy is also checked against the accounts and enrollments that a due slash needs, and neither a fee
nor a staking policy may name the reserve of a private pool. Identities
that are commands (committee operation, catalog transition, data-space retirement) never reach the
store and are modelled separately. -/

namespace Iroha.Isi.Runtime.Parameters

def nposId : String := "sumeragi_npos_parameters"
def clockId : String := "governance_clock_v1"
def servicePolicies : List String := [clockId, "parliament_lifecycle_v1", "parliament_ballot_v1"]

/-- An absent policy has its canonical default. NPoS contributes only its epoch length,
which `nposGuards` already preserves in every post-genesis update. -/
def customContinuity (e : Env) (s : State) (id : String) (p : Nat) : Bool :=
  (protectedService e s).all fun q =>
    if servicePolicies.contains id then
      q.covered && p == (s.custom id).getD (q.defaultPolicy id)
    else id != nposId || q.covered

def handshakeId : String := "consensus_handshake_meta"
def feesId : String := "root_fees_v1"
def codeCapId : String := "max_contract_code_bytes"
def childId : String := "runtime_child_foundation_v1"
def candidateId : String := "parliament_candidate_testing_v1"
def checkpointId : String := "runtime_checkpoint_policy_v1"
def operatorId : String := "sccp_test_network_operator"
def xmssId : String := "sumeragi_xmss_v1"
def pqBeaconId : String := "sumeragi_pq_beacon"
def outboundSeatsId : String := "sccp_outbound_seats_v1"
def votingId : String := "validator_voting_upgrade_v1"
def registrarsId : String := "trigger_registration_policy_v1"
def protectedNamespacesId : String := "gov_protected_namespaces"

/-- Publication is strictly before selection. Read the previous order from the original table,
so an undecodable value cannot free the election or its preparation epoch. -/
def votingPublication (v : VotingInputs) (p : Nat) (s : State) : Bool :=
  s.height != 1 && (v.decode p).any fun plan =>
    plan.valid && (v.ready s.height).any fun current =>
      current.network == v.network && current.npos && current.network == plan.network &&
      current.incumbent == plan.source && decide (current.index < plan.selectionEpoch) &&
      (s.custom votingId).all fun raw => (v.decode raw).any fun old =>
        old.valid && old.network == plan.network && decide (satAdd old.selectionEpoch 2 ≤ current.index)

/-- Policies with a strict payload schema. `typedOk` additionally checks the proposed
ballot budgets at the signed cadence against the retained live casting windows. For the protected
contract namespaces, `policyOk` is the parser that the deployment and call gates read with. -/
def policyIds : List String :=
  ["runtime_upgrade_policy_v1", "runtime_provenance_policy_v1", "runtime_emergency_panel_v1",
   "parliament_lifecycle_v1", "parliament_ballot_v1", "private_dataspace_admission_v1",
   protectedNamespacesId]

/-- Never written by SetParameter. -/
def reservedIds : List String :=
  ["nexus_runtime_catalog_v1", "nexus_dataspace_retirements_v1", "iroha:validation_fee_policy_registry_v1",
   "iroha:validation_fee_policy_v1", "iroha:validation_fee_governance_keyset_v1", "sccp_outbound_transfer_limits",
   "iroha:fx_corridor_policies"]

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

/-- The list of accounts that may register triggers, as the trigger instructions read it. -/
def committedRegistrars (e : Env) (s : State) : Registry.TriggerPolicy.Registrars :=
  match s.custom registrarsId with
  | none => .absent
  | some p => Registry.TriggerPolicy.read (e.registrars p)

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
   (id != xmssId || (s.height == 1 && e.policyOk xmssId p), .policy),
   (id != pqBeaconId || (s.height == 1 && p == e.voting.pqV1), .policy),
   (id != votingId || votingPublication e.voting p s, .policy),
   (customContinuity e s id p, .policy),
   (id != operatorId || (initialGenesis s && s.authenticatedGlobalInput && (s.custom id).isNone), .policy),
   (id != operatorId || (e.operatorAccount p).isSome, .malformed),
   (id != outboundSeatsId || (s.height == 1 && s.authenticatedGlobalInput && (s.custom id).isNone), .policy),
   (id != registrarsId || s.height == 1 || (s.custom id).isSome, .policy),
   (id != registrarsId || Registry.TriggerPolicy.read (e.registrars p) != .unreadable, .malformed),
   (id != candidateId || (!s.callback && (s.custom candidateId).isNone && s.candidate == some (p, a)), .unauthorized),
   (id != childId || !s.childFounded || s.genesisChild == some p, .policy),
   (!policyIds.contains id || e.policyOk id p, .malformed),
   (id != checkpointId || !s.lifecycleInstalled || e.policyOk id p, .malformed),
   (!s.recognized.contains id || e.policyOk id p, .malformed),
   (e.typedOk id s (s.custom id) p, .policy),
   (id != codeCapId || (e.codeCap p).any (fun c => decide (c ≤ portableCodeMax) && uploadsFit c s.uploads), .policy)] ++
  (if id = nposId then nposGuards e p s else []) ++ (if id = clockId then clockGuards e p s else []) ++
  (if id = handshakeId then handshakeGuards e p s else []) ++ (if id = feesId then feeGuards e p s else [])

def stakingId : String := "public_lane_staking_v1"

/-- Signed genesis may set the staking policy before it registers these accounts. Later, a sink that
cannot receive a due slash would stop every proposer, so the escrow and the slash sink must be
registered and hold an active enrollment of the staking asset. -/
def stakingGuards (e : Env) (id : String) (p : Nat) (w : World State) : Guards :=
  [(id != stakingId || initialGenesis w.fam || (e.stakingCustody p).any (fun (d, escrow, sink) =>
      [escrow, sink].all fun a => w.ledger.account a && w.fam.beneficial d a), .policy)]

/-- `refuse_privacy_pool_reserves`, in genesis and later: no fee, refund or slash could leave such an
account. -/
def reserveGuards (e : Env) (id : String) (p : Nat) (s : State) : Guards :=
  [(id != feesId || (e.feeAccounts p).any (fun (sink, vault) =>
      [sink, vault].all (s.poolReserve · == some false)), .policy),
   (id != stakingId || (e.stakingCustody p).any (fun (_, escrow, sink) =>
      [escrow, sink].all (s.poolReserve · == some false)), .policy)]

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
  update (fun w => admission (permFor id) a w ++ (classGuards e a id p w.fam ++
      (stakingGuards e id p w ++ reserveGuards e id p w.fam)) ++
      [(e.admits (withCustom e id p w.fam), .policy)])
    (fun w => withCustom e id p w.fam)

theorem setCustom_ok (e a id p) (w w' : World State) : (setCustom e a id p).run w = .ok ((), w') ↔
    Admitted (permFor id) a w ∧ (∀ g ∈ classGuards e a id p w.fam ++
      (stakingGuards e id p w ++ reserveGuards e id p w.fam), g.1 = true) ∧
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
  · have := g.1.1.1.1.1.1; simp [r] at this
  · have := g.1.1.1.1.1.2.1; simp [r] at this

/-- Every strict policy can be decoded in the committed parameter table. -/
def PoliciesReadable (e : Env) (s : State) : Prop :=
  ∀ id ∈ policyIds, ∀ p, s.custom id = some p → e.policyOk id p = true

/-- A policy with a strict payload is stored as proposed, and only if its own parser accepts it.
This holds at every height, genesis included. -/
theorem setCustom_policy {e a id p} {w w' : World State} (policy : id ∈ policyIds)
    (h : (setCustom e a id p).run w = .ok ((), w')) :
    e.policyOk id p = true ∧ w'.fam.custom id = some p := by
  obtain ⟨_, g, _, rfl⟩ := (setCustom_ok ..).1 h
  have accepted := g (!policyIds.contains id || e.policyOk id p, .malformed) (by simp [classGuards])
  have ordinary : id ≠ settlementId := by rintro rfl; revert policy; decide
  exact ⟨by simpa [policy] using accepted, by simp [withCustom, stored, ordinary]⟩

/-- No custom update leaves an unreadable strict policy behind. -/
theorem setCustom_policies_readable {e a id p} {w w' : World State} (readable : PoliciesReadable e w.fam)
    (h : (setCustom e a id p).run w = .ok ((), w')) : PoliciesReadable e w'.fam := by
  intro other policy raw found
  by_cases same : other = id
  · subst same
    obtain ⟨accepted, written⟩ := setCustom_policy policy h
    rw [written] at found
    exact Option.some.inj found ▸ accepted
  · obtain ⟨_, _, _, rfl⟩ := (setCustom_ok ..).1 h
    exact readable other policy raw (by simpa [withCustom, put_ne same] using found)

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

/-- The SCCP seats of the founding voters come with the authenticated Global genesis input, and only
once. `typedOk` holds the comparison with the founding committee and the proofs of possession. -/
theorem setCustom_outbound_seats_once {e a p} {w w' : World State}
    (h : (setCustom e a outboundSeatsId p).run w = .ok ((), w')) :
    w.fam.height = 1 ∧ w.fam.authenticatedGlobalInput = true ∧
      w.fam.custom outboundSeatsId = none := by
  have g := ((setCustom_ok ..).1 h).2.1
  have slot := g (w.fam.height == 1 && w.fam.authenticatedGlobalInput &&
      (w.fam.custom outboundSeatsId).isNone, .policy) (by simp [classGuards])
  obtain ⟨auth, empty⟩ := Bool.and_eq_true_iff.mp slot
  obtain ⟨gen, source⟩ := Bool.and_eq_true_iff.mp auth
  exact ⟨by simpa using gen, source, by simpa using empty⟩

/-- Genesis installs the trigger registration list. Later only an installed list can be replaced, and the
new value is always readable. -/
theorem setCustom_registrars {e a p} {w w' : World State}
    (h : (setCustom e a registrarsId p).run w = .ok ((), w')) :
    (w.fam.height = 1 ∨ committedRegistrars e w.fam ≠ .absent) ∧
      ∃ l, committedRegistrars e w'.fam = .listed l ∧ e.registrars p = some l ∧ l.length ≤ 16 ∧ l.Nodup := by
  obtain ⟨_, g, _, rfl⟩ := (setCustom_ok ..).1 h
  have slot := g (registrarsId != registrarsId || w.fam.height == 1 || (w.fam.custom registrarsId).isSome, .policy)
    (by simp [classGuards])
  have payload := g (registrarsId != registrarsId || Registry.TriggerPolicy.read (e.registrars p) != .unreadable,
    .malformed) (by simp [classGuards])
  have written : committedRegistrars e (withCustom e registrarsId p w.fam) =
      Registry.TriggerPolicy.read (e.registrars p) := by
    simp [committedRegistrars, withCustom, stored, registrarsId, settlementId]
  constructor
  · simp only [bne_self_eq_false, Bool.false_or, Bool.or_eq_true, beq_iff_eq, Option.isSome_iff_exists] at slot
    rcases slot with first | ⟨old, found⟩
    · exact Or.inl first
    · exact Or.inr (by simpa [committedRegistrars, found] using Registry.TriggerPolicy.read_ne_absent _)
  · simp only [bne_self_eq_false, Bool.false_or, bne_iff_ne, ne_eq] at payload
    rw [written]
    cases hr : Registry.TriggerPolicy.read (e.registrars p) with
    | absent => exact absurd hr (Registry.TriggerPolicy.read_ne_absent _)
    | unreadable => exact absurd hr payload
    | listed l => exact ⟨l, rfl, Registry.TriggerPolicy.read_listed.1 hr⟩

/-- Every other custom parameter leaves the list as it was. -/
theorem setCustom_registrars_other {e a id p} {w w' : World State} (other : id ≠ registrarsId)
    (h : (setCustom e a id p).run w = .ok ((), w')) :
    committedRegistrars e w'.fam = committedRegistrars e w.fam := by
  obtain ⟨_, _, _, rfl⟩ := (setCustom_ok ..).1 h
  simp [committedRegistrars, withCustom, put_ne (fun q => other q.symm)]

/-- After initial genesis a stored staking policy names a registered escrow and slash sink, each with
an active enrollment of the staking asset. -/
theorem setCustom_staking_custody {e a p} {w w' : World State} (later : initialGenesis w.fam = false)
    (h : (setCustom e a stakingId p).run w = .ok ((), w')) :
    ∃ d escrow sink, e.stakingCustody p = some (d, escrow, sink) ∧
      ∀ x ∈ [escrow, sink], w.ledger.account x = true ∧ w.fam.beneficial d x = true := by
  have g := ((setCustom_ok ..).1 h).2.1
  have named := g _ (List.mem_append_right _ (List.mem_append_left _ (List.mem_singleton.2 rfl)))
  simp only [bne_self_eq_false, later, Bool.false_or, Option.any_eq_true] at named
  obtain ⟨⟨d, escrow, sink⟩, he, all⟩ := named
  refine ⟨d, escrow, sink, he, fun x hx => ?_⟩
  simpa using List.all_eq_true.1 all x hx

/-- No stored fee or staking policy names the reserve of a private pool, not even in genesis. -/
theorem setCustom_pool_reserves {e a id p} {w w' : World State}
    (h : (setCustom e a id p).run w = .ok ((), w')) :
    (id = feesId → ∃ sink vault, e.feeAccounts p = some (sink, vault) ∧
      w.fam.poolReserve sink = some false ∧ w.fam.poolReserve vault = some false) ∧
    (id = stakingId → ∃ d escrow sink, e.stakingCustody p = some (d, escrow, sink) ∧
      w.fam.poolReserve escrow = some false ∧ w.fam.poolReserve sink = some false) := by
  have g := ((setCustom_ok ..).1 h).2.1
  have named := fun q (m : q ∈ reserveGuards e id p w.fam) =>
    g q (List.mem_append_right _ (List.mem_append_right _ m))
  simp only [reserveGuards, List.forall_mem_cons, List.not_mem_nil, false_implies, implies_true,
    and_true] at named
  obtain ⟨fees, staking⟩ := named
  constructor
  · rintro rfl
    simp only [bne_self_eq_false, Bool.false_or, Option.any_eq_true] at fees
    obtain ⟨⟨sink, vault⟩, he, free⟩ := fees
    exact ⟨sink, vault, he, by simpa using free⟩
  · rintro rfl
    simp only [bne_self_eq_false, Bool.false_or, Option.any_eq_true] at staking
    obtain ⟨⟨d, escrow, sink⟩, he, free⟩ := staking
    exact ⟨d, escrow, sink, he, by simpa using free⟩

/-- Against a qualified service, the ballot, lifecycle and clock policies retain their
effective values and the fast-pause hold covers the entire qualified service time. -/
theorem setCustom_service {e a id p q} {w w' : World State}
    (active : protectedService e w.fam = some q) (relevant : id ∈ servicePolicies)
    (h : (setCustom e a id p).run w = .ok ((), w')) :
    q.bound ≠ 0 ∧ q.bound < u64Max ∧ q.bound ≤ q.hold ∧
    p = (w.fam.custom id).getD (q.defaultPolicy id) := by
  have g := ((setCustom_ok ..).1 h).2.1
  have keep := g (customContinuity e w.fam id p, .policy) (by simp [classGuards])
  simpa [customContinuity, active, relevant, SccpService.covered, and_assoc] using keep

/-- Publication checks the genesis header and the roster decoder. For this ID, `policyOk`
projects `decode_xmss_parameter_v1`, including canonical encoding, committee size and distinct
nonzero credentials. The signed genesis reader separately binds them to the validator order. -/
theorem setCustom_xmss_genesis {e a p} {w w' : World State}
    (h : (setCustom e a xmssId p).run w = .ok ((), w')) :
    w.fam.height = 1 ∧ e.policyOk xmssId p = true ∧ w'.fam.custom xmssId = some p := by
  obtain ⟨_, g, _, rfl⟩ := (setCustom_ok ..).1 h
  have q := g (w.fam.height == 1 && e.policyOk xmssId p, .policy) (by simp [classGuards])
  simp only [Bool.and_eq_true, beq_iff_eq] at q
  exact ⟨q.1, q.2, by simp [withCustom, stored, xmssId, settlementId]⟩

/-- Only the exact signed-genesis beacon policy can be installed. -/
theorem setCustom_pq_genesis {e a p} {w w' : World State}
    (h : (setCustom e a pqBeaconId p).run w = .ok ((), w')) :
    w.fam.height = 1 ∧ p = e.voting.pqV1 ∧ w'.fam.custom pqBeaconId = some p := by
  obtain ⟨_, g, _, rfl⟩ := (setCustom_ok ..).1 h
  have q := g (w.fam.height == 1 && p == e.voting.pqV1, .policy) (by simp [classGuards])
  simp only [Bool.and_eq_true, beq_iff_eq] at q
  exact ⟨q.1, q.2, by simp [withCustom, stored, pqBeaconId, settlementId]⟩

/-- A published order belongs to this NPoS network, matches its incumbent and reserves a future
election. Every previous order must have reached its activation boundary on the same network. -/
theorem setCustom_voting_order {e a p} {w w' : World State}
    (h : (setCustom e a votingId p).run w = .ok ((), w')) :
    w'.fam.custom votingId = some p ∧ w.fam.height ≠ 1 ∧
    ∃ plan, e.voting.decode p = some plan ∧ plan.valid = true ∧
    ∃ current, e.voting.ready w.fam.height = some current ∧ current.network = e.voting.network ∧
      current.npos = true ∧ current.network = plan.network ∧ current.incumbent = plan.source ∧
      current.index < plan.selectionEpoch ∧
      ∀ raw, w.fam.custom votingId = some raw → ∃ old, e.voting.decode raw = some old ∧
        old.valid = true ∧ old.network = plan.network ∧ old.selectionEpoch + 2 ≤ current.index := by
  obtain ⟨_, g, _, rfl⟩ := (setCustom_ok ..).1 h
  have q := g (votingPublication e.voting p w.fam, .policy) (by simp [classGuards])
  simp only [votingPublication, Bool.and_eq_true, bne_iff_ne, Option.any_eq_true, Option.all_eq_true,
    beq_iff_eq, decide_eq_true_eq, and_assoc] at q
  obtain ⟨height, plan, decoded, valid, current, ready, network, mode, same, source, future, previous⟩ := q
  refine ⟨by simp [withCustom, stored, votingId, settlementId], height, plan, decoded, valid,
    current, ready, network, mode, same, source, future, ?_⟩
  intro raw storedOld
  obtain ⟨old, readOld, validOld, sameOld, elapsed⟩ := previous raw storedOld
  have fits := (old.valid_iff.mp validOld).2.2.1
  exact ⟨old, readOld, validOld, sameOld, by simpa [satAdd, Nat.min_eq_right fits] using elapsed⟩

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
