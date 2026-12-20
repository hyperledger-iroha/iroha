import Iroha.Isi.Privacy.WalletRedemption
import Iroha.Isi.Privacy.WalletLoadTypes
import Iroha.Isi.Privacy.SpartanUnload

/-! Ordinary KAGEMUSHA Load on the native transaction frame. The exact wallet and issuance
rows and the system event are published after the complete numeric movement batch. Hashing,
bounded canonical encoding/decoding and signing are parameterized by their actual inputs. -/
namespace Iroha.Isi.Privacy.Wallet.Load

structure Material extends Spartan.Crypto where
  /-- Native catalog lookup for the selected indexed redemption producer. -/
  indexedProducer : Nat → Bool
  quotes : QuoteMaterial
  decodeQuote : List UInt8 → Option ChargeQuote
  decodeHandshake : List UInt8 → Option Handshake
  rowsFrame : Nat → Nat → Nat → Record → Issuance → Option (List UInt8)
  eventDigest : Receipt → Option Nat

structure State extends toSpartan : Spartan.State where
  bound : Option Binding
  signedHash : Option Nat
  directIndex : Option Nat
  callbackDepth : Nat
  committedHashes : Nat
  genesis : Option Genesis
  /-- Exact committed custom parameter's Norito JSON payload. -/
  handshake : Option (List UInt8)
  issuances : Nat × Nat × Nat → Cell Issuance
  events : List Nat

def project (w : World State) : World Wallet.State := ⟨w.ledger,w.authz,w.fam.toSpartan.toState⟩

def direct (s : State) (a : AccountId) (i : Wire) : Bool :=
  s.bound.any fun b => s.callbackDepth == 0 && a == b.authority && s.signedHash == some b.signedHash &&
    s.tx == some b.entryHash && s.numeric.callHash == some b.entryHash &&
    s.entrypoint.map UInt64.toNat == some b.entryIndex &&
    s.directIndex.any (fun idx => b.instructions idx == some i)

def global (c : Material) (s : State) : Bool :=
  match s.genesis with
  | some g => g.global && g.header == s.headerHash && s.committedHashes == 0 &&
    s.tx == some g.entryHash && s.entrypoint.map UInt64.toNat == some g.entryIndex
  | none => !(s.numeric.maintenance.height == 1 && s.committedHashes == 0) &&
    (s.handshake.bind c.decodeHandshake).any Handshake.globalValid

def dispatched (s : State) (scheme : Nat) : Bool :=
  !(Spartan.owner s.selected .wallet).any s.selected.spartanModule ||
    (s.programs scheme).isNone || Spartan.redemption s.selected

def quoteData (c : Material) (s : State) (reg : Registration) (cmd : Command) :
    Option (Nat × Nat) := do
  match cmd.charge with
  | none => some (0,0)
  | some (q,a) =>
    let cert ← (s.certificates (cmd.scheme,q.signer)).join
    guard (q.signer != 0 && cert.valid c.toHashes && cert.scheme == cmd.scheme &&
      c.certificate cert == q.signer && q.verified c.toHashes c.quotes reg.scheme cert &&
      q.terms true cmd.wallet cmd.ordinal cmd.amount q.online &&
      q.asset == cmd.asset && c.accountDigest a == some q.beneficiary && decide (cmd.amount+q.online < 2^128))
    return (q.online,c.quotes.digest q)

structure Plan where
  issuance : Issuance
  record : Record
  event : Nat
  binding : List UInt8
  reserve : AssetKey
  legs : List Spartan.Movement.Leg

def destinations (reg : Registration) (cmd : Command) : List (AccountId × Nat) :=
  (reg.reserve,cmd.amount) :: cmd.charge.toList.map (fun (quote,a) => (a,quote.online))

