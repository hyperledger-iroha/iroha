import Iroha.Isi.Asset.RetailDayMovement
import Iroha.Isi.Asset.NumericCredit
import Iroha.Isi.Asset.NumericApply
import Iroha.Isi.Asset.NumericBurn

/-! Concrete execution of the four monetary operations on the numeric overlay. The same DAY
table is read before the call, updated by the prepared asset transfer and then extended with
the one-shot operation receipt. -/
namespace Iroha.Isi.Asset.RetailDay.Native
open Numeric (W)

def reservePolicy (t : Tables) (a : AccountId) (k : AssetKey) : Except Err Policy := do
  let .dataspace ds := k.scope | throw .policy
  let p ← exactPolicy t k.definition ds
  let _ ← exactActivation t p
  check (p.monetaryIssuer == a && p.reserve == k.account && t.txSpace == some ds && t.worldSpace == some ds)
  return p

def supplyGuard (w : W) (a : AccountId) (k : AssetKey) (q : Nat) (issue : Bool) : Except Err Unit := do
  check (q != 0)
  let _ ← reservePolicy w.fam.retail a k
  if !issue then let _ ← installedForSource w.ledger w.fam.retail k
  Routing.authoritative w.fam.routing w.ledger k.definition
  check (w.fam.custody.bonds k.definition).isNone
  check ((← Routing.resolve w.fam.routing w.ledger k) == k)
  let c := w.fam.custody
  if issue then
    check (w.ledger.account k.account) .notFound
    Numeric.noFx c k
    check (!c.sccpRoutes.contains k.account)
    check (!c.vaults k.account)
  let sp ← lookup (w.ledger.spec k.definition)
  check (sp.admits q) .spec
  check (Numeric.transparent (w.fam.privacy k.definition) w.fam.maintenance.height)
  Numeric.usePolicy w k.definition [k] q
  if !issue then
    Numeric.noNative c k
    Numeric.noFx c k
    Numeric.noSora c k
    Numeric.noKagemusha c k
    check (!c.sccpRoutes.contains k.account)

def issue (a : AccountId) (k : AssetKey) (q : Nat) : Prog Numeric.State Unit := do
  let _ ← Numeric.read fun w => supplyGuard w a k q true
  Numeric.useMintability k.definition
  Numeric.credit k q

def retire (a : AccountId) (k : AssetKey) (q : Nat) : Prog Numeric.State Unit := do
  let _ ← Numeric.read fun w => supplyGuard w a k q false
  Numeric.debit k q

def move (a : AccountId) (s t : AssetKey) (n : Nat) (q : Purpose) : Prog Numeric.State Unit := do
  let _ ← Numeric.read fun w => Numeric.resolvedOwner w a s
  let p ← Numeric.prepare a s t n false (Numeric.existing t.account) .payment (some q)
  let w ← view
  let call ← expect w.fam.callHash .policy
  Transcript.wrap Numeric.transcriptLens Numeric.maintenanceLens a call [p.toTranscript] (Numeric.applyPlan p false)

def action (a : AccountId) (q : Purpose) (c : Call) (n : Nat) : Prog Numeric.State Unit :=
  match q,c with
  | .mintToReserve, .issue k => issue a k n
  | .burnReserve, .retire k => retire a k n
  | .creditRetail, .credit s t => move a s t n .creditRetail
  | .defundRetail, .defund s t => move a s t n .defundRetail
  | _,_ => fail .policy

def store (s : Numeric.State) (op : Operation) : Numeric.State :=
  {s with retail := s.retail.store (.operation op)}

def run (a : AccountId) (op : Operation) : Prog Numeric.State Unit := do
  let w ← view
  let args ← readResult (authorize w.fam.retail a op)
  action a op.purpose args.2 op.amount
  modifyFam (fun s => store s op)

def Moved (a : AccountId) (s t : AssetKey) (n : Nat) (q : Purpose) (w v : W) : Prop :=
  (∃ key, Numeric.resolvedOwner w a s = .ok key) ∧
  ∃ p m call, Numeric.Prepared a s t n false (Numeric.existing t.account) .payment (some q) w p m ∧
    m.fam.callHash = some call ∧ Transcript.Wrapped Numeric.transcriptLens Numeric.maintenanceLens
      a call [p.toTranscript] (Numeric.applyPlan p false) m () v

def Succeeded (a : AccountId) (q : Purpose) (c : Call) (n : Nat) (w v : W) : Prop :=
  match q,c with
  | .mintToReserve, .issue k =>
    supplyGuard w a k n true = .ok () ∧ ∃ m,
      (Numeric.useMintability k.definition).run w = .ok ((),m) ∧ Numeric.CreditSuccess k n m v
  | .burnReserve, .retire k => supplyGuard w a k n false = .ok () ∧ Numeric.DebitSuccess k n w v
  | .creditRetail, .credit s t => Moved a s t n .creditRetail w v
  | .defundRetail, .defund s t => Moved a s t n .defundRetail w v
  | _,_ => False

theorem move_ok (a s t n q w v) : (move a s t n q).run w = .ok ((),v) ↔ Moved a s t n q w v := by
  isi_ok [move,Moved,Numeric.read_ok,Numeric.prepare_ok,Transcript.wrap_ok]

theorem action_ok (a q c n w v) {u : Unit} : (action a q c n).run w = .ok (u,v) ↔ Succeeded a q c n w v := by
  cases u
  cases q <;> cases c <;> simp [action,Succeeded,move_ok]
  · isi_ok [issue,Numeric.read_ok,Numeric.credit_ok] <;> grind
  · isi_ok [retire,Numeric.read_ok,Numeric.debit_ok] <;> grind

