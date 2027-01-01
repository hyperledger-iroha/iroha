import FastpqDeployWideThrough

/-! The 224-byte stack frame of the deployed block compressor. Six
pair stores place X19–X30 immediately above the 128-byte ring. The loads
use the process left by the round loop and the feed-forward stores. -/
namespace Fastpq.Security.DeployCompress
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack get sp)
open GuardSave (Bank)
open ReturnSave (load store)
open DeployPadReturn (Access Space)
open DeployService (Resident)
open PlatformProcess (allow bytes)
set_option maxRecDepth 24000
set_option maxHeartbeats 1100000

/-- Pairs in the load order C109–114. -/
structure Saved where
  fp_lr : ReturnSave.Row
  x20_19 : ReturnSave.Row
  x22_21 : ReturnSave.Row
  x24_23 : ReturnSave.Row
  x26_25 : ReturnSave.Row
  x28_27 : ReturnSave.Row
  deriving DecidableEq, Repr

def saved (r : Bank) : Saved :=
  ⟨(r 29,r 30),(r 20,r 19),(r 22,r 21),(r 24,r 23),(r 26,r 25),(r 28,r 27)⟩

/-- The modeled C2–8 use unscaled SUB and unsigned SP offsets. -/
def enter (ws : List Nat) (m : Process) (base : Nat) (r : Bank) : Option Process := do
  guard ((ws.drop 2).take 7 = [0xd10383ff,0xa9086ffc,0xa90967fa,0xa90a5ff8,
    0xa90b57f6,0xa90c4ff4,0xa90d7bfd] ∧ 224 ≤ base)
  let p := base-224
  let m ← DeployWide.pair m (p+128) (r 28) (r 27)
  let m ← DeployWide.pair m (p+144) (r 26) (r 25)
  let m ← DeployWide.pair m (p+160) (r 24) (r 23)
  let m ← DeployWide.pair m (p+176) (r 22) (r 21)
  let m ← DeployWide.pair m (p+192) (r 20) (r 19)
  DeployWide.pair m (p+208) (r 29) (r 30)

def rows (m : Process) (p : Nat) : Saved :=
  ⟨load (bytes m) (p+208),load (bytes m) (p+192),load (bytes m) (p+176),
    load (bytes m) (p+160),load (bytes m) (p+144),load (bytes m) (p+128)⟩

/-- All six LDPs must be readable. SP changes only after loading X28/X27. -/
def leave (ws : List Nat) (m : Process) (p : Nat) : Option (Nat × Saved) := do
  guard (ws.drop 109 = [0xa94d7bfd,0xa94c4ff4,0xa94b57f6,0xa94a5ff8,0xa94967fa,0xa9486ffc,
    0x910383ff,0xd65f03c0])
  guard (allow m false (p+208) 16 && allow m false (p+192) 16 && allow m false (p+176) 16 &&
    allow m false (p+160) 16 && allow m false (p+144) 16 && allow m false (p+128) 16)
  return (p+224,rows m p)

/-- Every patch preserves the image and permissions. Outside the indicated
half-open range the complete memory cells are unchanged. -/
structure Effect (a : Caller) (s cache : Nat) (b : Stack)
    (m t : Process) (lo hi : Nat) : Prop where
  live : ∃ d, Resident a s cache b t d
  acc : Access a t
  outside : ∀ i, i < lo ∨ hi ≤ i → t i = m i

variable {a : Caller} {disk b d : Stack} {s cache : Nat} {m t u : Process} {lo hi : Nat}

theorem Effect.thenDo (x : Effect a s cache b m t lo hi)
    (y : Effect a s cache b t u lo hi) : Effect a s cache b m u lo hi :=
  ⟨y.live,y.acc,fun i h => (y.outside i h).trans (x.outside i h)⟩

theorem Effect.read (h : Effect a s cache b m t lo hi) (p n : Nat)
    (sep : p+n ≤ lo ∨ hi ≤ p) : get (bytes t) p n = get (bytes m) p n := by
  apply List.map_congr_left
  intro i mem
  have := List.mem_range.mp mem
  simp only [bytes,h.outside (p+i) (by omega)]

theorem Effect.kept {p : Nat} (h : Effect a s cache b m t lo hi)
    (sep : p+224 ≤ lo ∨ hi ≤ p+128) : rows t p = rows m p := by
  simp (disch := omega) only [rows,load,ChallengeStack.word,h.read]