def plan (c : Material) (w : World State) (a : AccountId) (cmd : Command) :
    Except Err (Option Plan) := do
  let s := w.fam
  let h := s.numeric.maintenance.height
  let tx ← Iroha.Isi.Asset.lookup s.tx .policy
  Iroha.Isi.Asset.check (cmd.request != 0 && cmd.amount != 0 && decide (2 ≤ h))
  let j := (cmd.scheme,cmd.wallet)
  let record ← Iroha.Isi.Asset.lookup (s.wallets j).join
  Iroha.Isi.Asset.check (validRecord j.1 j.2 record && record.asset == cmd.asset)
  let reg ← Iroha.Isi.Asset.lookup (registration c.toHashes (project w) cmd.scheme record.asset)
  if let some cell := s.issuances (cmd.scheme,cmd.wallet,cmd.request) then
    let old ← Iroha.Isi.Asset.lookup cell .malformed
    Iroha.Isi.Asset.check (old.valid c.toHashes c.quotes c.accountDigest cmd.scheme cmd.wallet cmd.request)
    Iroha.Isi.Asset.check (old.command == cmd && old.payer == a && old.body.transaction == tx && old.body.height == h)
    return none
  Iroha.Isi.Asset.check (record.phase == .active && record.nextLoad == cmd.ordinal && a != reg.reserve)
  Iroha.Isi.Asset.check (cmd.ordinal+1 < 2^128) .arithmetic
  let (online,quote) ← Iroha.Isi.Asset.lookup (quoteData c s reg cmd)
  let payer ← Iroha.Isi.Asset.lookup (c.accountDigest a) .malformed
  let r := Receipt.mk 1 cmd.scheme cmd.asset cmd.wallet cmd.ordinal cmd.amount online quote tx h cmd.request payer
  Iroha.Isi.Asset.check (r.valid c.toHashes)
  let issuance := Issuance.mk cmd a r
  let next := {record with nextLoad := record.nextLoad+1}
  Iroha.Isi.Asset.check (c.encodeWallet cmd.scheme cmd.wallet next && validRecord cmd.scheme cmd.wallet next)
  Iroha.Isi.Asset.check (issuance.valid c.toHashes c.quotes c.accountDigest cmd.scheme cmd.wallet cmd.request)
  let rows ← Iroha.Isi.Asset.lookup (c.rowsFrame cmd.scheme cmd.wallet cmd.request next issuance) .malformed
  let event ← Iroha.Isi.Asset.lookup (c.eventDigest r) .malformed
  let k := Spartan.reserveKey reg
  Spartan.Movement.reserve s.numeric.custody k
  let legs ← (destinations reg cmd).mapM fun (t,qty) => do
    let q := qty * 10^(maxScale-reg.asset.scale)
    Iroha.Isi.Asset.check (qty != 0 && representable q) .arithmetic
    return (({k with account := a},{k with account := t},q) : Spartan.Movement.Leg)
  let binding ← Iroha.Isi.Asset.lookup (c.movementBinding cmd.scheme cmd.asset tx rows) .malformed
  return some ⟨issuance,next,event,binding,k,legs⟩

def numericLens : Lens State Iroha.Isi.Asset.Numeric.State where
  get := fun s => s.numeric
  put s n := {s with numeric := n}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def publish (s : State) (p : Plan) : State :=
  let cmd := p.issuance.command
  {s with
    wallets := putRow s.wallets (cmd.scheme,cmd.wallet) (some (some p.record))
    issuances := putRow s.issuances (cmd.scheme,cmd.wallet,cmd.request) (some (some p.issuance))
    events := s.events ++ [p.event]}

def transfer (c : Material) (s : State) (a : AccountId) (p : Plan) :=
  Spartan.Movement.exec (fun f ls => c.movementHash s.headerHash f s.entrypoint p.binding a ls)
    p.binding a p.reserve false p.legs

def applyPlan (c : Material) (a : AccountId) : Option Plan → Prog State Unit
  | none => pure ()
  | some p => do
    let s := (← view).fam
    (transfer c s a p).lift numericLens
    let after := (← view).fam
    setFam (publish after p)

def Applied (c : Material) (a : AccountId) (w v : World State) : Option Plan → Prop
  | none => v = w
  | some p => ∃ n, (transfer c w.fam a p).run ⟨w.ledger,w.authz,w.fam.numeric⟩ = .ok ((),n) ∧
    v = ⟨n.ledger,n.authz,publish {w.fam with numeric := n.fam} p⟩

theorem applyPlan_ok {c a w v p} : (applyPlan c a p).run w = .ok ((),v) ↔ Applied c a w v p := by
  cases p with
  | none => simp [applyPlan,Applied,eq_comm]
  | some p =>
    simp [applyPlan,Applied,Prog.run_lift,numericLens]
    cases h : (transfer c w.fam a p).run ⟨w.ledger,w.authz,w.fam.numeric⟩ with
    | error e => simp
    | ok t => obtain ⟨⟨⟩,n⟩ := t; simp [eq_comm]

/-- A retained receipt returns without a fresh issuance. A new indexed Load
requires the entire wallet completion path under the same committed selection. -/
def stageAllowed (c : Material) (s : State) (p : Option Plan) : Bool :=
  p.isNone || !(Spartan.owner s.selected .wallet).any c.indexedProducer ||
    Spartan.canAdmitWithCompletion s.selected .wallet

def exec (c : Material) (a : AccountId) (i : Wire) : Prog State Unit := do
  let w ← view
  require (dispatched w.fam i.scheme && i.scheme != 0) .policy
  require (direct w.fam a i) .unauthorized
  require (global c w.fam && w.fam.tx.isSome) .policy
  let cmd ← expect (decoded c.decodeQuote i) .malformed
  let p ← Iroha.Isi.Asset.readResult (plan c w a cmd)
  require (stageAllowed c w.fam p) .policy
  applyPlan c a p

theorem ok_iff (c : Material) (a : AccountId) (i : Wire) (w v : World State) :
    (exec c a i).run w = .ok ((),v) ↔
    dispatched w.fam i.scheme = true ∧ (i.scheme != 0) = true ∧ direct w.fam a i = true ∧
    global c w.fam = true ∧ w.fam.tx.isSome = true ∧ ∃ cmd, decoded c.decodeQuote i = some cmd ∧
      ∃ p, plan c w a cmd = .ok p ∧ stageAllowed c w.fam p = true ∧ Applied c a w v p := by
  isi_ok [exec,Iroha.Isi.Asset.readResult_ok,applyPlan_ok]

