import FastpqPlatformUnified
import FastpqPlatformGate

/-! The process that enters the seven calls also supplies the block
read by the compressor. The proof covers each completion of the captured
image, both mutable import slots and all live caller bytes. The initial
placement maps the transferred argument slices explicitly. -/
namespace Fastpq.Security.PlatformMapped
open IteratorMapping (Process Completion)
open ScalarMachine (Caller)
open ImportMemory (Memory)
open ImportDispatch (Separate view)
open ImportLoader (Valid)
open ImportFrames (Space Apart)
open ImportBinder (Bank)
open ImportSchedule (Registers)
open PlatformSlices (Ready Away home)
open PlatformProcess (bytes allow)
open PlatformTrace (jobs)
open PlatformAccess (Stored)
open PlatformBorrow (block output)
open NoritoProof (Bytes)
open WideStack (sp)
set_option maxRecDepth 16384
set_option maxHeartbeats 540000
noncomputable section

def initial (a : Caller) (s : Memory) (prior : Process) (rest : Completion)
    (slide cache : Nat) : Process :=
  PlatformGate.place a s (home a s prior) rest slide cache

def execute (a : Caller) (m : Process) (rest : Completion) (slide cache : Nat)
    (regs : Nat → Bank) (buf sig key msg : Bytes) (r : Registers) : Option Process := do
  let js ← PlatformTrace.logged a regs (ChallengeLink.ivBytes.map Nat.toUInt8) buf 0 sig key msg r
  let loaded ← ImportLoader.load rest m slide cache
  PlatformUnified.run slide cache (sp a) loaded js

def readBlock (a : Caller) (m : Process) : Option Bytes :=
  if allow m false (sp a+368) 128 then some (ImportMemory.read (bytes m) (sp a+368) 128)
  else none

structure Receipt (a : Caller) (m : Process) (rest : Completion) (slide cache : Nat)
    (data : Memory) (regs : Nat → Bank) (sig key msg : Bytes) (t : Process) : Prop where
  code : GuardDalekLink.Mapped t slide
  platform : PlatformLink.Mapped t cache
  slots : ImportLink.Slots t slide (ImportDispatch.table cache (fun _ => true))
  binder : ContextLink.read64 t (slide+ImportBind.got) = some (ImportLoader.dyld cache+0x3a10)
  executed : ∀ buf r, execute a m rest slide cache regs buf sig key msg r = some t
  stored : Stored a t (output a data)
  padded : readBlock a t = some (SignatureInput.Sha.pad (sig.take 32 ++ key ++ msg))
  consumed : ∃ b state, readBlock a t = some b ∧
    ChallengeInputs.entered t slide a data = some (b,state) ∧
    ChallengeInputs.Receipt a data sig key msg b state

variable {a : Caller} {data : Memory} {sig key msg : Bytes} {slide cache : Nat}

theorem read {t : Process} (fit : sp a+512 < 2^64) (h : Stored a t (output a data)) :
    readBlock a t = some (block a data) := by
  have live : ∀ i, i < 128 → PlatformSlices.Live a (sp a+368+i) :=
    fun _ _ => .inl (by omega)
  rw [readBlock,PlatformAccess.grant h false (by omega) live]
  simp only [↓reduceIte]
  apply congrArg some
  unfold PlatformBorrow.block ImportMemory.read
  apply List.map_congr_left
  intro i hi
  exact PlatformProcess.bytes_at (h _ (live i (List.mem_range.mp hi)))

theorem published (a : Caller) (regs : Nat → Bank) :
    ImportHistory.seen ImportHistory.fresh ((jobs a regs).map PlatformExec.call) =
      fun _ => true := by
  funext k
  cases k <;> rfl

private theorem bindPair {α β γ : Type} (f : α → β → Option γ)
    {x : Option α} {y : Option β} {u v} (first : x = some u) (second : y = some v) :
    (do let i ← x; let j ← y; f i j) = f u v := by
  rw [first,second]
  rfl

