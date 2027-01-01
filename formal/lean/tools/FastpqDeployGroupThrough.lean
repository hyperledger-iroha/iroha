import FastpqDeployGroupEntry
import FastpqDeployWideThrough

/-! Continue from the padding return to the group calculation in the same
process. Retain the point in the process after both products and reloads.
Every successful computation preserves the borrowed signature head.
The reference group image appears only in the agreement theorem. -/
namespace Fastpq.Security.DeployGroup
open IteratorMapping (Process)
open WideStack (Stack sp get)
open ScalarMachine (Caller)
open SignatureInput (Point)
open SignatureInput.Sha (State)
open NoritoProof (Bytes)
open PlatformProcess (bytes)
open DeployService (Resident)
open DeployPadReturn (Access Space Request callerWords compress drive link)
open DeployWide (request reduce)
set_option maxRecDepth 26000
set_option maxHeartbeats 900000

def after (s : Nat) (a : Caller) (lr : UInt64) (m : Process) (base : Nat) (req : Request)
    (v : Bytes × State) : Option Output := do
  let r ← reduce m base req.dst req.link v.2
  enter s a lr r

def start (s : Nat) (a : Caller) (lr : UInt64) (m : Process) (base pc x21 : Nat) : Option Output := do
  let code ← callerWords m pc
  let req ← DeployPadReturn.select m base pc x21 code
  (compress m s req).bind (after s a lr m base req)

def calculate (s : Nat) (a : Caller) (lr : UInt64) (m : Process) (r : ContextPad.CPU) : Option Output :=
  drive s a m r (start s a lr)

variable {a : Caller} {lr : UInt64} {s cache height : Nat} {disk b d : Stack} {m proc : Process}
    {sig block : Bytes}

private theorem step {α β : Type} {val : α} {x : Option α} {f : α → Option Output}
    {g : α → Option β} {post : β → Option Point} (ok : x = some val)
    (e : (f val).map Output.point = (g val).bind post ∧ Preserved a s cache b sig lr (f val)) :
    (x >>= f).map Output.point = (x >>= g).bind post ∧ Preserved a s cache b sig lr (x >>= f) := by
  rw [ok]
  exact e

private theorem chain {α β : Type} {x : Option α} {f : α → Option Output}
    {g : α → Option β} {post : β → Option Point}
    (same : ∀ v, (f v).map Output.point = (g v).bind post ∧ Preserved a s cache b sig lr (f v)) :
    (x.bind f).map Output.point = (x.bind g).bind post ∧ Preserved a s cache b sig lr (x.bind f) := by
  cases x with
  | none => exact ⟨rfl,fun q h => by contradiction⟩
  | some v => exact same v

private theorem join {α : Type} {x y : Option Output} {u v : Option α} {post : α → Option Point}
    (left : x = y) (right : u = v)
    (e : y.map Output.point = v.bind post ∧ Preserved a s cache b sig lr y) :
    x.map Output.point = u.bind post ∧ Preserved a s cache b sig lr x := by
  rw [left,right]
  exact e

variable (deep : 2560 ≤ a.sp) (linkReg : UInt64)
    (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (room : Space a s cache) (acc : Access a m) (h : Resident a s cache b m d)
    (mapped : GroupLink.Mapped proc s) (valid : ScalarLink.Valid s)
    (key : DeploySig.Key a b m) (scalar : get (bytes m) (sp a) 32 = sig.drop 32)
    (head : get (bytes m) (a.reg 1).toNat 32 = sig.take 32)
    (sep : (a.reg 1).toNat+32 ≤ ReturnFrame.groupSP a-192 ∨ sp a+641 ≤ (a.reg 1).toNat)

include deep img ok room acc h mapped valid key scalar head sep

theorem after_eq (v : Bytes × State) :
    (after s a linkReg m (sp a) (request a s) v).map Output.point =
      (DeployWide.after a m (sp a) (request a s) v).bind (SignatureExit.group proc s) ∧
      Preserved a s cache b sig linkReg (after s a linkReg m (sp a) (request a s) v) := by
  have old := sep
  unfold ReturnFrame.groupSP at old
  obtain ⟨out,result⟩ := DeployWide.reduced img ok room acc h v.2
  have k := DeploySig.reduced result key
  obtain ⟨_,_,ready⟩ := DeploySig.affine_ready img ok result.acc result.live k.rd k.eq
    (by have := k.apart;omega) (result.keep.trans scalar) result.scalar
  unfold after DeployWide.after
  refine step result.run ?_
  have kept := (result.keep32 (a.reg 1).toNat (by omega)).trans head
  exact ⟨enter_eq img ok room result.acc mapped valid ready deep linkReg sep,
    enter_kept img ok room result.acc ready kept deep linkReg sep⟩

theorem start_eq (tag : bytes m (sp a+512) = 0) :
    (start s a linkReg m (sp a) (link s) (sp a+512)).map Output.point =
      (DeployWide.enter s a m (sp a) (link s) (sp a+512)).bind (SignatureExit.group proc s) ∧
      Preserved a s cache b sig linkReg (start s a linkReg m (sp a) (link s) (sp a+512)) := by
  have req := DeployPadReturn.selected img.layout.fits room.room (acc false (sp a+512) 1
    (by omega) (by omega))
  simp only [tag,↓reduceIte] at req
  unfold start DeployWide.enter
  refine step (DeployPadReturn.callerWords_eq img ok h) ?_
  refine step req ?_
  exact chain (after_eq deep linkReg img ok room acc h mapped valid key scalar head sep)

theorem through (r : ContextPad.CPU) (cpu : ∃ buf, r = DeployPadReturn.atCopy (sp a) s buf)
    (init : ScalarWords.load 8 (get (bytes m) (sp a+304) 64) = ChallengeProgram.ivWords)
    (read : PlatformMapped.readBlock a m = some block) :
    (calculate s a linkReg m r).map Output.point =
      (DeployWide.run s a m r).bind (SignatureExit.group proc s) ∧
      Preserved a s cache b sig linkReg (calculate s a linkReg m r) := by
  obtain ⟨out,_,final,perm,tag,_,_,keep,go⟩ := DeployPadReturn.delivered img ok h room acc r cpu init read
  obtain ⟨coords,tail,unchanged⟩ := keep key
  exact join (go (start s a linkReg)) (go (DeployWide.enter s a))
    (start_eq deep linkReg img ok room perm final mapped valid coords (tail.trans scalar)
      ((unchanged _ (by unfold ReturnFrame.groupSP at sep; omega)).trans head) sep tag)

#print axioms after_eq
#print axioms start_eq
#print axioms through
end Fastpq.Security.DeployGroup
