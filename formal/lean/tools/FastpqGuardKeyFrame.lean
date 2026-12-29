import FastpqGuardSave
import FastpqGuardSchedule

/-! The strict-key check between the validator's BL and its continuation.
The validator's SP is 896 bytes above the origin used by the preimage
frame. The strict routine saves 96 bytes, sets FP and reserves 496 bytes
of locals. Both stack adjustments are undone before RET. -/
namespace Fastpq.Security.GuardKeyFrame
open GuardText (strict strictEntry)
open WideStack (Stack get put)
open ReturnSave (store load)
open GuardSave (Bank CPU)
set_option maxRecDepth 16384
set_option maxHeartbeats 550000

def localize (sp : Nat) (s : Stack) : Stack := fun i => s (sp-896+i)

structure Saved where
  outer : ReturnSave.Outer
  x28_27 : ReturnSave.Row

def pairs (r : Bank) : Saved :=
  ⟨⟨(r 29,r 30),(r 20,r 19),(r 22,r 21),(r 24,r 23),(r 26,r 25)⟩,(r 28,r 27)⟩

def saveAt (s : Stack) (base : Nat) (r : Bank) :=
  ReturnSave.enter (store s (base+800) (pairs r).x28_27) (base+816) (pairs r).outer

def restoreAt (s : Stack) (base : Nat) : Saved :=
  ⟨ReturnSave.leave s (base+816),load s (base+800)⟩

def save (s : Stack) (r : Bank) : Stack := saveAt s 0 r
def restore (s : Stack) : Saved := restoreAt s 0

theorem outside (s : Stack) (r : Bank) (i : Nat) (h : i < 800 ∨ 896 ≤ i) :
    save s r i = s i := by
  simp (disch := (rw [CompactFields.width];omega)) only
    [save,saveAt,ReturnSave.enter,ReturnSave.store,ChallengeStack.pair,WideStack.outside]

private theorem kept (s m : Stack) (p : Nat) (lo : 800 ≤ p) (hi : p+16 ≤ 896)
    (h : ∀ i, 800 ≤ i → i < 896 → m i = s i) : load m p = load s p := by
  have word (a : Nat) (a0 : p ≤ a) (a1 : a+8 ≤ p+16) : get m a 8 = get s a 8 := by
    apply List.map_congr_left
    intro j hj
    have b := List.mem_range.mp hj
    exact h _ (by omega) (by omega)
  simp (disch := omega) only [ReturnSave.load,ChallengeStack.word,word]

theorem returned_range (s : Stack) (r : Bank) (m : Stack)
    (h : ∀ i, 800 ≤ i → i < 896 → m i = save s r i) : restore m = pairs r := by
  have eq : restore m = restore (save s r) := by
    simp (disch := first | exact h | decide) only [restore,restoreAt,ReturnSave.leave,
      kept (save s r) m]
  rw [eq,restore,restoreAt,save,saveAt,ReturnSave.outerRoundtrip]
  simp (disch := decide) only [ReturnSave.enter,ReturnSave.disjoint,ReturnSave.stored]

theorem returned (s : Stack) (r : Bank) (m : Stack)
    (h : ∀ i, 800 ≤ i → m i = save s r i) : restore m = pairs r :=
  returned_range s r m fun i lo _ => h i lo

private theorem put_at (sp : Nat) (s : Stack) (p : Nat) (bs : NoritoProof.Bytes) :
    localize sp (put s (sp-896+p) bs) = put (localize sp s) p bs := by
  funext i
  simp only [localize,WideStack.put,Nat.add_le_add_iff_left,Nat.add_sub_add_left]

private theorem store_at (sp : Nat) (s : Stack) (p : Nat) (r : ReturnSave.Row) :
    localize sp (store s (sp-896+p) r) = store (localize sp s) p r := by
  simp only [ReturnSave.store,ChallengeStack.pair,Nat.add_assoc,put_at]

private theorem load_at (sp : Nat) (s : Stack) (p : Nat) :
    load s (sp-896+p) = load (localize sp s) p := by
  simp only [ReturnSave.load,ChallengeStack.word,WideStack.get,localize,Nat.add_assoc]

