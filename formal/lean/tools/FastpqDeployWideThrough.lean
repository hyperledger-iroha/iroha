import FastpqDeployWideAffine
import FastpqDeployPadReturnResume

/-! The compression request carries the output address and return PC.
Pass both to the continuation. The affine arguments agree with the
earlier signature calculation for all input bytes and decoded points. -/
namespace Fastpq.Security.DeployWide
open IteratorMapping (Process)
open WideStack (Stack sp get)
open ScalarMachine (Caller)
open SignatureInput
open NoritoProof (Bytes)
open PlatformProcess (bytes)
open DeployService (Resident)
open DeployPadReturn (Access Space Request callerWords select compress invoke drive link)
set_option maxRecDepth 28000
set_option maxHeartbeats 1300000

def after (a : Caller) (first : List Nat) (sig : Bytes) (p : Point)
    (m : Process) (base : Nat) (req : Request) (v : Bytes × Sha.State) : Option AffineMachine.Args := do
  let r ← reduce m base req.dst req.link v.2
  handoff a first sig p v.2 r

def enter (s : Nat) (a : Caller) (first : List Nat) (sig : Bytes) (p : Point)
    (m : Process) (base pc x21 : Nat) : Option AffineMachine.Args := do
  let code ← callerWords m pc
  let req ← select m base pc x21 code
  (compress m s req).bind (after a first sig p m base req)

def run (s : Nat) (a : Caller) (m : Process) (cpu : ContextPad.CPU) (sig : Bytes)
    (p : Point) : Option AffineMachine.Args := do
  let first ← ContextLink.words m (s+DeployReloc.entry+4*52) 2
  drive s a m cpu (enter s a first sig p)

def projected (proc : Process) (s : Nat) (a : Caller) (b : Stack) (sig : Bytes)
    (p : Point) (v : Bytes × Sha.State) :=
  let mem := ChallengeStack.compressed a b sig v.1 v.2
  let state := ChallengeStack.recover a b sig v.1 v.2
  AffineMachine.execute proc s a mem sig state p

variable {a : Caller} {s cache height : Nat} {disk b d : Stack} {m proc : Process}
    {sig block : Bytes}

private theorem matchBind {α β γ : Type} {val : α} {x : Option α} {f : α → Option β}
    {g : α → Option γ} {post : γ → Option β} (ok : x = some val)
    (e : f val = (g val).bind post) :
    (x >>= f) = (x >>= g).bind post := by rw [ok]; exact e

def request (a : Caller) (s : Nat) : Request :=
  ⟨sp a+304,sp a+513,128,s+DeployHash.compressEntry,s+DeployReloc.entry+4*120⟩

theorem after_eq (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (room : Space a s cache) (acc : Access a m) (h : Resident a s cache b m d)
    (mapped : AffineLink.Mapped proc s) (valid : ScalarLink.Valid s) (size : sig.length = 64)
    (p : Point) :
    after a AffineLink.saved sig p m (sp a) (request a s) = projected proc s a b sig p := by
  funext v
  obtain ⟨out,result⟩ := reduced img ok room acc h v.2
  unfold after
  refine bindAt result.run ?_
  unfold projected
  rw [ChallengeStack.recovered]
  exact handoff_eq img ok mapped valid size result _ p

theorem enter_eq (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (room : Space a s cache) (acc : Access a m) (h : Resident a s cache b m d)
    (mapped : AffineLink.Mapped proc s) (valid : ScalarLink.Valid s) (size : sig.length = 64)
    (tag : bytes m (sp a+512) = 0) (p : Point) :
    enter s a AffineLink.saved sig p m (sp a) (link s) (sp a+512) =
      (invoke s m (sp a) (link s) (sp a+512)).bind (projected proc s a b sig p) := by
  have req := DeployPadReturn.selected img.layout.fits room.room (acc false (sp a+512) 1
    (by omega) (by omega))
  simp only [tag,↓reduceIte] at req
  unfold enter invoke
  refine matchBind (DeployPadReturn.callerWords_eq img ok h) ?_
  refine matchBind req ?_
  exact congrArg (Option.bind (compress m s (request a s)))
    (after_eq img ok room acc h mapped valid size p)

private theorem bindRight {α β : Type} {x y : Option α} {f : α → Option β}
    (eq : x = y) : x.bind f = y.bind f := by rw [eq]

theorem through (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (room : Space a s cache) (acc : Access a m) (h : Resident a s cache b m d)
    (mapped : AffineLink.Mapped proc s) (valid : ScalarLink.Valid s) (size : sig.length = 64)
    (r : ContextPad.CPU) (cpu : ∃ buf, r = DeployPadReturn.atCopy (sp a) s buf)
    (init : ScalarWords.load 8 (get (bytes m) (sp a+304) 64) = ChallengeProgram.ivWords)
    (read : PlatformMapped.readBlock a m = some block) (p : Point) :
    run s a m r sig p = (DeployPost.entered s a m).bind (projected proc s a b sig p) := by
  obtain ⟨out,_,final,perm,tag,_,_,go⟩ := DeployPadReturn.delivered img ok h room acc r cpu init read
  have same := DeployPadReturn.resumed img ok h room acc r cpu init read
  have call := (go (invoke s)).symm.trans same
  unfold run
  refine bindAt (saved img ok h) ?_
  refine (go (enter s a AffineLink.saved sig p)).trans ?_
  refine (enter_eq img ok room perm final mapped valid size tag p).trans ?_
  exact bindRight call

#print axioms after_eq

#print axioms enter_eq
#print axioms through
end Fastpq.Security.DeployWide
