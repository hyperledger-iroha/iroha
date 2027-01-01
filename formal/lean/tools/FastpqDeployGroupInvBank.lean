import FastpqInvColumns
import FastpqGroupWords

/-! Convert the four inversion slots back to the live stack bank. The
two signed quantities use balanced 256-bit representatives. Reloading
their low words suffices for the next packed register batch. -/
namespace Fastpq.Security.DeployGroup.Inversion
open InvColumns (Bank State Slots stack zeroBank slots updateRun advance)
open InvOperands (Words Fits unpack load loaded)
open InvLoop (Frame)
set_option maxRecDepth 16384
set_option maxHeartbeats 900000

def frameBank (a : Frame) := stack zeroBank a.s.f a.s.g a.u a.v

private theorem lane {b c : Bank} {p off : Nat}
    (same : InvColumns.read b p = InvColumns.read c p)
    (atWord : off = p ∨ off = p+8 ∨ off = p+16 ∨ off = p+24) : b off = c off := by
  rcases atWord with rfl | rfl | rfl | rfl
  · exact congrArg Words.w0 same
  · exact congrArg Words.w1 same
  · exact congrArg Words.w2 same
  · exact congrArg Words.w3 same

theorem slot_eq (b c : Bank) (same : slots b = slots c) {off : Nat}
    (aligned : off % 8 = 0) (small : off < 128) : b off = c off := by
  by_cases f : off < 32
  · exact lane (p:=0) (congrArg Slots.f same) (by omega)
  by_cases g : off < 64
  · exact lane (p:=32) (congrArg Slots.g same) (by omega)
  by_cases u : off < 96
  · exact lane (p:=64) (congrArg Slots.u same) (by omega)
  exact lane (p:=96) (congrArg Slots.v same) (by omega)

private theorem unique {w v : Words} (hw : Fits w) (hv : Fits v)
    (eq : unpack w = unpack v) : w = v := by
  cases w
  cases v
  simp only [Fits,unpack,Words.mk.injEq] at hw hv eq ⊢
  omega

private theorem reload {w : Words} (fit : Fits w) : load (unpack w) = w := by
  apply unique (loaded _).1 fit
  rw [(loaded _).2]
  unfold unpack
  unfold Fits at fit
  omega

private theorem signed {w : Words} (fit : Fits w) :
    load ((unpack w).bmod (2^256)) = w := by
  apply unique (loaded _).1 fit
  rw [(loaded _).2]
  change (unpack w).bmod (2^256) % (↑((2:Nat)^256) : Int) = _
  rw [Int.bmod_emod]
  exact (loaded (unpack w)).2.symm.trans (congrArg unpack (reload fit))

private theorem frame_slots (d : Int) (t : Slots) (f : Fits t.f) (g : Fits t.g)
    (u : Fits t.u) (v : Fits t.v) : slots (frameBank (InvColumns.frame d t)) = t := by
  change Slots.mk (load ((unpack t.f).bmod (2^256))) (load ((unpack t.g).bmod (2^256)))
    (load (unpack t.u)) (load (unpack t.v)) = t
  rw [signed f,signed g,reload u,reload v]

/-- No restrictions on incoming signed integers, carry or dead registers.
The four updated fields fit because the machine forms them with EXTR or load. -/
theorem advanced (a : Frame) (s : State) (dead : Bank) :
    let t := InvCombine.batch a.s
    let u := updateRun s dead t.2 a.s.f a.s.g a.u a.v
    slots u.sp = slots (frameBank (advance s dead a)) := by
  dsimp only [advance,InvColumns.spill]
  rw [InvColumns.rows]
  exact (frame_slots _ _ (InvExtract.fits _) (InvExtract.fits _) (loaded _).1 (loaded _).1).symm

def asWords (x : GroupScan.Field) : Words := ⟨x.1.1,x.1.2,x.2.1,x.2.2⟩

theorem asWords_eq {x : GroupScan.Field} (fit : GroupWords.Fits x) :
    asWords x = load (GroupScan.unpack x) := by
  simp only [asWords,GroupWords.Fits,GroupScan.unpack,load,Words.mk.injEq] at fit ⊢
  omega

private theorem word_low (x : Int) : BitVec.ofInt 64 (x%2^64) = BitVec.ofInt 64 x := by
  apply BitVec.eq_of_toNat_eq
  rw [BitVec.toNat_ofInt,BitVec.toNat_ofInt,show (↑((2:Nat)^64) : Int) = 2^64 by rfl,
    Int.emod_emod]

private theorem loop_low (s : InvSteps.State) (n : Nat) :
    InvRegisters.loop ⟨s.d,s.f%2^64,s.g%2^64⟩ n = InvRegisters.loop s n := by
  induction n with
  | zero => simp only [InvRegisters.loop,InvRegisters.start,InvPacked.initF,InvPacked.initG,word_low]
  | succ n ih => rw [InvRegisters.loop,InvRegisters.loop,ih]

private theorem hop_low (s : InvSteps.State) :
    InvBatch.hop ⟨s.d,s.f%2^64,s.g%2^64⟩ = InvBatch.hop s := by
  simp only [InvBatch.hop,InvRegisters.decode,loop_low,InvBatch.shift20,InvBatch.mulAdd,
    InvBatch.word,word_low]

/-- The two loads at G1414 and G1415 suffice for the packed rounds. -/
theorem batch_low (a : Frame) :
    InvCombine.batch ⟨a.s.d,frameBank a 0,frameBank a 32⟩ = InvCombine.batch a.s := by
  change InvCombine.batch ⟨a.s.d,a.s.f%2^64,a.s.g%2^64⟩ = _
  unfold InvCombine.batch
  rw [hop_low]

#print axioms slot_eq
#print axioms advanced
#print axioms asWords_eq
#print axioms batch_low
end Fastpq.Security.DeployGroup.Inversion
