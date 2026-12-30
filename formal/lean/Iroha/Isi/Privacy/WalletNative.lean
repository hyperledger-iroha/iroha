import Iroha.Isi.Privacy.WalletPackage
import Iroha.Isi.Privacy.WalletPackTypes
import Iroha.Isi.Privacy.WalletLoadTypes

/-! The source verifier reads an immutable pack from the same overlay as the instruction,
checks the artifact manifest and inventory, then enforces the frozen proof length for the
selected step and (when present) lineage key. The successor dispatch is a separate handler
entry context and blocks original Activate and Unload when Spartan originals already exist. -/
namespace Iroha.Isi.Privacy.Wallet.Native

structure State where
  base : Spartan.State
  pack : Nat → Option (List UInt8)
  feePayouts : Nat × Nat → Wallet.Cell Spartan.Payout

structure Environment extends toNative : Crypto where
  /-- Codec projections share the same scheme, key, hash and signature interpretation. -/
  packCodec : Packs.Codec
  quote : QuoteMaterial
  creditId : Request → Nat
  paymentId : Nat → Nat → Nat → Nat → Nat
  feeFrame : Nat → Spartan.Payout → Option (List UInt8)
  feeBinding : Nat → Nat → Nat → List UInt8 → Option (List UInt8)

def baseWorld (w : World State) : World Spartan.State := ⟨w.ledger,w.authz,w.fam.base⟩

def walletWorld (w : World State) : World Wallet.State := Spartan.project (baseWorld w)

def baseLens : Lens State Spartan.State where
  get := State.base
  put s x := {s with base := x}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def header (successor excludes : Bool) (scheme : Nat) (bytes : List UInt8) (s : State) : WorldChecks.Checks :=
  [(!(successor && excludes && (s.base.programs scheme).isSome),.alreadyExists),
   (scheme != 0,.malformed), (s.base.tx.isSome,.policy), (decide (bytes.length ≤ 16384),.malformed)]

def selector (p : Package) : Packs.Selector :=
  match p.statement.effect with
  | .bootstrap _ _ => (1,0)
  | .send _ => (3,p.statement.controls)
  | .unload _ => (6,0)
  | .retiring => (8,0)
  | .other => (0,0)

def mounted (c : Environment) (w : World State) (scheme : Nat) :
    Option (List UInt8 × Scheme × Packs.Allowlist) := do
  let bytes ← w.fam.pack scheme
  let i ← Packs.decodeRow c.packCodec scheme bytes
  let (s,l) ← Packs.mountedInventory c.packCodec scheme i
  return (i.original,s,l)

def nativeChecks (c : Environment) (w : World State) (scheme : Nat) (r : Registration)
    (p : Package) (d : Credential) : WorldChecks.Checks :=
  let m := mounted c w scheme
  [(c.scheme r.scheme == scheme && d.scheme == scheme,.policy), (m.isSome,.verification)] ++
  m.toList.flatMap fun (original,s,l) =>
    [(s == r.scheme,.policy), (p.forCredential c.toNative d,.verification),
     (p.statement.scheme == c.scheme s && p.statement.relation == s.relation,.policy),
     ((l.steps.lookup (selector p)).any (fun e => e.proofBytes == p.sigma.length),.verification),
     (p.omega.all (fun x => x.proof.length == l.lineage.proofBytes),.verification),
     (c.verifyProofs original s p,.verification)]

structure Lifecycle where
  version : Nat
  credential : Credential
  certificates : List Certificate
  control : Control
  package : Package
  asset : Option Asset

def Lifecycle.valid (x : Lifecycle) (c : Environment) (activate : Bool) : Bool :=
  let p := x.package
  let d := x.credential
  x.version == 1 && d.valid c.toHashes && exactCerts c.toNative d x.certificates none &&
  (if activate then
    x.asset.any (fun t => t.valid && c.asset t == d.asset) && x.control.closeOrdinal.isNone &&
    (match p.statement.effect with | .bootstrap _ _ => true | _ => false)
  else x.asset.isNone && x.control.closeOrdinal == some p.statement.nextLoad &&
    p.statement.effect.consumes && p.statement.retiring) &&
  p.forCredential c.toNative d && c.packageDigest p == x.control.package && x.control.valid c.toNative d

def existingWallet (s : State) (x : Lifecycle) := s.base.wallets (x.credential.scheme,x.credential.wallet)

