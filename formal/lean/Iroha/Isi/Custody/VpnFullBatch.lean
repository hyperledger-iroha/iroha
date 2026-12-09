import Iroha.Isi.Custody.VpnNumeric
import Iroha.Isi.Custody.VpnReachable
import Iroha.Isi.Custody.Joined

/-! Lease and asset tables share one ledger and transaction overlay. The numeric reader's VPN
custody membership is the projection of all lease rows, including terminal rows. Successful
updates keep it synchronized from any initially consistent representation. The old diagnostic
Kernel field in Context is unused by the composed handlers. -/
namespace Iroha.Isi.Custody.Vpn.Full
open Joined (sub merge localLens assetLens)
abbrev Tables := Joined.State Vpn.State
abbrev Codec := EscrowNumeric.Codec

def loc (p : Prog Vpn.State α) : Prog Tables α := p.lift localLens
def localWorld (w : World Tables) := sub localLens w
def assetWorld (w : World Tables) := sub assetLens w
/-- The lease records current_tx_hash. The typed movement independently reads tx_call_hash. -/
def ambient (ctx : Context) (w : World Tables) : Context :=
  {ctx with now := w.fam.numeric.retail.nowMs, txHash := ctx.txHash}

def batch (c : Codec) (ctx : Context) (p : Purpose) (id : Nat) (a : AccountId) (ls : List Leg) : Prog Tables Unit := do
  let w ← view
  let b ← readResult (checkCapability ctx w.fam.localTables p id a ls)
  let i : EscrowNumeric.Identity := ⟨c,b⟩
  match p with
  | .funding => (NumericBatch.fund a i ls).lift assetLens
  | _ => (NumericBatch.pay a i ls).lift assetLens

def Moved (c : Codec) (ctx : Context) (p : Purpose) (id : Nat) (a : AccountId) (ls : List Leg)
    (w v : World Tables) : Prop :=
  ∃ b, checkCapability ctx w.fam.localTables p id a ls = .ok b ∧ ∃ n,
    (match p with
    | .funding => NumericBatch.Funded a ⟨c,b⟩ ls (assetWorld w) n
    | _ => NumericBatch.Paid a ⟨c,b⟩ ls (assetWorld w) n) ∧ v = merge assetLens w n

theorem batch_ok {c ctx p id a ls w v} {u : Unit} :
    (batch c ctx p id a ls).run w = .ok (u,v) ↔ Moved c ctx p id a ls w v := by
  cases p <;> isi_ok [batch,Moved,readResult_ok,Joined.lift_ok,NumericBatch.fund_ok,NumericBatch.pay_ok,assetWorld]

theorem batch_within (c ctx p id a ls) : (batch c ctx p id a ls).Within Effects.transfers := by
  cases p <;> unfold batch <;> effects [readResult_within,Prog.Within.lift assetLens (NumericBatch.fund_within ..),
    Prog.Within.lift assetLens (NumericBatch.pay_within ..)]

theorem batch_frame {c ctx p id a ls w v} (h : Moved c ctx p id a ls w v) :
    v.fam.localTables = w.fam.localTables := by obtain ⟨_,_,_,_,rfl⟩ := h; rfl

def withRow (w : World Tables) (r : Record) : World Tables :=
  let s := w.fam.numeric
  let k := (r.asset,r.custody)
  let routes := if s.custody.vpn.contains k then s.custody.vpn else k :: s.custody.vpn
  { w with fam := ⟨write w.fam.localTables r,{s with custody := {s.custody with vpn := routes}}⟩ }

def publish (c : Crypto) (r : Record) : Prog Tables Unit := do
  let w ← view
  loc (store c r)
  setFam (withRow w r).fam

theorem publish_ok {c r w v} {u : Unit} : (publish c r).run w = .ok (u,v) ↔
    Storable c w.fam.localTables r ∧ v = withRow w r := by
  cases u
  isi_ok [publish,loc,Joined.lift_ok,store_ok,Storable,sub,merge,localLens,withRow]

theorem publish_within {c r e} (hf : e.fam = true) : (publish c r).Within e := by
  unfold publish loc; effects [Prog.Within.lift localLens (store_within hf),Prog.Within.setFam hf]

theorem publish_writes {c r w v} (h : (publish c r).run w = .ok ((),v)) :
    Writes w.fam.localTables v.fam.localTables := by
  obtain ⟨hs,rfl⟩ := publish_ok.1 h; exact .storeRow .refl hs

theorem lift_transfers {p : Prog σ α} (hp : p.Within Effects.transfers) : p.Within openEffects :=
  Prog.Within.mono (by simp [openEffects]) (by simp [Effects.transfers])
    (by intro e; cases e <;> simp [Effects.transfers,openEffects,Effects.allows]) hp

end Iroha.Isi.Custody.Vpn.Full
