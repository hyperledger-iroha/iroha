import FastpqDeployPadReturnStore

/-! Commit the compressor's four STPs to the process selected by the
caller. The first two paired vector loads read both halves of the result
before the verifier reuses the destination for scalar reduction. -/
namespace Fastpq.Security.DeployWide
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack get put sp)
open NoritoProof (Bytes)
open SignatureInput.Sha (State)
open DecoderRefinement (writeLE)
open PlatformProcess (bytes allow)
open DeployPadReturn (Access Space patch patch_allow patch_live)
open DeployService (Resident)
set_option maxRecDepth 24000
set_option maxHeartbeats 900000

/-- A permitted mapped write agrees with a byte update on the entire stack,
including addresses at which the process has no mapping. -/
theorem patch_bytes {m : Process} {p : Nat} {v : Bytes}
    (wr : allow m true p v.length = true) :
    bytes (patch m p v) = put (bytes m) p v := by
  funext i
  rw [bytes,patch]
  split
  · obtain ⟨c,hit,_⟩ := (PlatformProcess.allow_iff.mp wr).2 (i-p) (by omega)
    rw [show p+(i-p) = i by omega] at hit
    rw [hit]
    rfl
  · rw [WideStack.outside _ _ _ _ (by omega)]
    rfl

/-- One STP checks the whole 16-byte span and stores two native words. -/
def pair (m : Process) (p : Nat) (x y : UInt64) : Option Process := do
  guard (allow m true p 16)
  let n := patch m p (writeLE 8 x.toNat)
  return patch n (p+8) (writeLE 8 y.toNat)

/-- C105–108 store X11/X12, X13/X14, X16/X15 and finally X8/X9. -/
def write (m : Process) (p : Nat) (t : State) : Option Process := do
  let m ← pair m (p+16) t.c t.d
  let m ← pair m (p+32) t.e t.f
  let m ← pair m (p+48) t.g t.h
  pair m p t.a t.b

/-- V120 and V123 each read two 128-bit vector registers. -/
def reload (m : Process) (p : Nat) : Option State := do
  guard (allow m false p 32)
  guard (allow m false (p+32) 32)
  return ChallengeStack.reload (bytes m) p

variable {a : Caller} {s cache : Nat} {b d : Stack} {m : Process}

theorem storedPair (room : Space a s cache) (acc : Access a m)
    (h : Resident a s cache b m d) (p : Nat) (x y : UInt64)
    (lo : sp a-1696 ≤ p) (hi : p+16 ≤ sp a+641) :
    ∃ out, pair m p x y = some out ∧ Resident a s cache b out (ChallengeStack.pair d p x y) ∧
      Access a out ∧ bytes out = ChallengeStack.pair (bytes m) p x y := by
  have wr := acc true p 16 lo hi
  have lx := CompactFields.width 8 x.toNat
  have ly := CompactFields.width 8 y.toNat
  have first := patch_live room h p (writeLE 8 x.toNat) lo (by omega)
  have mid := acc.same (patch_allow m p (writeLE 8 x.toNat))
  have last := patch_live room first (p+8) (writeLE 8 y.toNat) (by omega) (by omega)
  have wx := acc true p (writeLE 8 x.toNat).length lo (by omega)
  have wy := mid true (p+8) (writeLE 8 y.toNat).length (by omega) (by omega)
  refine ⟨_,?_,last,mid.same (patch_allow _ _ _),?_⟩
  · simp only [pair,wr,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,Option.bind_some]
  · rw [patch_bytes wy,patch_bytes wx]
    rfl

theorem reload_eq (acc : Access a m) :
    reload m (sp a+304) = some (ChallengeStack.reload (bytes m) (sp a+304)) := by
  have lo := acc false (sp a+304) 32 (by omega) (by omega)
  have hi := acc false (sp a+304+32) 32 (by omega) (by omega)
  simp only [reload,lo,hi,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,Option.bind_some]

theorem written (room : Space a s cache) (acc : Access a m)
    (h : Resident a s cache b m d) (t : State) :
    ∃ out, write m (sp a+304) t = some out ∧
      Resident a s cache b out (ChallengeStack.store d (sp a+304) t) ∧ Access a out ∧
      bytes out = ChallengeStack.store (bytes m) (sp a+304) t ∧
      reload out (sp a+304) = some t := by
  obtain ⟨u,first,h1,a1,e1⟩ := storedPair room acc h (sp a+304+16) t.c t.d (by omega) (by omega)
  obtain ⟨v,second,h2,a2,e2⟩ := storedPair room a1 h1 (sp a+304+32) t.e t.f (by omega) (by omega)
  obtain ⟨w,third,h3,a3,e3⟩ := storedPair room a2 h2 (sp a+304+48) t.g t.h (by omega) (by omega)
  obtain ⟨out,last,h4,a4,e4⟩ := storedPair room a3 h3 (sp a+304) t.a t.b (by omega) (by omega)
  have same : bytes out = ChallengeStack.store (bytes m) (sp a+304) t := by
    rw [e4,e3,e2,e1]
    rfl
  refine ⟨out,?_,h4,a4,same,?_⟩
  · simp only [write,first,second,third,last,Option.bind_eq_bind,Option.bind_some]
  · rw [reload_eq a4,same,ChallengeStack.roundtrip]

/-- The signature scalar saved at SP is below every compressor store. -/
theorem retained {out : Process} {t : State}
    (same : bytes out = ChallengeStack.store (bytes m) (sp a+304) t) :
    get (bytes out) (sp a) 32 = get (bytes m) (sp a) 32 := by
  rw [same]
  unfold ChallengeStack.store ChallengeStack.pair
  dsimp only
  repeat rw [AffineFrame.apart _ _ _ _ _ (.inl (by omega))]

#print axioms patch_bytes
#print axioms storedPair
#print axioms reload_eq
#print axioms written
#print axioms retained
end Fastpq.Security.DeployWide
