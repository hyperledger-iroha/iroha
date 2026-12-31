import FastpqDeployCompressFetch
import FastpqDeployCompressBody

/-! Connect the padding return to a single compressor call in the same
process. The continuation can read the chaining state from the four
mapped output pairs and the caller's X27 from the final stack load.
The arithmetic projection supplies just the live words at round edges.
Only the twelve saved registers are returned here. -/
namespace Fastpq.Security.DeployCompress
open IteratorMapping (Process)
open PlatformProcess (bytes)
open ScalarMachine (Caller)
open DeployService (Resident)
open DeployPadReturn (Access Space Request link)
open WideStack (Stack sp get)
open GuardSave (Bank set)
open NoritoProof (Bytes)
open SignatureInput
set_option maxRecDepth 30000
set_option maxHeartbeats 330000

structure Result where
  before : Process
  mem : Process
  sp : Nat
  restored : Saved
  block : Bytes
  state : Sha.State

def Result.x27 (z : Result) := z.restored.x28_27.2
def Result.x28 (z : Result) := z.restored.x28_27.1
def Result.pc (z : Result) := z.restored.fp_lr.2.toNat

def execute (m : Process) (base : Nat) (req : Request) (reg : Bank) : Option Result := do
  let (ws,ks) ← core m req.target
  let r := set reg 30 req.link.toUInt64
  let savedAt ← enter ws m base r
  let (iv,block) ← inputs savedAt req
  let (before,state) ← body ws savedAt (base-224) iv block ks
  let out ← DeployWide.write before req.dst state
  let (top,restored) ← leave ws out (base-224)
  return ⟨before,out,top,restored,block,state⟩

def run (s : Nat) (m : Process) (base pc x21 : Nat) (reg : Bank) : Option Result :=
  if pc = link s then
    ((DeployPadReturn.callerWords m pc).bind (DeployPadReturn.select m base pc x21)).bind
      (fun req => execute m base req reg)
  else none

structure Correct (a : Caller) (s cache : Nat) (b : Stack) (m : Process)
    (block : Bytes) (reg : Bank) (z : Result) : Prop where
  frame : Effect a s cache b m z.before (sp a-224) (sp a)
  final : Effect a s cache b z.before z.mem (sp a+304) (sp a+368)
  schedule : ring z.before (sp a-224) = (working Sha.iv block Sha.constants).block
  stores : DeployWide.write z.before (sp a+304) z.state = some z.mem
  reload : DeployWide.reload z.mem (sp a+304) = some z.state
  source : z.block = block
  projected : DeployPadReturn.compress m s (DeployWide.request a s) = some (block,z.state)
  reads : rows z.mem (sp a-224) = z.restored
  registers : z.restored = saved (set reg 30 (s+DeployReloc.entry+4*120).toUInt64)
  pc : z.pc = s+DeployReloc.entry+4*120
  stack : z.sp = sp a
  x27 : z.x27 = reg 27
  x28 : z.x28 = reg 28

variable {a : Caller} {disk b d : Stack} {height s cache : Nat} {m : Process} {block : Bytes}

private theorem assembled {base : Nat} {req : Request} {reg : Bank} {ws : List Nat}
    {ks : List UInt64} {t v out : Process} {iv x : Sha.State} {ret : Saved}
    (code : core m req.target = some (ws,ks))
    (first : enter ws m base (set reg 30 req.link.toUInt64) = some t)
    (args : inputs t req = some (iv,block))
    (steps : body ws t (base-224) iv block ks = some (v,x))
    (stores : DeployWide.write v req.dst x = some out)
    (last : leave ws out (base-224) = some (base,ret)) :
    execute m base req reg = some ⟨v,out,base,ret,block,x⟩ := by
  unfold execute
  refine DeployWide.bindAt code ?_
  refine DeployWide.bindAt first ?_
  refine DeployWide.bindAt args ?_
  refine DeployWide.bindAt steps ?_
  refine DeployWide.bindAt stores ?_
  refine DeployWide.bindAt last ?_
  rfl

