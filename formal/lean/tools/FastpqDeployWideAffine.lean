import FastpqDeployWideRun

/-! Read the remainder at the address selected by the setup. Fetch
the affine code at the taken branch target. The affine projection
still uses the signature and decoded point supplied by the caller. -/
namespace Fastpq.Security.DeployWide
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack sp)
open SignatureInput
open NoritoProof (Bytes)
open PlatformProcess (bytes)
open DeployService (Resident)
open DeployPadReturn (Access Space)
set_option maxRecDepth 26000
set_option maxHeartbeats 950000

def handoff (a : Caller) (first : List Nat) (sig : Bytes) (p : Point)
    (t : Sha.State) (r : Result) : Option AffineMachine.Args := do
  let code ← ContextLink.words r.proc r.pc 36
  let k ← readScalar r.proc r.dst
  AffineMachine.prepare first code a (bytes r.proc) sig t k p

private theorem frame (a : Caller) (s b : Stack) (sig : Bytes) (size : sig.length = 64)
    (t : Sha.State) (k x y : Nat) :
    AffineFrame.args a (AffineFrame.frame a s sig t k x y) =
      AffineFrame.args a (AffineFrame.frame a b sig t k x y) := by
  obtain ⟨_,left1,left2,left3,left4⟩ := AffineFrame.fields a s sig size t k x y
  obtain ⟨_,right1,right2,right3,right4⟩ := AffineFrame.fields a b sig size t k x y
  simp only [AffineFrame.args,left1,left2,left3,left4,right1,right2,right3,right4]

theorem independent (a : Caller) (s b : Stack) (sig : Bytes) (size : sig.length = 64)
    (t : Sha.State) (k : Nat) (p : Point) :
    AffineMachine.prepare AffineLink.saved AffineLink.text a s sig t k p =
      AffineMachine.prepare AffineLink.saved AffineLink.text a b sig t k p := by
  simp only [AffineMachine.prepare,frame a s b sig size]

variable {a : Caller} {s cache height : Nat} {disk b d : Stack} {m proc : Process} {sig : Bytes}

theorem handoff_eq {out : Process} {t : Sha.State} (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (mapped : AffineLink.Mapped proc s) (valid : ScalarLink.Valid s) (size : sig.length = 64)
    (u : Reduced a s cache b d m out t) (other : Stack) (p : Point) :
    handoff a AffineLink.saved sig p t ⟨out,s+DeployReloc.entry+4*209,sp a+304⟩ =
      AffineMachine.execute proc s a other sig t p := by
  simp only [handoff,affine img ok u.live,u.scalar,AffineMachine.execute,
    AffineLink.saveCode mapped valid,AffineLink.code mapped valid,
    WideMachine.decision (AffineLink.wide mapped) valid,Option.bind_eq_bind,Option.bind_some]
  exact independent a _ other sig size t _ p

#print axioms independent
#print axioms handoff_eq
end Fastpq.Security.DeployWide
