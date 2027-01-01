import FastpqDeployGroupMapped
import FastpqDeployReturnKeep

/-! Continue from the process left by V244. The code and both table
pointers are read only after the signature scalar, challenge and
point are available at the four group argument addresses. -/
namespace Fastpq.Security.DeployGroup
open ScalarMachine (Caller)
open IteratorMapping (Process)
open WideStack (Stack get sp)
open PlatformProcess (allow bytes)
open DeployService (Resident)
open DeployPadReturn (Access Space)
open NoritoProof (Bytes)
open DeployWide (Result bindAt)
set_option maxRecDepth 26000
set_option maxHeartbeats 900000

def argumentsAt {α : Type} (a : Caller) (out : Process)
    (next : AffineMachine.Args → Option α) : Option α := do
  let p := AffineFrame.ptr a
  guard (allow out true p.out 64)
  guard (allow out false p.challenge 32)
  guard (allow out false p.point 64)
  guard (allow out false p.scalar 32)
  next (AffineFrame.args a (bytes out))

def consume (s : Nat) (a : Caller) (out : Process) : Option Products :=
  argumentsAt a out (run out s)

def consumeAt (s : Nat) (a : Caller) (lr : UInt64) (out : Process) : Option Output :=
  argumentsAt a out (runAt a out s lr)

structure ValidOutput (a : Caller) (s cache : Nat) (b : Stack) (sig : Bytes) (lr : UInt64)
    (q : Output) : Prop where
  valid : q.products.Valid
  live : ∃ d, Resident a s cache b q.mem d
  acc : Access a q.mem
  head : get (bytes q.mem) (a.reg 1).toNat 32 = sig.take 32
  restored : q.restored = ReturnSave.inner a lr
  xy : DeployReturn.loadXY a q.mem = some (GroupScan.unpack q.products.x,GroupScan.unpack q.products.y)

def Preserved (a : Caller) (s cache : Nat) (b : Stack) (sig : Bytes) (lr : UInt64)
    (r : Option Output) : Prop :=
  ∀ q, r = some q → ValidOutput a s cache b sig lr q

def enter (s : Nat) (a : Caller) (lr : UInt64) (r : Result) : Option Output := do
  let out ← DeploySig.affineSetup a r
  consumeAt s a lr out

variable {a : Caller} {s cache height k x : Nat} {b d disk : Stack}
  {m out proc : Process} {sig : Bytes}

private theorem check {v : Bool} (ok : v = true) :
    (guard v : Option Unit) = some () := by simp only [guard,ok,↓reduceIte,Option.pure_def]

theorem consume_valid {p : Products} (ok : consume s a out = some p) : p.Valid := by
  unfold consume argumentsAt at ok
  refine valid_bind ok fun _ ok => ?_
  refine valid_bind ok fun _ ok => ?_
  refine valid_bind ok fun _ ok => ?_
  exact valid_bind ok fun _ => run_valid