theorem applyPlan_effects (c a p) : (applyPlan c a p).Within Effects.transfers := by
  cases p with
  | none => exact Prog.Within.pure _
  | some p =>
    unfold applyPlan
    effects [fun (w : World State) => Prog.Within.lift numericLens
      (Spartan.Movement.within (fun f ls => c.movementHash w.fam.headerHash f w.fam.entrypoint p.binding a ls)
        p.binding a p.reserve false p.legs)]

theorem effects_exec (c a i) : (exec c a i).Within Effects.transfers := by
  unfold exec
  effects [Iroha.Isi.Asset.readResult_within,applyPlan_effects]

theorem authority {c a i w v} (h : (exec c a i).run w = .ok ((),v)) :
    ∃ b, w.fam.bound = some b ∧ a = b.authority ∧ direct w.fam a i = true := by
  have hd := ((ok_iff ..).1 h).2.2.1
  cases hb : w.fam.bound with
  | none => simp [direct,hb] at hd
  | some b =>
    refine ⟨b,rfl,?_,hd⟩
    simp [direct,hb,Bool.and_assoc] at hd
    exact hd.2.1

theorem conservation (h : (exec c a i).run w = .ok ((),v)) (hn : ks.Nodup)
    (hk : ∀ y ∈ touchedKeys ((exec c a i).trace w), y ∈ ks) (hb : w.ledger.Backed ks)
    (d : AssetDefId) : v.ledger.total d ks = w.ledger.total d ks :=
  (effects_exec ..).total_eq rfl rfl rfl h hn hk hb d

theorem supply (h : (exec c a i).run w = .ok ((),v)) : v.ledger.supply = w.ledger.supply :=
  (effects_exec ..).supply_eq rfl rfl rfl h

theorem retry_is_identity (h : (exec c a i).run w = .ok ((),v))
    (dec : decoded c.decodeQuote i = some cmd)
    (old : w.fam.issuances (cmd.scheme,cmd.wallet,cmd.request) = some cell) : v = w := by
  obtain ⟨_,_,_,_,_,cmd',hc,p,hp,_,ha⟩ := (ok_iff ..).1 h
  rw [dec] at hc
  cases hc
  simp only [plan,old,Bind.bind,Except.bind] at hp
  repeat first | split at hp | contradiction
  cases hp
  exact ha

/-- The indexed producer publishes the movement and accounting atomically.
A successful attempt identifies its precise plan. The additional stage may
refuse, and every accepted stage preserves principal and the root count. -/
theorem indexed_principal (h : (exec c a i).run w = .ok ((),v)) :
    ∃ cmd, decoded c.decodeQuote i = some cmd ∧ ∃ p, plan c w a cmd = .ok p ∧
      stageAllowed c w.fam p = true ∧ Applied c a w v p ∧
      Redemption.Conserves true (p.map fun row => row.issuance.body.amount) := by
  obtain ⟨_,_,_,_,_,cmd,hc,p,hp,allowed,applied⟩ := (ok_iff ..).1 h
  exact ⟨cmd,hc,p,hp,allowed,applied,Redemption.conserves _ _⟩

isi "iroha.kagemusha.wallet.ledger.v1" / "IssueLoad" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::pub(crate) fn execute_with_verifier(",
    "crates/iroha_core/src/state/kagemusha_load_entrypoint.rs::pub(crate) fn require_direct_kagemusha_load(",
    "crates/iroha_core/src/executor/root_scope.rs::pub fn execution_root_scope(",
    "crates/iroha_core/src/sumeragi/lanes/routing.rs::pub(crate) fn read_committed_root_scope(",
    "crates/iroha_core/src/kagemusha_wallet_v1/redemption.rs::fn selected(",
    "crates/iroha_core/src/kagemusha_wallet_v1/redemption.rs::fn require_completion(",
    "crates/iroha_core/src/runtime/obligations.rs::pub(crate) fn can_admit_with_completion(",
    "crates/iroha_core/src/runtime/obligations.rs::fn check_closure(",
    "crates/iroha_core/src/kagemusha_wallet_v1/redemption.rs::fn change(",
    "crates/iroha_core/src/kagemusha_wallet_v1/redemption.rs::pub(super) fn stage(",
    "crates/iroha_core/src/kagemusha_wallet_v1/redemption.rs::pub(super) fn validate_index_row(",
    "crates/iroha_core/src/kagemusha_wallet_v1/ledger.rs::pub fn issue_load(",
    "crates/iroha_core/src/kagemusha_wallet_v1/storage.rs::pub fn validate_row(",
    "crates/iroha_core/src/kagemusha_wallet_v1/wsv.rs::fn apply(&mut self, batch: Batch)",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_verified_kagemusha_movements("]
  model := exec
  characterization := [ok_iff]
  effects := [effects_exec]
  authority := [authority]
  conservation := [indexed_principal,conservation,supply]
  invariant := [retry_is_identity]

end Iroha.Isi.Privacy.Wallet.Load
