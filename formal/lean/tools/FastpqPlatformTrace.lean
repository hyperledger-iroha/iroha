import FastpqPlatformExec
import FastpqPlatformArguments

/-! Convert the argument and branch logs into absolute call records.
Offsets for the first five calls are relative to the update context
and the respective source. Padding uses its own stack pointer. -/
namespace Fastpq.Security.PlatformTrace
open PlatformExec (Job call Safe applyJob)
open PlatformArguments (Triple)
open PlatformBorrow (sigPtr keyPtr msgPtr Regions Apart)
open PlatformCPU (limit)
open ImportMemory (Memory)
open ImportSchedule (Registers)
open NoritoProof (Bytes)
open ImportCalls (Site)
open ImportBinder (Bank)
open ImportFrames (frame)
open ScalarMachine (Caller)
open WideStack (sp)
set_option maxRecDepth 16384
set_option maxHeartbeats 450000
noncomputable section

def make (a : Caller) (reg : Nat → Bank) (i : Nat) (site : Site) (d p n : Nat) : Job :=
  ⟨site,frame a site,d,p,n,reg i⟩

def source (a : Caller) : Nat → Nat
  | 0 => sigPtr a
  | 1 | 2 => keyPtr a
  | _ => msgPtr a

def absolute (a : Caller) (reg : Nat → Bank) (i : Nat) (site : Site) (x : Triple) :=
  match site with
  | .first | .next =>
    let p := source a i+x.2.1
    make a reg i site (sp a+96+x.1) (if x.2.2 = 0 then p%limit else p) x.2.2
  | .clear => make a reg i site (frame a site+x.1) 0 x.2.1
  | .trailer => make a reg i site (frame a site+x.1) (frame a site+x.2.1) x.2.2

def collect (a : Caller) (reg : Nat → Bank) (events args : List Triple) :
    Option (List Job) := do
  let sites ← events.mapM ImportSchedule.identify
  guard (sites.length = args.length)
  return (sites.zip args).zipIdx.map fun ((site,x),i) => absolute a reg i site x

def logged (a : Caller) (reg : Nat → Bank) (iv buf : Bytes) (count : UInt64)
    (sig key msg : Bytes) (regs : Registers) :=
  (PlatformArguments.traced iv buf count (sig.take 32) key msg
    (DecoderRefinement.writeLE 16 768).reverse regs).bind fun x => collect a reg x.1.2 x.2

def jobs (a : Caller) (reg : Nat → Bank) :=
  let d := sp a+160
  let t := sp a+368
  [make a reg 0 .next d (sigPtr a) 32,
   make a reg 1 .first (d+32) (keyPtr a) 32,
   make a reg 2 .next d ((keyPtr a+32)%limit) 0,
   make a reg 3 .first (d+64) (msgPtr a) 32,
   make a reg 4 .next d ((msgPtr a+32)%limit) 0,
   make a reg 5 .clear (t+97) 0 15,
   make a reg 6 .trailer (t+112) (sp a+32) 16]

variable {a : Caller} {s : Memory} {sig key msg : Bytes}

theorem addresses (reg : Nat → Bank) (room : 1344 ≤ a.sp) :
    collect a reg (ImportSchedule.sites.map ImportSchedule.event) PlatformArguments.rawArgs =
      some (jobs a reg) := by
  have room' : 464 ≤ sp a := by unfold sp; omega
  have adjust (k : Nat) : sp a-464 + (464+k) = sp a+k := by
    rw [← Nat.add_assoc,Nat.sub_add_cancel room']
  have p : frame a .clear + (ContextPad.buffer+97) = sp a+368+97 :=
    (adjust (368+97)).trans (Nat.add_assoc _ _ _).symm
  have q : frame a .trailer + (ContextPad.buffer+112) = sp a+368+112 :=
    (adjust (368+112)).trans (Nat.add_assoc _ _ _).symm
  have u : frame a .trailer + ContextPad.trailer = sp a+32 := adjust 32
  rw [collect,ImportSchedule.identifyAll]
  simp only [Option.bind_eq_bind,Option.bind_some,guard,
    show ImportSchedule.sites.length = PlatformArguments.rawArgs.length by rfl,
    ↓reduceIte,Option.pure_def]
  have indexed : (ImportSchedule.sites.zip PlatformArguments.rawArgs).zipIdx =
      [((Site.next,(64,0,32)),0),((Site.first,(96,0,32)),1),((Site.next,(64,32,0)),2),
       ((Site.first,(128,0,32)),3),((Site.next,(64,32,0)),4),
       ((Site.clear,(ContextPad.buffer+97,15,16)),5),
       ((Site.trailer,(ContextPad.buffer+112,ContextPad.trailer,16)),6)] := by rfl
  rw [indexed]
  simp only [List.map_cons,List.map_nil,absolute,source,Nat.add_zero,↓reduceIte,p,q,u,
    show ¬32 = (0 : Nat) by decide,jobs,Nat.add_assoc,Nat.reduceAdd]

theorem emitted (b : ChallengeInputs.Borrow a s sig key msg) (reg : Nat → Bank)
    (iv buf : Bytes) (count : UInt64) (regs : Registers) :
    logged a reg iv buf count sig key msg regs = some (jobs a reg) := by
  obtain ⟨out,h⟩ := PlatformArguments.raw iv buf count (sig.take 32) key msg
    (DecoderRefinement.writeLE 16 768).reverse regs
    (by rw [← b.signature];simp [WideStack.get]) (by rw [← b.encoded];simp [WideStack.get])
    (by rw [← b.message];simp [WideStack.get]) (by rfl)
  rw [logged,h,Option.bind_some]
  exact addresses reg b.room

theorem safe (reg : Nat → Bank) (h : Regions a) : ∀ j ∈ jobs a reg, Safe j := by
  obtain ⟨hf,hr,hk,hm,sr,sk,sm⟩ := h
  unfold PlatformBorrow.Apart at sr sk sm
  have key := Nat.mod_lt (keyPtr a+32) (by decide : 0 < limit)
  have message := Nat.mod_lt (msgPtr a+32) (by decide : 0 < limit)
  simp only [jobs,List.mem_cons,List.not_mem_nil,or_false]
  intro j hj
  rcases hj with rfl|rfl|rfl|rfl|rfl|rfl|rfl <;>
    simp only [Safe,make,ImportCalls.symbol,limit] <;> unfold limit at key message <;> omega

theorem effect (a : Caller) (s : Memory) (reg : Nat → Bank) :
    (jobs a reg).foldl (applyJob (sp a)) s = PlatformBorrow.output a s := by rfl

end
end Fastpq.Security.PlatformTrace
