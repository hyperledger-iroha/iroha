import Iroha.Core.Witness
import Iroha.Isi.Governance.SccpInit
import Iroha.Isi.Governance.SccpForgery
import Iroha.Isi.Governance.SccpLight
import Iroha.Isi.Governance.SccpPanel
import Iroha.Isi.Runtime.Foundation

/-! Success witnesses of the SCCP instructions that move no value: initialization, forged-mint
proofs, forgery evidence, light-client advances and equivocation reports, and the fast-pause panel. -/

namespace Iroha.Isi.Witness.SccpEvidence
open Iroha Iroha.Isi.Governance Iroha.Isi.Governance.Sccp

def emptyLedger : Ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => false⟩
def noAuthz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩
def alice : AccountId := ⟨5⟩

/-! ## Initialization and forged mints -/

def base : State Unit where
  height := 100
  now := 1000
  params := none
  degraded := 0
  routes := []
  inbound := fun _ => none
  outbound := fun _ => none
  byNonce := fun _ => none
  pendingIn := fun _ => 0
  pendingOut := fun _ => 0
  refunds := fun _ => 0
  refundShortfall := fun _ => none
  cutoff := fun _ => none
  finality := fun _ _ => ⟨50, 13, 100⟩
  pinned := fun _ => some ⟨50, 13, 100⟩
  sourceHead := fun _ _ => some ⟨51, 14, 101⟩
  checkpoint := fun _ _ _ => some ⟨50, 13, 100⟩
  exposure := fun _ _ => true
  transferLimit := fun _ => some 1000
  latestDeadline := fun _ => 0
  clock := 1000
  grace := 60
  unlock := fun _ => none
  released := fun _ => 0
  pendingFace := fun _ => 0
  client := fun _ => ⟨1, some false, 0⟩
  frozenAt := fun _ => 0
  recon := fun _ => none
  forgedMints := fun _ => false
  leaves := 0
  fastTaira := fun _ => false
  fastDestination := fun _ => false
  event := fun _ _ => none
  lc := 0
  learned := fun _ _ => 0
  feeSink := none
  selfClaim := false
  pol := ()

/-- Opaque selection symbols match `Runtime.Foundation.recipes`. Each expected route and
asset pair has a distinct fixture account in this network. -/
def origin : EscrowContext where
  network := 100
  selection := 0
  sccp := some 2
  combined := some 5
  testnets := some 10
  testnetsCombined := some 11
  testnetsPayments := some 12
  testnetsPolls := some 13
  testnetsTokens := some 14
  testnetsMldsa := some 15
  starts := fun chain => if chain = 1 ∨ chain = 6 then some 2 else none
  deriveAccount := fun root route asset =>
    ⟨root + (if route = "taira_eth_xor" ∧ asset = "xor" then 1
      else if route = "taira_bsc_xor" ∧ asset = "xor" then 2
      else if route = "taira_ton_xor" ∧ asset = "xor" then 4
      else if route = "taira_ton_testnet_xor" ∧ asset = "xor" then 6
      else if route = "taira_ton_testnet_kusd" ∧ asset = "kusd" then 7
      else if route = "taira_solana_testnet_xor" ∧ asset = "xor" then 8
      else if route = "taira_eth_sepolia_xor" ∧ asset = "xor" then 9
      else 0)⟩

/-- The smallest cap of exempt transactions with which every recipe can be founded. -/
def genesisWorld (c : EscrowContext) (cap : Nat := 9) : World (GState Unit) :=
  ⟨emptyLedger, noAuthz,
    ⟨base, true, some 4, fun _ => true, fun _ => cap, true, fun _ => true, none, none, [], c⟩⟩

def xorRoutes : List (Nat × AccountId) := [(1, ⟨101⟩), (2, ⟨102⟩), (4, ⟨104⟩), (6, ⟨106⟩)]
def kusdRoutes : List (Nat × AccountId) := xorRoutes ++ [(7, ⟨107⟩)]
def allRoutes : List (Nat × AccountId) := kusdRoutes ++ [(8, ⟨108⟩), (9, ⟨109⟩)]

