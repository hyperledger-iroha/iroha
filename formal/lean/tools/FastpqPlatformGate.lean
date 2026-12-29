import FastpqPlatformTrace
import FastpqGuardEntry

/-! The transferred key, signature and digest supply both the verifier
and the seven calls. The code projection begins with fresh slots and
executes the platform bodies from the addresses that dispatch returns. -/
namespace Fastpq.Security.PlatformGate
open ScalarMachine (Caller)
open IteratorMapping (Process Completion)
open ImportBinder (Bank)
open ImportLoader (Valid)
open ImportDispatch (Separate)
open ImportFrames (Space Apart)
open PlatformTrace (jobs)
open ImportMemory (Memory)
open ImportSchedule (Registers)
open NoritoProof (Bytes)
open WideStack (sp)
set_option maxRecDepth 16384
set_option maxHeartbeats 400000
noncomputable section

def place (a : Caller) (s : Memory) (prior : Process) (rest : Completion) (slide cache : Nat) :=
  ImportFrames.place a s (PlatformLink.install prior cache) rest slide

def execute (a : Caller) (m : Process) (rest : Completion) (slide cache : Nat)
    (data : Memory) (reg : Nat → Bank) (buf sig key msg : Bytes) (r : Registers) :=
  (PlatformTrace.logged a reg (ChallengeLink.ivBytes.map Nat.toUInt8) buf 0 sig key msg r).bind
    fun js => PlatformExec.start rest m slide cache (sp a) data js

structure Receipt (a : Caller) (m : Process) (rest : Completion) (slide cache : Nat)
    (data : Memory) (reg : Nat → Bank) (sig key msg : Bytes) (t : Process) : Prop where
  code : GuardDalekLink.Mapped t slide
  platform : PlatformLink.Mapped t cache
  calls : ImportHistory.start rest m slide cache ((jobs a reg).map PlatformExec.call) =
    some (t,ImportHistory.targets cache ((jobs a reg).map PlatformExec.call))
  executed : ∀ buf r, execute a m rest slide cache data reg buf sig key msg r =
    some (t,PlatformBorrow.output a data)
  block : PlatformBorrow.block a data = SignatureInput.Sha.pad (sig.take 32 ++ key ++ msg)
  entered : ∃ state, ChallengeInputs.entered t slide a data =
    some (PlatformBorrow.block a data,state) ∧
    ChallengeInputs.Receipt a data sig key msg (PlatformBorrow.block a data) state

variable {a : Caller} {slide cache : Nat} {sig key msg : Bytes} {data : Memory}

private theorem stacks (s : Memory) (prior : Process) (rest : Completion) (v : Valid slide cache)
    (space : Space a slide) (reg : Nat → Bank) :
    ImportHistory.Stacks (place a s prior rest slide cache) slide
      ((jobs a reg).map PlatformExec.call) := by
  intro c mem
  obtain ⟨j,h,rfl⟩ := List.mem_map.mp mem
  have exactSP : j.sp = ImportFrames.frame a j.site := by
    simp only [jobs,List.mem_cons,List.not_mem_nil,or_false] at h
    rcases h with rfl|rfl|rfl|rfl|rfl|rfl|rfl <;> rfl
  change ImportStack.Stack _ _ j.sp
  rw [exactSP]
  exact ImportFrames.ready s _ rest v.exec space _

theorem reached (s : Memory) (prior : Process) (rest : Completion) (v : Valid slide cache)
    (sep : Separate slide cache) (space : Space a slide) (apart : ImportFrames.Apart a cache)
    (h : ChallengeInputs.Borrow a data sig key msg) (reg : Nat → Bank) :
    ∃ t, Receipt a (place a s prior rest slide cache) rest slide cache data reg sig key msg t := by
  let m := place a s prior rest slide cache
  have image : GuardDalekLink.Mapped m slide := ImportFrames.executable _ _ _ _ v.exec
  have host := PlatformKeep.placed s prior rest v sep apart
  obtain ⟨t,lib,code,trace,done⟩ := PlatformExec.followed image host v sep rest (sp a) data
    (jobs a reg) ImportHistory.fresh (stacks s prior rest v space reg)
    (PlatformTrace.safe reg (PlatformBorrow.regions h))
  refine ⟨t,code,lib,?_,?_,(PlatformBorrow.physical h).1,
    PlatformBorrow.entered (ImportLink.context code.1.1.1.1) v.exec h⟩
  · rw [ImportHistory.start,ImportLoader.loaded rest _ v,Option.bind_some]
    exact trace
  · intro buf r
    rw [execute,PlatformTrace.emitted h,Option.bind_some,PlatformExec.start,
      ImportLoader.loaded rest _ v,Option.bind_some]
    rw [PlatformTrace.effect] at done
    exact done

def inner (outer : Caller) (deep : 2848 ≤ outer.sp) (other : Nat → UInt64) :=
  BorrowedKey.inner outer deep other

/-- The constructor runs on the stack returned by public-key validation.
Its successful output supplies the bytes and the pointer used by memcpy. -/
def Signed (sig key : Bytes) (hash : SourceAdmission.Hash) : Prop :=
  ∀ (outer : Caller) (s : Memory) (b : KeyMachine.Before outer s sig key hash.toList)
    (other : Nat → UInt64) (slide cache : Nat),
    let a := inner outer b.depth other
    Valid slide cache → Separate slide cache → Space a slide → ImportFrames.Apart a cache →
    ∀ (prior : Process) (rest : Completion) (reg : Nat → Bank) (e : GuardBuffer.Effects),
      let start := GuardInvoke.memory e slide outer s key
      ∃ t k, KeyMachine.execute t slide outer start = some k ∧
        Receipt a (place a s prior rest slide cache) rest slide cache
          (BorrowedKey.transferred outer start k) reg sig key hash.toList t ∧
        ∀ scratch lr, GuardEntry.entry t slide e outer b.depth s scratch other lr = true

theorem signed {hash : SourceAdmission.Hash} {p} (point : SignatureInput.decodePoint key = some p)
    (valid : SignatureInput.verifyEd key hash sig = true) : Signed sig key hash := by
  intro outer s b other slide cache a v sep space apart prior rest reg e start
  have image : GuardDalekLink.Mapped (place a s prior rest slide cache) slide :=
    ImportFrames.executable _ _ _ _ v.exec
  obtain ⟨k,built,input⟩ := KeyMachine.supplies image.1.1 v.exec point (GuardInvoke.retained e slide b)
  have borrowed : ChallengeInputs.Borrow a (BorrowedKey.transferred outer start k) sig key hash.toList :=
    (BorrowedKey.handed input other).borrow
  obtain ⟨t,receipt⟩ := reached s prior rest v sep space apart borrowed reg
  refine ⟨t,k,?_,receipt,fun scratch lr =>
    (GuardEntry.fromInput receipt.code v.exec e b scratch other lr).trans valid⟩
  rw [KeyMachine.execute,BorrowedLink.constructorCode image.1.1 v.exec] at built
  rw [KeyMachine.execute,BorrowedLink.constructorCode receipt.code.1.1 v.exec]
  exact built

end
end Fastpq.Security.PlatformGate