theorem save_local (sp : Nat) (s : Stack) (r : Bank) :
    localize sp (saveAt s (sp-896) r) = save (localize sp s) r := by
  simp only [save,saveAt,ReturnSave.enter,Nat.add_assoc,store_at,Nat.zero_add]

theorem restore_local (sp : Nat) (s : Stack) :
    restoreAt s (sp-896) = restore (localize sp s) := by
  simp only [restore,restoreAt,ReturnSave.leave,Nat.add_assoc,load_at,Nat.zero_add]

/-- Decode negative pre-indexed STP and positive post-indexed LDP
through SP. Each updates SP and advances the PC only once. -/
inductive Op where
  | pre (a b n : Nat)
  | post (a b n : Nat)
  | plain (op : GuardSave.Op)
  deriving DecidableEq, Repr

def decode (w : Nat) : Option Op :=
  let a := w%32
  let b := w/1024%32
  let k := w/32768%128
  let valid := w < 2^32 ∧ w/32%32 = 31 ∧ a < 31 ∧ b < 31
  if valid ∧ w/2^22 = 0xa9800000/2^22 ∧ 64 ≤ k then some (.pre a b (8*(128-k)))
  else if valid ∧ w/2^22 = 0xa8c00000/2^22 ∧ 0 < k ∧ k < 64 ∧ a ≠ b then
    some (.post a b (8*k))
  else (GuardSave.decode w).map Op.plain

def opening : List Op :=
  [.pre 28 27 96,.plain (.stp 26 25 16),.plain (.stp 24 23 32),
   .plain (.stp 22 21 48),.plain (.stp 20 19 64),.plain (.stp 29 30 80),
   .plain (.addSP 29 80),.plain (.subSP 496)]

def closing : List Op :=
  [.plain (.addSP 31 496),.plain (.ldp 29 30 80),.plain (.ldp 20 19 64),
   .plain (.ldp 22 21 48),.plain (.ldp 24 23 32),.plain (.ldp 26 25 16),
   .post 28 27 96,.plain (.ret 30)]

def Linked : Prop :=
  (strict.take 8).mapM decode = some opening ∧ (strict.drop 362).mapM decode = some closing

theorem sites : Linked := ⟨rfl,rfl⟩

def step (s : CPU) : Op → CPU
  | .pre a b n => GuardSave.step {s with sp := s.sp-n} (.stp a b 0)
  | .post a b n => {GuardSave.step s (.ldp a b 0) with sp := s.sp+n}
  | .plain op => GuardSave.step s op

def run (s : CPU) (ws : List Nat) := (ws.mapM decode).map (fun ops => ops.foldl step s)
def enter (s : Stack) (sp slide : Nat) (r : Bank) :=
  run ⟨sp,slide+strictEntry,r,s⟩ (strict.take 8)
def leave (m : Stack) (sp slide : Nat) (last : Bank) :=
  run ⟨sp-592,slide+strictEntry+4*362,last,m⟩ (strict.drop 362)

private def setPair (r : Bank) (a b : Nat) (row : ReturnSave.Row) :=
  GuardSave.set (GuardSave.set r a row.1) b row.2

def reload (r : Bank) (v : Saved) : Bank :=
  let r := setPair r 29 30 v.outer.fp_lr
  let r := setPair r 20 19 v.outer.x20_19
  let r := setPair r 22 21 v.outer.x22_21
  let r := setPair r 24 23 v.outer.x24_23
  let r := setPair r 26 25 v.outer.x26_25
  setPair r 28 27 v.x28_27

theorem entered (s : Stack) (sp slide : Nat) (r : Bank) (room : 896 ≤ sp) :
    enter s sp slide r = some ⟨sp-592,slide+strictEntry+32,
      GuardSave.set r 29 (sp-16).toUInt64,saveAt s (sp-896) r⟩ := by
  rw [enter,run,sites.1]
  simp only [Option.map_some,opening,List.foldl_cons,List.foldl_nil,step,GuardSave.step,
    show (29 : Nat) ≠ 31 by decide,↓reduceIte,show sp-96-496 = sp-592 by omega,
    show sp-16 = sp-96+80 by omega]
  rw [saveAt,show sp-896+800 = sp-96 by omega,show sp-896+816 = sp-96+16 by omega]
  rfl