private theorem launched (m : Process) (rest : Completion) (v : Valid slide cache)
    (h : ChallengeInputs.Borrow a data sig key msg) (regs : Nat → Bank)
    (buf : Bytes) (r : Registers) :
    execute a m rest slide cache regs buf sig key msg r =
      PlatformUnified.run slide cache (sp a) (view m slide cache rest ImportHistory.fresh)
        (jobs a regs) := by
  have start : ImportLoader.load rest m slide cache =
      some (view m slide cache rest ImportHistory.fresh) := ImportLoader.loaded rest m v
  exact bindPair (fun js t => PlatformUnified.run slide cache (sp a) t js)
    (PlatformTrace.emitted h regs _ _ _ _) start

private theorem loaded (prior : Process) (rest : Completion) (v : Valid slide cache)
    (sep : Separate slide cache) (space : Space a slide) (apart : ImportFrames.Apart a cache)
    (ok : Ready a slide) (lib : Away a cache)
    (data : Memory) :
    PlatformCoherence.Resident a slide cache (initial a data prior rest slide cache) data :=
    ⟨ImportFrames.executable _ _ _ _ v.exec,PlatformKeep.placed data _ rest v sep apart,
     fun _ live => PlatformSlices.placed data prior rest v space ok lib live,
     ImportFrames.ready data _ rest v.exec space⟩

private theorem result (m u : Process) (rest : Completion) (v : Valid slide cache)
    (sep : Separate slide cache) (ok : Ready a slide)
    (h : ChallengeInputs.Borrow a data sig key msg) (regs : Nat → Bank)
    (last : PlatformCoherence.Resident a slide cache u (output a data))
    (steps : PlatformUnified.run slide cache (sp a) (view m slide cache rest ImportHistory.fresh)
        (jobs a regs) = some (view u slide cache rest (fun _ => true))) :
    ∃ t, Receipt a m rest slide cache data regs sig key msg t := by
  have regions := PlatformBorrow.regions h
  let t := view u slide cache rest (fun _ => true)
  have code : GuardDalekLink.Mapped t slide := ImportStack.mapped last.code _ _ _
  have stored : Stored a t (output a data) := PlatformCoherence.visible ok last.data _ _ _
  have result := read regions.frame stored
  obtain ⟨state,entered,receipt⟩ :=
    PlatformBorrow.entered (ImportLink.context code.1.1.1.1) v.exec h
  refine ⟨t,code,PlatformKeep.view last.host sep rest _,ImportLoader.slots last.code v _ _,
    ImportLoader.read _ v _ _,?_,stored,result.trans (congrArg some receipt.padded),
    block a data,state,result,entered,receipt⟩
  intro buf r
  exact (launched m rest v h regs buf r).trans steps

theorem complete (m : Process) (rest : Completion) (v : Valid slide cache)
    (sep : Separate slide cache) (space : Space a slide) (ok : Ready a slide)
    (h : ChallengeInputs.Borrow a data sig key msg) (regs : Nat → Bank)
    (resident : PlatformCoherence.Resident a slide cache m data) :
    ∃ t, Receipt a m rest slide cache data regs sig key msg t := by
  have regions := PlatformBorrow.regions h
  have all : ∀ j ∈ jobs a regs, j.sp = ImportFrames.frame a j.site ∧ PlatformExec.Safe j ∧
      PlatformLocal.Accessible a j := by
    intro j hj
    refine ⟨?_,PlatformTrace.safe regs regions j hj,PlatformLocal.accessible a regs j hj⟩
    simp only [jobs,List.mem_cons,List.not_mem_nil,or_false] at hj
    rcases hj with rfl|rfl|rfl|rfl|rfl|rfl|rfl <;> rfl
  obtain ⟨u,last,steps⟩ := PlatformUnified.followed resident ok v sep space regions.frame
    rest ImportHistory.fresh _ all
  rw [PlatformTrace.effect] at last
  rw [published] at steps
  exact result m u rest v sep ok h regs last steps

theorem reached (prior : Process) (rest : Completion) (v : Valid slide cache)
    (sep : Separate slide cache) (space : Space a slide) (apart : ImportFrames.Apart a cache)
    (ok : Ready a slide) (lib : Away a cache)
    (h : ChallengeInputs.Borrow a data sig key msg) (regs : Nat → Bank) :
    ∃ t, Receipt a (initial a data prior rest slide cache) rest slide cache data regs sig key msg t := by
  exact complete _ rest v sep space ok h regs (loaded prior rest v sep space apart ok lib data)

end
end Fastpq.Security.PlatformMapped