private theorem sameState (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (acc : Access a m)
    (live : Resident a s cache b m d)
    (data : get (bytes m) (sp a+513) 128 = block)
    (seed : ScalarWords.load 8 (get (bytes m) (sp a+304) 64) = ChallengeProgram.ivWords)
    {x : Sha.State}
    (arithmetic : CompressMachine.execute CompressCode.text Sha.iv block Sha.constants = some x) :
    DeployPadReturn.compress m s (DeployWide.request a s) = some (block,x) := by
  have src := acc false (sp a+513) 128 (by omega) (by omega)
  have dst := acc false (sp a+304) 64 (by omega) (by omega)
  have eq := DeployPadReturn.compress_eq img ok live (DeployWide.request a s) rfl rfl src dst data seed
  exact eq.trans (congrArg (Option.map (Prod.mk block)) arithmetic)

theorem execute_eq (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (room : Space a s cache)
    (acc : Access a m) (live : Resident a s cache b m d)
    (data : get (bytes m) (sp a+513) 128 = block)
    (seed : ScalarWords.load 8 (get (bytes m) (sp a+304) 64) = ChallengeProgram.ivWords)
    (reg : Bank) :
    ∃ z, execute m (sp a) (DeployWide.request a s) reg = some z ∧
      Correct a s cache b m block reg z := by
  let req := DeployWide.request a s
  let r := set reg 30 req.link.toUInt64
  have low := room.low
  have width : block.length = 128 := by rw [← data]; simp [WideStack.get]
  obtain ⟨t,start,init,rowsAt⟩ := enter_eq room acc live r
  have src : get (bytes t) (sp a+513) 128 = block := (init.read (sp a+513) 128 (by omega)).trans data
  have dst : ScalarWords.load 8 (get (bytes t) (sp a+304) 64) = ChallengeProgram.ivWords := by
    rw [init.read _ _ (by omega),seed]
  have args : inputs t req = some (Sha.iv,block) := inputs_eq init.acc src dst
  obtain ⟨_,lt⟩ := init.live
  obtain ⟨v,steps,frame,schedule,arithmetic⟩ :=
    body_eq room init.acc lt Sha.iv block Sha.constants width rfl
  generalize sum Sha.iv block Sha.constants = x at steps arithmetic
  obtain ⟨_,lv⟩ := frame.live
  obtain ⟨out,stores,final,rd⟩ := write_eq room frame.acc lv x
  have preserved : rows out (sp a-224) = saved r := by
    rw [final.kept (by omega),frame.kept (by omega),rowsAt]
  have finish : leave CompressCode.text out (sp a-224) = some (sp a,saved r) := by
    rw [leave_eq room final.acc,preserved]
  have code : core m req.target = some (CompressCode.text,Sha.constants) := core_eq img ok live
  have joined := assembled (reg:=reg) (base:=sp a) (req:=req) code start args steps stores finish
  have frameAll : Effect a s cache b m v (sp a-224) (sp a) := by
    refine ⟨frame.live,frame.acc,?_⟩
    intro i hi
    exact (frame.outside i (by omega)).trans (init.outside i (by omega))
  have fits : s+0x118d08000 ≤ 2^64 := img.layout.fits
  have lr : (s+DeployReloc.entry+4*120).toUInt64.toNat = s+DeployReloc.entry+4*120 :=
    GuardPowerBytes.repr (by unfold DeployReloc.entry; omega)
  have same := sameState img ok acc live data seed arithmetic
  exact ⟨_,joined,frameAll,final,schedule,stores,rd,rfl,same,preserved,rfl,lr,rfl,rfl,rfl⟩

theorem run_eq (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (room : Space a s cache)
    (acc : Access a m) (live : Resident a s cache b m d)
    (tag : bytes m (sp a+512) = 0)
    (data : get (bytes m) (sp a+513) 128 = block)
    (seed : ScalarWords.load 8 (get (bytes m) (sp a+304) 64) = ChallengeProgram.ivWords)
    (reg : Bank) :
    ∃ z, run s m (sp a) (link s) (sp a+512) reg = some z ∧
      Correct a s cache b m block reg z := by
  have req := DeployPadReturn.selected img.layout.fits room.room
    (acc false (sp a+512) 1 (by omega) (by omega))
  simp only [tag,↓reduceIte] at req
  obtain ⟨z,exec,result⟩ := execute_eq img ok room acc live data seed reg
  refine ⟨z,?_,result⟩
  rw [run,DeployStrictExit.selected rfl,link,DeployPadReturn.callerWords_eq img ok live,
    Option.bind_some,req,Option.bind_some]
  exact exec

#print axioms execute_eq
#print axioms run_eq
end Fastpq.Security.DeployCompress
