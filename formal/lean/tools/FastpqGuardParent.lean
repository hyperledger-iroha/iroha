import FastpqGuardHandoff

/-! The strict routine's SP is 304 bytes above its child's stack base.
The 496 bytes of locals hold untyped little-endian words. Recover a field
only where the ten transfers at words 161–165 and 185–189 or an earlier
write establish the five limb values. -/
namespace Fastpq.Security.GuardParent
open StrictField (Fp Limbs B)
open WideStack (Stack get put)
open DecoderRefinement (little writeLE)
open GuardInlineOps (State run)
set_option maxRecDepth 16384
set_option maxHeartbeats 800000

def state (s : Stack) (regs : Nat → Nat) : State :=
  ⟨regs,fun i => little (get s (304+i) 8)⟩

theorem load (s : Stack) (regs : Nat → Nat) (p : Nat) (x : Fp)
    (h : get s (304+p) 40 = GuardPre.bytes x) :
    GuardInlineOps.load (state s regs) p = x.raw := by
  have e : GuardInlineOps.load (state s regs) p = GuardConstants.read (get s (304+p) 40) := by
    simp only [GuardInlineOps.load,state,← Nat.add_assoc]
    rfl
  rw [e,h,GuardPre.words]

private theorem restore (s : Stack) (p : Nat) :
    writeLE 8 (little (get s p 8)) = get s p 8 := by
  have t := (CompactFields.write_little (get s p 8)).1
  rw [KeyStoreOps.width] at t
  exact t

/-- All aligned u64 reads reproduce the original bytes, even in unused
slots containing values above the field limb bound. -/
theorem exact_view (s : Stack) (regs : Nat → Nat) : GuardHandoff.view (state s regs) s = s := by
  funext i
  unfold GuardHandoff.view
  split
  · have h : (i-304)%8 < (get s (304+(i-304)/8*8) 8).length := by
      rw [KeyStoreOps.width]
      omega
    simp only [state,restore,List.getElem?_eq_getElem h,Option.getD_some]
    simp only [WideStack.get,List.getElem_map,List.getElem_range,
      show 304+(i-304)/8*8+(i-304)%8 = i by omega]
  · rfl

private theorem fit (k : Nat) (h : k ≤ B) : little (writeLE 8 k) = k :=
  CompactFields.little_write 8 _ (Nat.lt_of_le_of_lt h (by decide +kernel))

theorem top (x : Fp) : little (writeLE 8 x.raw.e) = x.raw.e := fit _ x.tight.2.2.2.2

theorem first (s : Stack) (regs : Nat → Nat) (x : Fp)
    (h : get s 328 32 = writeLE 8 x.raw.b ++ writeLE 8 x.raw.a ++
      writeLE 8 x.raw.c ++ writeLE 8 x.raw.d) (reg : regs 25 = x.raw.e) :
    GuardLive.rootBefore (state s regs) = x.raw := by
  let read := fun (bs : NoritoProof.Bytes) =>
    let limb := fun i => little ((bs.drop i).take 8)
    Limbs.mk (limb 8) (limb 0) (limb 16) (limb 24) (regs 25)
  change read (get s 328 32) = x.raw
  rw [h]
  change Limbs.mk (little (writeLE 8 x.raw.a)) (little (writeLE 8 x.raw.b))
    (little (writeLE 8 x.raw.c)) (little (writeLE 8 x.raw.d)) (regs 25) = x.raw
  obtain ⟨a,b,c,d,_⟩ := x.tight
  rw [fit _ a,fit _ b,fit _ c,fit _ d,reg]

/-- Arm64 paired loads use scaled offsets. The first STP reverses the
two loaded registers. X25 keeps the top limb until word 225. -/
def spillOps : List GuardInlineOps.Op :=
  [.ldp 9 8 31 39,.stp 8 9 31 3,.ldp 9 8 31 41,.stp 9 8 31 5,.ldr 25 31 344]

def spilled (t : State) :=
  writeLE 8 (t.mem 24) ++ writeLE 8 (t.mem 32) ++ writeLE 8 (t.mem 40) ++ writeLE 8 (t.mem 48)

def spill (s : Stack) :=
  put s 328 (get s 624 8 ++ get s 616 8 ++ get s 632 8 ++ get s 640 8)

def saved (s : Stack) := little (get s 648 8)

private theorem registers (s : Stack) (regs : Nat → Nat) :
    let t := run (state s regs) spillOps
    t.mem 24 = little (get s 624 8) ∧ t.mem 32 = little (get s 616 8) ∧
    t.mem 40 = little (get s 632 8) ∧ t.mem 48 = little (get s 640 8) ∧
    t.r 25 = little (get s 648 8) := ⟨rfl,rfl,rfl,rfl,rfl⟩

theorem independent (s : Stack) (regs : Nat → Nat) :
    let t := run (state s regs) spillOps
    spill s = put s 328 (spilled t) ∧ saved s = t.r 25 := by
  obtain ⟨a,b,c,d,e⟩ := registers s regs
  simp only [spilled,a,b,c,d,e,restore,spill,saved,and_self]

