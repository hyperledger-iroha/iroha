import FastpqPlatformResident
import FastpqPlatformTrace
import FastpqSignatureExit

/-! The library reads three 32-byte slices in the caller's address space.
The key encoding lies above the inner stack pointer after the constructor
copies it into the wrapper. Only the first half of the signature is read. -/
namespace Fastpq.Security.PlatformSlices
open IteratorMapping (Process Completion)
open ScalarMachine (Caller)
open PlatformBorrow (sigPtr keyPtr msgPtr)
open WideStack (sp)
open ImportLoader (Valid platform)
open ImportFrames (Space)
set_option maxRecDepth 16384
set_option maxHeartbeats 200000

def Public (a : Caller) (p : Nat) : Prop :=
  (sigPtr a ≤ p ∧ p < sigPtr a+32) ∨
  (keyPtr a ≤ p ∧ p < keyPtr a+32) ∨
  (msgPtr a ≤ p ∧ p < msgPtr a+32)

instance (a : Caller) (p : Nat) : Decidable (Public a p) := by
  unfold Public
  infer_instance

def Live (a : Caller) (p : Nat) : Prop :=
  (sp a ≤ p ∧ p < sp a+512) ∨ Public a p

def Ready (a : Caller) (slide : Nat) : Prop :=
  ∀ p, Live a p → (p < slide+ScalarLink.base ∨ slide+0x101de4000 ≤ p) ∧
    (p < a.sp-1344 ∨ sp a ≤ p)

def Away (a : Caller) (cache : Nat) : Prop :=
  ∀ p, Public a p → p < platform cache ∨ platform cache+0x9554 ≤ p

def home (a : Caller) (s : WideStack.Stack) (prior : Process) : Process := fun p =>
  if Public a p then some ⟨s p,3,none⟩ else prior p

def normalized :=
  BorrowedKey.inner SignatureExit.outer (by change 2848 ≤ 65536; decide) (fun _ => 0)

private theorem bounds {p : Nat} (h : Public normalized p) :
    p < 65248-1344 ∨ (64384 ≤ p ∧ p < 65536) := by
  change (8192 ≤ p ∧ p < 8192+32) ∨ (65440 ≤ p ∧ p < 65440+32) ∨
    (12288 ≤ p ∧ p < 12288+32) at h
  omega

theorem ready : Ready normalized 16384 := by
  intro p live
  change (p < 16384+0x100000000 ∨ 16384+0x101de4000 ≤ p) ∧
    (p < 65248-1344 ∨ 64384 ≤ p)
  rcases live with frame | arg
  · change 64384 ≤ p ∧ p < 64384+512 at frame
    omega
  · have := bounds arg
    omega

theorem away : Away normalized 0 := by
  intro p arg
  have := bounds arg
  left
  change p < 0x1855e7000
  omega

theorem placed (s : WideStack.Stack) (prior : Process) (rest : Completion)
    {a : Caller} {slide cache p : Nat} (v : Valid slide cache) (space : Space a slide)
    (ok : Ready a slide) (lib : Away a cache) (live : Live a p) :
    ImportFrames.place a s (PlatformLink.install (home a s prior) cache) rest slide p =
      some ⟨s p,3,none⟩ := by
  have gap := (ok p live).1
  rcases live with frame | arg
  · apply PlatformResident.placed _ _ _ v space
    have := space.1
    unfold sp at *
    omega
  · by_cases inside : a.sp-2560 ≤ p ∧ p < a.sp
    · exact ImportFrames.stackByte s _ rest v.exec space inside
    rw [PlatformResident.outside _ _ _ v (by omega) gap (lib p arg)]
    simp only [home,arg,↓reduceIte]

end Fastpq.Security.PlatformSlices