theorem left (m : Stack) (sp slide : Nat) (last : Bank) (room : 896 ≤ sp) :
    let v := restore (localize sp m)
    leave m sp slide last = some ⟨sp,v.outer.fp_lr.2.toNat,reload last v,m⟩ := by
  rw [← restore_local,leave,run,sites.2]
  simp only [Option.map_some,closing,List.foldl_cons,List.foldl_nil,step,GuardSave.step,
    ↓reduceIte,show sp-592+496 = sp-96 by omega,show sp-96+96 = sp by omega]
  rw [restoreAt,show sp-896+800 = sp-96 by omega,show sp-896+816 = sp-96+16 by omega]
  rfl

theorem live_pc (r : Bank) (sp slide : Nat) (aligned : (sp+400)%16 = 0)
    (room : sp+400 < 2^64) (valid : ScalarLink.Valid slide) :
    ((GuardSave.active r sp slide) 30).toNat = GuardSave.resume slide :=
  (GuardSave.live r sp slide aligned room valid).2.2.2.2.1

private theorem installed (last r : Bank) :
    pairs (reload last (pairs r)) = pairs r ∧ reload last (pairs r) 0 = last 0 := by
  simp [reload,pairs,setPair,GuardSave.set]

/-- An arbitrary callee may change X0, LR and every local slot. The
epilogue reads its return address from SP+88 in the 96-byte save area. -/
theorem resumed (s m : Stack) (sp slide : Nat) (r last : Bank)
    (low : 896 ≤ sp) (aligned : (sp+400)%16 = 0)
    (room : sp+400 < 2^64) (valid : ScalarLink.Valid slide)
    (h : ∀ i, 800 ≤ i → i < 896 → localize sp m i =
      save (localize sp s) (GuardSave.active r sp slide) i) :
    let v := pairs (GuardSave.active r sp slide)
    leave m sp slide last = some ⟨sp,GuardSave.resume slide,reload last v,m⟩ ∧
    pairs (reload last v) = v ∧ reload last v 0 = last 0 := by
  refine ⟨?_,installed last (GuardSave.active r sp slide)⟩
  rw [left _ _ _ _ low,returned_range _ _ _ h]
  exact congrArg (fun pc => some (GuardSave.CPU.mk sp pc
    (reload last (pairs (GuardSave.active r sp slide))) m)) (live_pc r sp slide aligned room valid)

structure Checked : Prop where
  code : Linked
  written : ∀ sp s r, localize sp (saveAt s (sp-896) r) = save (localize sp s) r
  read : ∀ sp m, restoreAt m (sp-896) = restore (localize sp m)
  footprint : ∀ s r i, i < 800 ∨ 896 ≤ i → save s r i = s i
  recovered : ∀ s r m, (∀ i, 800 ≤ i → m i = save s r i) → restore m = pairs r
  entry : ∀ s sp slide r, 896 ≤ sp → enter s sp slide r = some ⟨sp-592,slide+strictEntry+32,
    GuardSave.set r 29 (sp-16).toUInt64,saveAt s (sp-896) r⟩
  exit : ∀ m sp slide last, 896 ≤ sp →
    let v := restore (localize sp m)
    leave m sp slide last = some ⟨sp,v.outer.fp_lr.2.toNat,reload last v,m⟩
  call : ∀ s m sp slide r last, 896 ≤ sp → (sp+400)%16 = 0 → sp+400 < 2^64 →
    ScalarLink.Valid slide →
    (∀ i, 800 ≤ i → i < 896 → localize sp m i =
      save (localize sp s) (GuardSave.active r sp slide) i) →
    let v := pairs (GuardSave.active r sp slide)
    leave m sp slide last = some ⟨sp,GuardSave.resume slide,reload last v,m⟩ ∧
    pairs (reload last v) = v ∧ reload last v 0 = last 0

theorem checked : Checked :=
  ⟨sites,save_local,restore_local,outside,returned,entered,left,resumed⟩

end Fastpq.Security.GuardKeyFrame