theorem spill_eq (s : Stack) (x : Fp) (h : get s 616 40 = GuardPre.bytes x) :
    get (spill s) 328 32 = writeLE 8 x.raw.b ++ writeLE 8 x.raw.a ++
      writeLE 8 x.raw.c ++ writeLE 8 x.raw.d := by
  rw [spill,AffineFrame.read _ _ _ _ (by simp only [List.length_append,KeyStoreOps.width])]
  exact congrArg (fun bs => (bs.drop 8).take 8 ++ bs.take 8 ++
    (bs.drop 16).take 8 ++ (bs.drop 24).take 8) h

theorem saved_eq (s : Stack) (x : Fp) (h : get s 616 40 = GuardPre.bytes x) :
    saved s = x.raw.e := by
  have eq : get s 648 8 = writeLE 8 x.raw.e := congrArg (fun bs => bs.drop 32) h
  rw [saved,eq,top]

theorem spill_at (s : Stack) (i : Nat) (h : i < 328 ∨ 360 ≤ i) : spill s i = s i := by
  rw [spill]
  apply WideStack.outside
  simp only [List.length_append,KeyStoreOps.width]
  exact h

theorem spill_outside (s : Stack) (p n : Nat) (h : p+n ≤ 328 ∨ 360 ≤ p) :
    get (spill s) p n = get s p n := by
  rw [spill]
  apply AffineFrame.apart
  simp only [List.length_append,KeyStoreOps.width]
  exact h

/-- Word 11 sets X21 to SP+256. The unaligned LDURs read Q0 and Q1
at X21+56 and X21+72. The scalar tail copies SP+344 to SP+288. -/
def copy (s : Stack) := GuardPre.copy s (304+256) (304+256+56)

def Linked : Prop :=
  (GuardText.strict.drop 161).take 5 = spillOps.map GuardInlineOps.encode ∧
  GuardText.strict[11]? = some (InvCode.imm 0x91000000 21 31 256) ∧
  (GuardText.strict.drop 185).take 5 =
    [KeyStoreOps.vec 0x3cc00000 0 21 56,KeyStoreOps.vec 0x3cc00000 1 21 72,
     KeyStoreOps.pair 0xad000000 0 1 21 0,InvCode.ldr 8 344,InvCode.str 8 288]

theorem linked : Linked := ⟨rfl,rfl,rfl⟩

private theorem moved (s : Stack) : copy s = put s 560 (get s 616 40) :=
  GuardPre.transferred s 560 616 (by decide)

theorem copy_eq (s : Stack) (x : Fp) (h : get s 616 40 = GuardPre.bytes x) :
    get (copy s) 560 40 = GuardPre.bytes x := by
  rw [moved,AffineFrame.read _ _ _ _ (KeyStoreOps.width ..),h]

theorem copy_at (s : Stack) (i : Nat) (h : i < 560 ∨ 600 ≤ i) : copy s i = s i := by
  rw [moved]
  exact WideStack.outside _ _ _ _ (by rw [KeyStoreOps.width];exact h)

theorem copy_outside (s : Stack) (p n : Nat) (h : p+n ≤ 560 ∨ 600 ≤ p) :
    get (copy s) p n = get s p n := by
  rw [moved]
  exact AffineFrame.apart _ _ _ _ _ (by rw [KeyStoreOps.width];exact h)

structure Checked : Prop where
  sites : Linked
  reconstruct : ∀ s regs, GuardHandoff.view (state s regs) s = s
  read : ∀ s regs p (x : Fp), get s (304+p) 40 = GuardPre.bytes x →
    GuardInlineOps.load (state s regs) p = x.raw
  high : ∀ x : Fp, little (writeLE 8 x.raw.e) = x.raw.e
  root : ∀ s (regs : Nat → Nat) (x : Fp),
    get s 328 32 = writeLE 8 x.raw.b ++ writeLE 8 x.raw.a ++
      writeLE 8 x.raw.c ++ writeLE 8 x.raw.d →
    regs 25 = x.raw.e → GuardLive.rootBefore (state s regs) = x.raw
  live : ∀ s regs, let t := run (state s regs) spillOps
    spill s = put s 328 (spilled t) ∧ saved s = t.r 25
  stores : ∀ s (x : Fp), get s 616 40 = GuardPre.bytes x →
    get (spill s) 328 32 = writeLE 8 x.raw.b ++ writeLE 8 x.raw.a ++
      writeLE 8 x.raw.c ++ writeLE 8 x.raw.d
  x25 : ∀ s (x : Fp), get s 616 40 = GuardPre.bytes x → saved s = x.raw.e
  transfer : ∀ s (x : Fp), get s 616 40 = GuardPre.bytes x →
    get (copy s) 560 40 = GuardPre.bytes x
  spillByte : ∀ s i, i < 328 ∨ 360 ≤ i → spill s i = s i
  copyByte : ∀ s i, i < 560 ∨ 600 ≤ i → copy s i = s i
  spillRange : ∀ s p n, p+n ≤ 328 ∨ 360 ≤ p → get (spill s) p n = get s p n
  copyRange : ∀ s p n, p+n ≤ 560 ∨ 600 ≤ p → get (copy s) p n = get s p n

theorem checked : Checked :=
  ⟨linked,exact_view,load,top,first,independent,spill_eq,saved_eq,copy_eq,
    spill_at,copy_at,spill_outside,copy_outside⟩

end Fastpq.Security.GuardParent
