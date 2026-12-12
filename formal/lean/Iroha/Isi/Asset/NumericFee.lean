import Iroha.Isi.Asset.NumericApply
import Iroha.Isi.Asset.NumericBurn

/-! The two destinations of an implicit creation fee. The authority pays. The
receiving account is created only after the fee program succeeds. An embedded
fee transfer admits an existing receiver and does not recursively create one. -/
namespace Iroha.Isi.Asset.Numeric

def existingSubject (w : W) (a : AccountId) : Except Err AccountId :=
  if w.ledger.account a then .ok a else lookup (w.fam.sameSubject a).head?

def feeKeys (w : W) (a : AccountId) (f : Admission.Fee) :
    Except Err (AssetKey × Option AssetKey) := do
  let payer ← existingSubject w a
  let src ← Routing.resolve w.fam.routing w.ledger ⟨payer,f.definition,.global⟩
  check (f.amount ≤ w.ledger.amount src)
  let some dest := f.sink | return (src,none)
  let sink ← existingSubject w dest
  let dst ← Routing.resolve w.fam.routing w.ledger ⟨sink,f.definition,.global⟩
  return (src,some dst)

def feeBurnBefore (w : W) (s : AssetKey) : Except Err AssetKey := do
  Routing.authoritative w.fam.routing w.ledger s.definition
  let k ← Routing.resolve w.fam.routing w.ledger s
  ordinaryRetail w k
  return k

def feeBurnChecks (w : W) (a : AccountId) (k : AssetKey) (q : Nat) :
    Except Err (Option Controls.Record) := do
  rewardDebit w k q
  check (sourceAuthority w a k) .unauthorized
  let c := w.fam.custody
  noNative c k
  noSora c k
  noKagemusha c k
  check (!c.sccpRoutes.contains k.account)
  check (c.bonds k.definition).isNone
  let sp ← lookup (w.ledger.spec k.definition)
  check (sp.admits q) .spec
  check (transparent (w.fam.privacy k.definition) w.fam.maintenance.height)
  usePolicy w k.definition [k] q
  if q != 0 then check ((← activeRecord w.fam.maintenance w.ledger k).all Controls.Record.outgoing)
  let before ← activeRecord w.fam.maintenance w.ledger k
  let update ← outbound w.fam.maintenance.controls.now q before
  let source ← lookup (w.ledger.bal k)
  let after ← lookup (checkedSub source q) .arithmetic
  check (sp.admits after) .spec
  let _ ← lookup (checkedSub (w.ledger.supply k.definition) q) .arithmetic
  return update

def feeBurn (a : AccountId) (s : AssetKey) (q : Nat) : Prog State Unit := do
  let k ← read fun w => feeBurnBefore w s
  settle k
  let control ← read fun w => feeBurnChecks w a k q
  debit k q
  if let some r := control then updateControl k r

def wrap (a : AccountId) (hash : Nat) (p : Plan) : Prog State Unit :=
  Transcript.wrap transcriptLens maintenanceLens a hash [p.toTranscript] (applyPlan p false)

def feeTransfer (a created : AccountId) (src dst : AssetKey) (q : Nat) : Prog State Unit := do
  let binding ← read fun w => lookup (w.fam.admissionBinding created src dst q) .malformed
  let _ ← read fun w => do
    -- Account-admission custody is not an admitted movement purpose for bond units.
    check (w.fam.custody.bonds src.definition).isNone
    resolvedOwner w a src
  let p ← prepare a src dst q false (existing dst.account) .payment none
  let w ← view
  wrap a (w.fam.callHash.getD binding) p

def charge (a created : AccountId) (f : Admission.Fee) : Prog State Unit := do
  let keys ← read fun w => feeKeys w a f
  match keys.2 with
  | none => feeBurn a keys.1 f.amount
  | some dst => feeTransfer a created keys.1 dst f.amount

def chargeClass : Effects := {fam := true, moves := true, burns := true}

theorem wrap_within (c : Effects) (hf : c.fam = true) (hm : c.moves = true) (a hash p) :
    (wrap a hash p).Within c :=
  Transcript.wrap_within _ _ _ _ _ _ _ hf (effects_apply c hf hm p false)

theorem charge_within (c : Effects) (hf : c.fam = true) (hm : c.moves = true) (hb : c.burns = true)
    (a created f) : (charge a created f).Within c := by
  have burnW (s q) : (feeBurn a s q).Within c := by
    unfold feeBurn
    refine Prog.Within.bind (read_within c _) fun k => Prog.Within.bind (settle_within c hf hm k) fun _ =>
      Prog.Within.bind (read_within c _) fun r => Prog.Within.bind (debit_within c hf hm hb k q) fun _ => ?_
    cases r <;> first | exact Prog.Within.pure _ | exact updateControl_within c hf hm _ _
  have moveW (s t q) : (feeTransfer a created s t q).Within c := by
    unfold feeTransfer
    have prep := prepare_within c hf hm a s t q false (existing t.account) .payment none (read_within c _)
    exact Prog.Within.bind (read_within c _) fun binding => Prog.Within.bind (read_within c _) fun _ =>
      Prog.Within.bind prep fun p => Prog.Within.bind Prog.Within.view fun w =>
        wrap_within c hf hm a (w.fam.callHash.getD binding) p
  unfold charge
  refine Prog.Within.bind (read_within c _) fun x => ?_
  cases x.2 <;> first | exact burnW _ _ | exact moveW _ _ _

def admit (a d : AccountId) (hint : Option (AssetDefId × Nat)) : Prog State Unit :=
  Admission.exec admissionLens a d hint (charge a d)

theorem admit_within (c : Effects) (hf : c.fam = true) (ha : c.authz = true)
    (hr : c.registers = true) (hm : c.moves = true) (hb : c.burns = true) (a d hint) :
    (admit a d hint).Within c :=
  Admission.exec_within _ _ _ _ _ c hf ha hr (charge_within c hf hm hb a d)

end Iroha.Isi.Asset.Numeric