theorem run_ok (a op w v) : (run a op).run w = .ok ((),v) ↔
    ∃ args m, authorize w.fam.retail a op = .ok args ∧ Succeeded a op.purpose args.2 op.amount w m ∧
      v = {m with fam := store m.fam op} := by
  isi_ok [run,readResult_ok,action_ok]

theorem action_within (a q c n) : (action a q c n).Within (classFor q) := by
  have mv (s t q) : (move a s t n q).Within (classFor q) := by
    unfold move
    have prep := Numeric.prepare_within (classFor q) rfl rfl a s t n false (Numeric.existing t.account)
      .payment (some q) (Numeric.read_within _ _)
    effects [Numeric.read_within,prep,fun a call ds body => Transcript.wrap_within Numeric.transcriptLens Numeric.maintenanceLens
      a call ds body (classFor q) rfl,Numeric.effects_apply (classFor q) rfl rfl]
  have ic (k) : (issue a k n).Within (classFor .mintToReserve) := by
    unfold issue
    exact Prog.Within.bind (Numeric.read_within _ _) fun _ =>
      Prog.Within.bind (Numeric.mutate_within _ rfl _) fun _ => Numeric.credit_within _ rfl rfl rfl _ _
  have dc (k) : (retire a k n).Within (classFor .burnReserve) := by
    unfold retire
    exact Prog.Within.bind (Numeric.read_within _ _) fun _ => Numeric.debit_within _ rfl rfl rfl _ _
  cases q <;> cases c <;> simp only [action] <;> first
    | exact Prog.Within.fail _
    | exact ic _
    | exact dc _
    | exact mv _ _ _


theorem run_within (a op) : (run a op).Within (classFor op.purpose) := by
  unfold run
  effects [readResult_within,action_within,Prog.Within.modifyFam (c := classFor op.purpose) rfl]

theorem authorized {a op w v} (h : (run a op).run w = .ok ((),v)) :
    ∃ args, authorize w.fam.retail a op = .ok args ∧ permitted args.1 op.purpose op.retail a := by
  obtain ⟨args,_,ha,_,_⟩ := (run_ok ..).1 h
  exact ⟨args,ha,authorization ha⟩

theorem stored {a op w v} (h : (run a op).run w = .ok ((),v)) :
    v.fam.retail.rows (.operation op.definition op.digest) = .stored (.operation op) := by
  obtain ⟨_,_,_,_,rfl⟩ := (run_ok ..).1 h
  simp [store,Tables.store,Row.path,Uid.put]

theorem noReplay {a op w v} (h : (run a op).run w = .ok ((),v)) {b op' z}
    (hd : op'.definition = op.definition) (hh : op'.digest = op.digest) :
    (run b op').run v ≠ .ok ((),z) := by
  intro again
  obtain ⟨args,_,ha,_⟩ := (run_ok ..).1 again
  apply refuses_consumed _ _ _ args _ ha
  simp [hd,hh,stored h]

/-- The charge or issuance of a reserve changes its supply by the payload amount. Any
maintenance movement on the way preserves supply. The named balance is relative to the
overlay after that settlement. -/
theorem issue_value {a call n w v} (h : Succeeded a .mintToReserve call n w v) :
    ∃ (k : AssetKey) (m : W), v.ledger.supply k.definition = w.ledger.supply k.definition + n ∧
      v.ledger.amount k = m.ledger.amount k + n ∧
      ∀ d, d ≠ k.definition → v.ledger.supply d = w.ledger.supply d := by
  cases call with
  | issue k =>
    obtain ⟨_,m,hm,x,z,l,_,hs,_,hi,ho⟩ := h
    obtain ⟨_,_,rfl⟩ := Numeric.mutate_ok.mp hm
    have se := (Numeric.settle_within Effects.transfers rfl rfl x.1).supply_eq rfl rfl rfl hs
    obtain ⟨_,_,rfl⟩ := Numeric.mutate_ok.mp ho
    obtain ⟨_,_,_,_,ss,bs⟩ := Ledger.mint_ok hi
    exact ⟨x.1,z,by simp [ss,se],by simp [bs],fun d hd => by simp [ss,hd,se]⟩
  | _ => contradiction

theorem retire_value {a call n w v} (h : Succeeded a .burnReserve call n w v) :
    ∃ (k : AssetKey) (m : W), v.ledger.supply k.definition + n = w.ledger.supply k.definition ∧
      v.ledger.amount k + n = m.ledger.amount k ∧
      ∀ d, d ≠ k.definition → v.ledger.supply d = w.ledger.supply d := by
  cases call with
  | retire k =>
    obtain ⟨_,s,z,_,l,_,hs,_,hi,ho⟩ := h
    have se := (Numeric.settle_within Effects.transfers rfl rfl s).supply_eq rfl rfl rfl hs
    obtain ⟨_,_,rfl⟩ := Numeric.mutate_ok.mp ho
    obtain ⟨hq,ht,_,_,_,_,ss,bs⟩ := Ledger.burn_ok hi
    exact ⟨s,z,by simpa [ss,ht,se] using Nat.sub_add_cancel ht,by simp [bs,hq],fun d hd => by simp [ss,hd,se]⟩
  | _ => contradiction

end Iroha.Isi.Asset.RetailDay.Native