def afterWallet (s : State) (c : Environment) (x : Lifecycle) (activate : Bool) : Option Record :=
  if activate then
    if (existingWallet s x).isNone then some ⟨x.credential.asset,.active,c.packageDigest x.package,0⟩ else none
  else (existingWallet s x).join.bind (fun r => if r.phase == .closed then none else some {r with phase := .closed})

def recordChecks (s : State) (c : Environment) (x : Lifecycle) (activate : Bool) : WorldChecks.Checks :=
  let d := x.credential
  (match existingWallet s x with
   | none => if activate then [] else [(false,.policy)]
   | some none => [(false,.malformed)]
   | some (some r) =>
     [(validRecord d.scheme d.wallet r,.malformed), (r.asset == d.asset,.policy)] ++
     (if activate then [(r.activation == c.packageDigest x.package,.alreadyExists)] else []) ++
     [(r.phase != .abandoned,.policy)] ++
     (if activate then [] else [(r.nextLoad == x.package.statement.nextLoad,.policy)])) ++
  (afterWallet s c x activate).toList.flatMap (fun r =>
    [(c.encodeWallet d.scheme d.wallet r,Err.malformed), (validRecord d.scheme d.wallet r,Err.malformed)])

def lifecycleChecks (c : Environment) (successor activate : Bool) (scheme : Nat) (b : List UInt8)
    (dec : List UInt8 → Option Lifecycle) (w : World State) : WorldChecks.Checks :=
  let raw := dec b
  header successor activate scheme b w.fam ++ [(raw.isSome,.malformed)] ++ raw.toList.flatMap fun x =>
    let d := x.credential
    let r := registration c.toHashes (walletWorld w) scheme d.asset
    [(x.version == 1 && d.version == 1 && x.control.version == 1 && x.package.versions &&
      x.certificates.all (·.version == 1) && x.asset.all (·.version == 1),Err.malformed),
     (d.scheme == scheme,Err.policy), (x.valid c activate,Err.malformed)] ++ quotaChecks w.fam.base.quota x.package ++
    [(r.isSome,Err.notFound)] ++ r.toList.flatMap fun reg =>
      [(x.asset.all (· == reg.asset),Err.policy),
       (credentialTerms c.toHashes reg.scheme d x.certificates,Err.verification),
       (x.package.statement.scheme == scheme && x.package.statement.relation == reg.scheme.relation,Err.policy)] ++
      nativeChecks c w scheme reg x.package d ++ recordChecks w.fam c x activate

def lifecycleAfter (c : Environment) (activate : Bool) (b : List UInt8) (dec : List UInt8 → Option Lifecycle)
    (w : World State) : State :=
  match dec b with
  | none => w.fam
  | some x =>
    let s := w.fam.base
    let rows := match afterWallet w.fam c x activate with
      | none => s.wallets
      | some r => putRow s.wallets (x.credential.scheme,x.credential.wallet) (some (some r))
    {w.fam with base := {s with wallets := rows, quota := charge s.quota x.package}}

def lifecycle (c : Environment) (successor activate : Bool) (_submitter : AccountId) (scheme : Nat)
    (b : List UInt8) (d : List UInt8 → Option Lifecycle) : Prog State Unit :=
  WorldChecks.applyTables (lifecycleChecks c successor activate scheme b d) (lifecycleAfter c activate b d)

theorem lifecycle_ok {c selected act a s b d w v} : (lifecycle c selected act a s b d).run w = .ok ((),v) ↔
    WorldChecks.Pass (lifecycleChecks c selected act s b d w) ∧ v = {w with fam := lifecycleAfter c act b d w} :=
  WorldChecks.tables_ok ..

theorem lifecycle_within (c selected act a s b d) :
    (lifecycle c selected act a s b d).Within Effects.tables := WorldChecks.tables_within _ _

theorem control_authority (h : (lifecycle c selected act a s b d).run w = .ok ((),v)) :
    ∃ x, d b = some x ∧ c.controlSignature x.credential.paymentKey x.control = true := by
  have hg := lifecycle_ok.mp h |>.1
  have hr := hg ((d b).isSome,.malformed) (by simp [lifecycleChecks])
  cases hx : d b with
  | none => simp [hx] at hr
  | some x =>
    have hv := hg (x.valid c act,.malformed) (by simp [lifecycleChecks,hx])
    exact ⟨x,rfl,(Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp hv).2).2⟩

end Iroha.Isi.Privacy.Wallet.Native