private theorem consume_eq (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (h : Resident a s cache b out d)
    (acc : Access a out) (ref : GroupLink.Mapped proc s) (valid : ScalarLink.Valid s) :
    (consume s a out).map Products.point = SignatureExit.group proc s (AffineFrame.args a (bytes out)) := by
  have wr := acc true (sp a+512) 64 (by omega) (by omega)
  have rd := acc false (sp a+32) 32 (by omega) (by omega)
  have pt := acc false (sp a+304) 64 (by omega) (by omega)
  have sc := acc false (sp a) 32 (by omega) (by omega)
  unfold consume argumentsAt
  refine mappedAt (check wr) ?_
  refine mappedAt (check rd) ?_
  refine mappedAt (check pt) ?_
  refine mappedAt (check sc) ?_
  exact run_eq img ok h ref valid _

private theorem arguments (ready : DeploySig.AffineReady a s cache b m out sig k x)
    (acc : Access a out) :
    DeploySig.affine a ⟨m,s+DeployReloc.entry+4*209,sp a+304⟩ =
      some (AffineFrame.args a (bytes out)) := by
  unfold DeploySig.affine
  refine bindAt ready.run ?_
  clear ready
  refine bindAt (check (acc false (sp a+32) 32 (by omega) (by omega))) ?_
  refine bindAt (check (acc false (sp a+304) 32 (by omega) (by omega))) ?_
  refine bindAt (check (acc false (sp a+304+32) 32 (by omega) (by omega))) ?_
  refine bindAt (check (acc false (sp a) 32 (by omega) (by omega))) ?_
  rfl

theorem retrieved (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (space : Space a s cache) (acc : Access a m)
    (ready : DeploySig.AffineReady a s cache b m out sig k x)
    (deep : 2560 ≤ a.sp) (lr : UInt64)
    (sep : (a.reg 1).toNat+32 ≤ ReturnFrame.groupSP a-192 ∨ sp a+641 ≤ (a.reg 1).toNat) :
    Retrieved a s cache b out lr (enter s a lr ⟨m,s+DeployReloc.entry+4*209,sp a+304⟩)
      (consume s a out) := by
  obtain ⟨_,live⟩ := ready.live space
  simp only [enter,ready.run,Option.bind_eq_bind,Option.bind_some]
  unfold consumeAt consume argumentsAt
  refine Retrieved.bind fun _ => ?_
  refine Retrieved.bind fun _ => ?_
  refine Retrieved.bind fun _ => ?_
  exact Retrieved.bind fun _ => runAt_eq img ok space (acc.same ready.perm) live sep deep lr _

theorem enter_eq (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (space : Space a s cache) (acc : Access a m)
    (ref : GroupLink.Mapped proc s) (valid : ScalarLink.Valid s)
    (ready : DeploySig.AffineReady a s cache b m out sig k x)
    (deep : 2560 ≤ a.sp) (lr : UInt64)
    (sep : (a.reg 1).toNat+32 ≤ ReturnFrame.groupSP a-192 ∨ sp a+641 ≤ (a.reg 1).toNat) :
    (enter s a lr ⟨m,s+DeployReloc.entry+4*209,sp a+304⟩).map Output.point =
      (DeploySig.affine a ⟨m,s+DeployReloc.entry+4*209,sp a+304⟩).bind
        (SignatureExit.group proc s) := by
  obtain ⟨_,live⟩ := ready.live space
  have perm := acc.same ready.perm
  have result := (retrieved img ok space acc ready deep lr sep).result
  rw [arguments ready perm,Option.bind_some,← consume_eq img ok live perm ref valid,
    ← result,Option.map_map]
  rfl

theorem enter_kept (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (space : Space a s cache) (acc : Access a m)
    (ready : DeploySig.AffineReady a s cache b m out sig k x)
    (head : get (bytes m) (a.reg 1).toNat 32 = sig.take 32)
    (deep : 2560 ≤ a.sp) (lr : UInt64)
    (sep : (a.reg 1).toNat+32 ≤ ReturnFrame.groupSP a-192 ∨ sp a+641 ≤ (a.reg 1).toNat) :
    Preserved a s cache b sig lr (enter s a lr ⟨m,s+DeployReloc.entry+4*209,sp a+304⟩) := by
  have result := retrieved img ok space acc ready deep lr sep
  intro q ok
  obtain ⟨live,perm,same,restored,xy⟩ := result.effects q ok
  have bound : consume s a out = some q.products := by rw [← result.result,ok,Option.map_some]
  have kept := ready.keep32 (a.reg 1).toNat (by unfold ReturnFrame.groupSP at sep; omega)
  exact ⟨consume_valid bound,live,perm,same.trans (kept.trans head),restored,xy⟩

#print axioms retrieved
#print axioms consume_valid
#print axioms enter_eq
#print axioms enter_kept
end Fastpq.Security.DeployGroup