/-- The baseline signed genesis installs exactly the four original XOR registrations. -/
theorem initialize_succeeds :
    (Initialize.exec ⟨true, 1, 100, 0⟩ 5).succeeds (genesisWorld origin) = true := by
  decide +kernel
witness "iroha.instruction.v1::sccp::InitializeSccpV1" := initialize_succeeds

private def initializeProg : Prog (GState Unit) Unit := Initialize.exec ⟨true, 1, 100, 0⟩ 5

/-- Compare the actual account event sequence and route table with the expected inventory. -/
def initializes (c : EscrowContext) (nets : List (Nat × AccountId)) : Bool :=
  let w := genesisWorld c
  match initializeProg.run w with
  | .error _ => false
  | .ok (_, w') =>
    decide (initializeProg.trace w = nets.map fun n => LedgerEvent.account n.2 true) &&
    w'.fam.base.routes.length == nets.length &&
    nets.all fun n => (w'.fam.base.routes.get n.1).any fun r =>
      r.escrow == n.2 && r.stranded == 0 && r.revs.isEmpty

/-- Exactly the release recipes containing an SCCP risk implementation (symbol 2, or 12 beside
Ironwood) add KUSD, and exactly those containing the Solana and Sepolia verifiers (symbols 10 and
11, or 13 and 14) also add their routes. -/
theorem release_inventory :
    ∀ r ∈ Iroha.Isi.Runtime.Foundation.recipes,
      Initialize.founded { origin with selection := r.identity } =
        some (if (r.impls.contains 10 && r.impls.contains 11)
            || (r.impls.contains 13 && r.impls.contains 14) then .testnets
          else if r.impls.contains 2 || r.impls.contains 12 then .kusd else .baseline) := by
  decide

/-- Every SCCP selection includes KUSD, and those with the later testnets their routes. The first
match skips the later lookups. -/
theorem sccp_foundations_initialize :
    initializes { origin with selection := 2 } kusdRoutes = true ∧
    initializes { origin with selection := 5 } kusdRoutes = true ∧
    initializes { origin with selection := 10 } allRoutes = true ∧
    initializes { origin with selection := 11 } allRoutes = true ∧
    initializes { origin with selection := 12 } allRoutes = true ∧
    initializes { origin with selection := 13 } allRoutes = true ∧
    initializes { origin with selection := 14 } allRoutes = true ∧
    initializes { origin with selection := 15 } allRoutes = true ∧
    initializes { origin with selection := 2, combined := none } kusdRoutes = true ∧
    initializes { origin with selection := 10, testnetsCombined := none } allRoutes = true := by
  decide +kernel

/-- Only the recipes with both later testnets start Ethereum mainnet and TON testnet under their
second profile version. The selection of the smaller SCCP recipes names it as well. Recipe 15 also
names later versions of the testnets and records none of them. -/
theorem founding_versions :
    let versions := fun selection =>
      match initializeProg.run (genesisWorld { origin with selection }) with
      | .error _ => none
      | .ok (_, w') => some w'.fam.profiles
    [0, 2, 5].map versions = [some [], some [], some []] ∧
    [10, 11, 12, 13, 14, 15].map versions = List.replicate 6 (some [(1, 2), (6, 2)]) := by
  decide +kernel

/-- The cap must exceed six transactions and one more for each later chain that the recipe serves:
seven for the smaller recipes, nine for those with both later testnets. -/
theorem exempt_cap_bounds :
    let founds := fun cap selection => initializeProg.succeeds (genesisWorld { origin with selection } cap)
    [0, 2, 5, 10, 11, 12, 13, 14, 15].map (founds 6) = List.replicate 9 false ∧
    [0, 2, 5, 10, 11, 12, 13, 14, 15].map (founds 7) =
      List.replicate 3 true ++ List.replicate 6 false ∧
    [0, 2, 5, 10, 11, 12, 13, 14, 15].map (founds 8) =
      List.replicate 3 true ++ List.replicate 6 false ∧
    [0, 2, 5, 10, 11, 12, 13, 14, 15].map (founds 9) = List.replicate 9 true := by decide +kernel

/-- A missing required lookup cannot silently supply the baseline. -/
theorem unresolved_catalog_refused :
    initializeProg.succeeds (genesisWorld { origin with sccp := none }) = false ∧
    initializeProg.succeeds (genesisWorld { origin with selection := 5, sccp := none }) = false ∧
    initializeProg.succeeds (genesisWorld { origin with combined := none }) = false ∧
    initializeProg.succeeds (genesisWorld { origin with testnets := none }) = false ∧
    initializeProg.succeeds (genesisWorld { origin with testnetsCombined := none }) = false ∧
    initializeProg.succeeds (genesisWorld { origin with testnetsPayments := none }) = false ∧
    initializeProg.succeeds (genesisWorld { origin with testnetsPolls := none }) = false ∧
    initializeProg.succeeds (genesisWorld { origin with testnetsTokens := none }) = false ∧
    initializeProg.succeeds (genesisWorld { origin with testnetsMldsa := none }) = false := by
  decide +kernel

/-- Both staking recipes and AXT receipts use the baseline inventory. Partial, reordered
and foreign-root registrations differ from the inventory installed by the instruction. -/
theorem exact_inventory :
    initializes origin xorRoutes = true ∧
    initializes { origin with selection := 8 } xorRoutes = true ∧
    initializes { origin with selection := 8 } allRoutes = false ∧
    initializes { origin with selection := 7 } xorRoutes = true ∧
    initializes { origin with selection := 6 } xorRoutes = true ∧
    initializes { origin with selection := 6 } allRoutes = false ∧
    initializes origin allRoutes = false ∧
    initializes origin [] = false ∧
    initializes origin [(1, ⟨101⟩)] = false ∧
    initializes origin xorRoutes.reverse = false ∧
    initializes { origin with selection := 2 } xorRoutes = false ∧
    initializes { origin with selection := 2 } allRoutes = false ∧
    initializes { origin with selection := 10 } kusdRoutes = false ∧
    initializes { origin with selection := 10 } (kusdRoutes ++ [(8, ⟨108⟩)]) = false ∧
    initializes { origin with network := 200 } xorRoutes = false := by decide +kernel

/-- Even the selected inventory cannot overwrite a registered route or account. -/
theorem occupied_registration_refused :
    let w := genesisWorld origin
    initializeProg.succeeds { w with ledger.account := fun a => decide (a = ⟨106⟩) } = false ∧
    initializeProg.succeeds { w with fam.base.routes := [(6, ⟨⟨106⟩, 0, []⟩)] } = false := by
  decide +kernel

/-- An occupied KUSD escrow conflicts with every SCCP foundation, and an occupied Solana or Sepolia
escrow only with the three that have their routes. None touches the four original registrations. -/
theorem signed_inventory :
    let founds := fun selection escrow => initializeProg.succeeds
      { genesisWorld { origin with selection } with
        ledger := { emptyLedger with account := fun a => a == escrow } }
    [0, 2, 5, 10, 11, 12].map (founds · ⟨107⟩) = [true, false, false, false, false, false] ∧
    [0, 2, 5, 10, 11, 12].map (founds · ⟨108⟩) = [true, true, true, false, false, false] ∧
    [0, 2, 5, 10, 11, 12].map (founds · ⟨109⟩) = [true, true, true, false, false, false] := by decide +kernel

/-- Revision 0 is quarantined. Local time has passed the earliest closure at 2000,
but the rate is still open and proof 6 is exactly at the finalized source cut. -/
def quarantined : State Unit :=
  { base with
    now := 2001
    cutoff := fun _ => some 50
    params := some ⟨true, 1, 100, 0⟩
    routes := [(1, ⟨⟨100⟩, 0, [(0, ⟨.bidirectional, 20, 1000, 0, false, false, true, false, 9⟩)]⟩)]
    recon := fun k => if k = (1, 0) then some ⟨2000, 0, none, 0⟩ else none
    event := fun n p => if n = 1 ∧ p = 6 then some (.finalized 9 78 3 (some 5)) else none }

/-- Message 78 (nonce 3, amount 5) was never recorded, yet a verified finalization of the
quarantined deployment names it. -/
theorem forgedMint_succeeds :
    (ProveForgedMint.exec (some ⟨78, 3, 5, true⟩) 1 0 6).succeeds
      ⟨emptyLedger, noAuthz, quarantined⟩ = true := by decide +kernel
witness "iroha.instruction.v1::sccp::ProveSccpForgedMintV1" := forgedMint_succeeds

example : (ProveForgedMint.exec (some ⟨78, 3, 5, true⟩) 1 0 6).succeeds
    ⟨emptyLedger, noAuthz, { quarantined with cutoff := fun _ => some 49 }⟩ = false := by
  decide +kernel

/-! ## Forgery evidence -/

/-- Generation 1 is liable with members `(lane 0, validator 1)` and `(lane 0, validator 2)`. -/
def forgeryState : Forgery.State where
  height := 100
  params := true
  direct := some 5
  parent := true
  current := 1
  generations := fun g => if g = 1 then some ⟨10, none, 7, [some (0, 1), some (0, 2)], true, true⟩ else none
  offences := fun _ => none
  maximum := none
  evidence := fun _ => none
  anchor := fun h => if h = 50 then some (99, 12) else none

def forgeryCrypto : Forgery.Crypto := ⟨fun _ _ => true, fun e _ => 1000 + e.tag⟩

/-- A certificate for height 50 signed by both members carries block 11, but the anchored block of
height 50 is 99: the committee signed a conflicting block. -/
theorem forgery_succeeds :
    (Forgery.exec forgeryCrypto alice ⟨5, true, 1, 7, 50, 11, 12, [0, 1]⟩).succeeds
      ⟨emptyLedger, noAuthz, forgeryState⟩ = true := by decide +kernel
witness "iroha.instruction.v1::sccp::SubmitSccpForgeryEvidenceV1" := forgery_succeeds

/-! ## Light clients -/

def lightState : Light.State where
  now := 1000
  clients := fun n => if n = 1 then some ⟨10, 1, 5, 8, none, 0⟩ else none
  sets := fun _ => none
  checkpoints := fun _ => none
  pinned := fun _ => false
  strides := fun _ => none
  work := 0
  workLimit := 100
  profiles := true

def verifier : Light.Verifier :=
  ⟨fun _ => some 3, fun _ _ => some 2, fun _ _ _ => some ⟨[(2, 22)], [], [(11, 111)], some (11, 2)⟩,
   fun _ _ _ _ => some 99, fun p h s _ => p + h + s⟩

/-- Anybody advances client 1 to head 11 with a verified frame. -/
theorem advance_succeeds :
    (Light.Advance.exec verifier alice 1 7 none).succeeds ⟨emptyLedger, noAuthz, lightState⟩ = true := by
  decide +kernel
witness "iroha.instruction.v1::sccp::AdvanceSccpLightClientV1" := advance_succeeds

example : (Light.Advance.exec verifier alice 1 7 none).succeeds
    ⟨emptyLedger, noAuthz, { lightState with
      pinned := fun k => k == (1, 11)
      checkpoints := fun _ => some 112 }⟩ = false := by decide +kernel

/-- Anybody freezes client 1 with a verified conflicting pair. -/
theorem equivocation_succeeds :
    (Light.ReportEquivocation.exec verifier alice 1 7 8).succeeds ⟨emptyLedger, noAuthz, lightState⟩ = true := by
  decide +kernel
witness "iroha.instruction.v1::sccp::ReportSccpLightClientEquivocationV1" := equivocation_succeeds

/-! ## Fast-pause panel -/

def drawn : List AccountId := (List.range 10).map (fun i => ⟨21 + i⟩)

def panelLedger : Ledger := { emptyLedger with account := drawn.contains }

/-- Ten drawn members, all seats held (acceptance open until 500), five seats per role. -/
def panelState : Panel.State where
  height := 100
  now := 400
  chain := 9
  params := some ⟨5, 100, 10⟩
  panel := some ⟨1, 300, 500, drawn, [], 7, 8⟩
  rounds := fun _ => none
  armed := some (.accept 1)
  live := fun _ => true
  head := fun _ => 4
  suspendedUntil := fun _ => none
  pauseUntil := fun _ => none
  minimumBond := 100
  citizen := fun a => some ⟨a, 100⟩
  slash := fun _ => .absent
  suspension := fun _ => .absent
  observed := true

theorem acceptSeat_succeeds :
    (Panel.Accept.exec ⟨21⟩ 1).succeeds ⟨panelLedger, noAuthz, panelState⟩ = true := by decide +kernel
witness "iroha.instruction.v1::sccp::AcceptSccpPausePanelSeatV1" := acceptSeat_succeeds

def armedPanel : Panel.State := { panelState with armed := some (.endorse 1 7 4 5 9) }

/-- A primary member with exactly the required bond endorses at governance head 4. -/
theorem endorse_succeeds :
    (Panel.Endorse.exec ⟨21⟩ ⟨1, 7, 4, 5, 9⟩).succeeds
      ⟨panelLedger, noAuthz, armedPanel⟩ = true := by
  decide +kernel
witness "iroha.instruction.v1::sccp::EndorseSccpFastPauseV1" := endorse_succeeds

private def endorses (s : Panel.State) (l : Ledger := panelLedger) : Bool :=
  (Panel.Endorse.exec ⟨21⟩ ⟨1, 7, 4, 5, 9⟩).succeeds ⟨l, noAuthz, s⟩

theorem endorsement_checks_current_observation :
    endorses armedPanel emptyLedger = false ∧
    endorses { armedPanel with citizen := fun _ => none } = false ∧
    endorses { armedPanel with citizen := fun _ => some ⟨⟨22⟩, 100⟩ } = false ∧
    endorses { armedPanel with citizen := fun a => some ⟨a, 99⟩ } = false ∧
    endorses { armedPanel with now := 299 } = false ∧
    endorses { armedPanel with observed := false } = false := by decide +kernel

theorem endorsement_checks_exclusive_deadlines :
    endorses { armedPanel with slash := fun _ => .malformed } = false ∧
    endorses { armedPanel with suspension := fun _ => .imposed 0 } = false ∧
    endorses { armedPanel with slash := fun _ => .imposed 401 } = false ∧
    endorses { armedPanel with suspension := fun _ => .imposed 401 } = false ∧
    endorses { armedPanel with slash := fun _ => .imposed 400,
                               suspension := fun _ => .imposed 400 } = true := by decide +kernel

/-- Once acceptance closes, the second accepted reserve takes the vacancy when the first
reserve is suspended. The suspended reserve cannot displace a second member. -/
theorem replacement_skips_suspended_reserve :
    let q : Panel.Standing := ⟨1, 300, 500, drawn ++ [⟨31⟩, ⟨32⟩], [⟨31⟩, ⟨32⟩], 7, 8⟩
    let s := { armedPanel with
      now := 500
      panel := some q
      suspension := fun a => if a = ⟨31⟩ then .imposed 501 else .absent }
    let l := { panelLedger with account := q.drawn.contains }
    Panel.owners ⟨l, noAuthz, s⟩ q 5 = [11, 1, 2, 3, 4, 5, 6, 7, 8, 9] := by decide +kernel

end Iroha.Isi.Witness.SccpEvidence