private theorem pairEq (room : Space a s cache) (acc : Access a m)
    (live : Resident a s cache b m d) (p : Nat) (x y : UInt64)
    (low : sp a-96 ≤ p) (high : p+16 ≤ sp a) :
    ∃ t, DeployWide.pair m p x y = some t ∧
      Effect a s cache b m t (sp a-96) (sp a) ∧ bytes t = store (bytes m) p (x,y) := by
  obtain ⟨t,run,h,perm,eq⟩ := DeployWide.storedPair room acc live p x y (by omega) (by omega)
  refine ⟨t,run,⟨⟨_,h⟩,perm,?_⟩,eq⟩
  intro i sep
  have grant := acc true p 16 (by omega) (by omega)
  simp only [DeployWide.pair,grant,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,
    Option.bind_some,Option.some.injEq] at run
  rw [← run,DeployPadReturn.patch,DeployPhysical.otherwise (by rw [CompactFields.width]; omega),
    DeployPadReturn.patch,DeployPhysical.otherwise (by rw [CompactFields.width]; omega)]

private theorem readRows (p : Nat) (b : Stack) (r : Bank) :
    let t := store (store (store (store (store (store b (p+128) (r 28,r 27))
      (p+144) (r 26,r 25)) (p+160) (r 24,r 23)) (p+176) (r 22,r 21))
      (p+192) (r 20,r 19)) (p+208) (r 29,r 30)
    Saved.mk (load t (p+208)) (load t (p+192)) (load t (p+176))
      (load t (p+160)) (load t (p+144)) (load t (p+128)) = saved r := by
  simp (disch := omega) only [ReturnSave.stored,ReturnSave.disjoint,saved]

theorem enter_eq (room : Space a s cache) (acc : Access a m)
    (live : Resident a s cache b m d) (r : Bank) :
    ∃ t, enter CompressCode.text m (sp a) r = some t ∧
      Effect a s cache b m t (sp a-96) (sp a) ∧ rows t (sp a-224) = saved r := by
  have depth := room.low
  let p := sp a-224
  obtain ⟨m1,e1,h1,v1⟩ := pairEq room acc live (p+128) (r 28) (r 27) (by omega) (by omega)
  obtain ⟨_,l1⟩ := h1.live
  obtain ⟨m2,e2,h2,v2⟩ := pairEq room h1.acc l1 (p+144) (r 26) (r 25) (by omega) (by omega)
  obtain ⟨_,l2⟩ := h2.live
  obtain ⟨m3,e3,h3,v3⟩ := pairEq room h2.acc l2 (p+160) (r 24) (r 23) (by omega) (by omega)
  obtain ⟨_,l3⟩ := h3.live
  obtain ⟨m4,e4,h4,v4⟩ := pairEq room h3.acc l3 (p+176) (r 22) (r 21) (by omega) (by omega)
  obtain ⟨_,l4⟩ := h4.live
  obtain ⟨m5,e5,h5,v5⟩ := pairEq room h4.acc l4 (p+192) (r 20) (r 19) (by omega) (by omega)
  obtain ⟨_,l5⟩ := h5.live
  obtain ⟨m6,e6,h6,v6⟩ := pairEq room h5.acc l5 (p+208) (r 29) (r 30) (by omega) (by omega)
  refine ⟨m6,?_,h1.thenDo (h2.thenDo (h3.thenDo (h4.thenDo (h5.thenDo h6)))),?_⟩
  · have first : (CompressCode.text.drop 2).take 7 =
        [0xd10383ff,0xa9086ffc,0xa90967fa,0xa90a5ff8,0xa90b57f6,0xa90c4ff4,0xa90d7bfd] := rfl
    simp only [enter,first,show 224 ≤ sp a by omega,and_self,guard,↓reduceIte,Option.pure_def,
      Option.bind_eq_bind,Option.bind_some,p] at *
    rw [e1,Option.bind_some,e2,Option.bind_some,e3,Option.bind_some,e4,Option.bind_some,
      e5,Option.bind_some,e6]
  · rw [rows,v6,v5,v4,v3,v2,v1]
    exact readRows p (bytes m) r

theorem leave_eq (room : Space a s cache) (acc : Access a t) :
    leave CompressCode.text t (sp a-224) = some (sp a,rows t (sp a-224)) := by
  have depth := room.low
  have last : CompressCode.text.drop 109 = [0xa94d7bfd,0xa94c4ff4,0xa94b57f6,0xa94a5ff8,
    0xa94967fa,0xa9486ffc,0x910383ff,0xd65f03c0] := rfl
  have permit (n : Nat) (h : n ≤ 208) : allow t false (sp a-224+n) 16 = true :=
    acc false _ _ (by omega) (by omega)
  simp (disch := omega) only [leave,last,permit,Bool.and_true,guard,↓reduceIte,Option.pure_def,
    Option.bind_eq_bind,Option.bind_some,Nat.sub_add_cancel (show 224 ≤ sp a by omega)]

#print axioms Effect.thenDo
#print axioms Effect.read
#print axioms Effect.kept
#print axioms enter_eq
#print axioms leave_eq
end Fastpq.Security.DeployCompress
