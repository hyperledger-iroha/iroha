import FastpqImportLink

/-! First-use transfers from the two SHA-512 import stubs to the address
read by the common helper. The external resolver starts at that address. -/
namespace Fastpq.Security.ImportBinder
open IteratorMapping (Process readR combine)
open ImportLink (Slots Targets zeroEntry copyEntry branch)
open ContextLink (words read64)
open ContextStubs (zeroPC copyPC helper common literal binder)
open IteratorProcess (CanStore store)
open DecoderRefinement (writeLE)
set_option maxRecDepth 16384
set_option maxHeartbeats 1200000
noncomputable section

abbrev Bank := Nat → Nat

structure CPU where
  pc : Nat
  sp : Nat
  reg : Bank
  mem : Process

def pool (m : Process) (pc : Nat) :=
  combine (readR m (pc+8)) (readR m (pc+9)) (readR m (pc+10)) (readR m (pc+11))

/-- STP X16,X17,[SP,#imm]! with a negative signed, scaled immediate. -/
def decrement (ws : List Nat) : Option Nat := do
  let w ← ws[2]?
  guard (w / 2^22 = 0xa9800000 / 2^22 ∧ w % 2^15 = 16+32*31+1024*17)
  let imm := w / 2^15 % 128
  guard (64 ≤ imm)
  return 8*(128-imm)

theorem decoded : decrement common = some 16 := by decide +kernel

def push (m : Process) (p off ptr : Nat) := store (store m p off) (p+8) ptr

def transfer (m : Process) (pc sp : Nat) (r : Bank) : Option CPU := do
  let entry ← branch m pc
  let code ← words m entry 3
  let value ← pool m entry
  let (shared,off) ← literal entry (code.take 2 ++ [value])
  let ws ← words m shared 6
  let (ptr,slot) ← binder shared ws
  let n ← decrement ws
  let after := push m (sp-n) off ptr
  let dst ← read64 after slot
  return ⟨dst,sp-n,fun i => if i = 16 then dst else if i = 17 then ptr else r i,after⟩

structure Ready (m : Process) (slide sp : Nat) : Prop where
  room : 16 ≤ sp
  aligned : sp % 16 = 0
  fits : sp < 2^64
  low : CanStore m (sp-16)
  high : CanStore m (sp-16+8)
  away : sp ≤ slide+0x1018a34d8 ∨ slide+0x1018a34d8+8 ≤ sp-16

variable {m : Process} {slide sp : Nat} {t : Targets}

private theorem data (h : ImportLink.Mapped m slide) (pc : Nat)
    (cap : ∀ i, 8 ≤ i → i < 12 → ImportLink.Captured (pc+i)) :
    pool m (slide+pc) = some (ImportLink.instruction pc 2) := by
  have rd (i : Nat) (a : 8 ≤ i) (b : i < 12) := (ImportLink.byte h _ (cap i a b)).2
  simp only [pool,Nat.add_assoc]
  rw [rd 8 (by decide) (by decide),rd 9 (by decide) (by decide),
      rd 10 (by decide) (by decide),rd 11 (by decide) (by decide)]
  rfl

theorem outside (p off ptr i : Nat) (sep : i < p ∨ p+16 ≤ i) :
    push m p off ptr i = m i := by
  unfold push store
  split
  · omega
  · split <;> first | rfl | omega

private theorem unchanged {m' : Process} {a : Nat} (same : ∀ i, i < 8 → m' (a+i) = m (a+i)) :
    read64 m' a = read64 m a := by
  have eq : (List.range 8).mapM (fun i => readR m' (a+i)) =
      (List.range 8).mapM (fun i => readR m (a+i)) := by
    suffices ∀ ids : List Nat, (∀ i ∈ ids, i < 8) →
        ids.mapM (fun i => readR m' (a+i)) = ids.mapM (fun i => readR m (a+i)) from
      this _ fun _ hi => List.mem_range.mp hi
    intro ids
    induction ids with
    | nil => exact fun _ => rfl
    | cons i ids ih =>
      intro bound
      rw [List.mapM_cons,List.mapM_cons,ih (fun j hj => bound j (.tail _ hj)),readR,same _ (bound i (.head _))]
      rfl
  unfold read64
  rw [eq]

private theorem resolver (a : Ready m slide sp) (off ptr : Nat) :
    read64 (push m (sp-16) off ptr) (slide+0x1018a34d8) =
    read64 m (slide+0x1018a34d8) := by
  apply unchanged
  intro i hi
  exact outside _ _ _ _ (by have := a.away; have := a.room; omega)

def result (m : Process) (slide sp off : Nat) (r : Bank) (dst : Nat) : CPU :=
  ⟨dst,sp-16,fun i => if i = 16 then dst else if i = 17 then slide+0x1018b5c08 else r i,
   push m (sp-16) off (slide+0x1018b5c08)⟩

private theorem chain {α β : Type} {x : Option α} {y : α} {f : α → Option β} {out : Option β}
    (ok : x = some y) (rest : f y = out) : x.bind f = out := by rw [ok]; exact rest

private theorem route (h : Slots m slide t) (a : Ready m slide sp) (r : Bank)
    (pc entry off : Nat) (code : List Nat)
    (dest : branch m (slide+pc) = some (slide+entry))
    (inst : words m (slide+entry) 3 = some code)
    (val : pool m (slide+entry) = some off)
    (lit : literal (slide+entry) (code.take 2 ++ [off]) = some (slide+helper,off)) :
    transfer m (slide+pc) sp r =
      (read64 m (slide+0x1018a34d8)).map (result m slide sp off r) := by
  unfold transfer
  refine chain dest ?_
  refine chain inst ?_
  refine chain val ?_
  refine chain lit ?_
  refine chain h.loaded.common ?_
  refine chain h.imports.1.shared ?_
  refine chain decoded ?_
  change (read64 (push m (sp-16) off (slide+0x1018b5c08)) (slide+0x1018a34d8)).bind
    (fun dst => some (result m slide sp off r dst)) = _
  rw [resolver a]
  cases read64 m (slide+0x1018a34d8) <;> rfl

theorem bzero (h : Slots m slide t) (unbound : t.zero = none) (a : Ready m slide sp) (r : Bank) :
    transfer m (slide+zeroPC) sp r =
      (read64 m (slide+0x1018a34d8)).map (result m slide sp 0x2a1 r) := by
  have dest := h.zero
  rw [(ImportLink.targets slide t).1,unbound] at dest
  refine route h a r zeroPC zeroEntry 0x2a1 _ dest h.loaded.zeroHelper ?_ h.imports.1.first
  exact data h.mapped zeroEntry (by intro i lo hi; unfold ImportLink.Captured; omega)

theorem memcpy (h : Slots m slide t) (unbound : t.copy = none) (a : Ready m slide sp) (r : Bank) :
    transfer m (slide+copyPC) sp r =
      (read64 m (slide+0x1018a34d8)).map (result m slide sp 0x5af r) := by
  have dest := h.copy
  rw [(ImportLink.targets slide t).2,unbound] at dest
  refine route h a r copyPC copyEntry 0x5af _ dest h.loaded.copyHelper ?_ h.imports.2.first
  exact data h.mapped copyEntry (by intro i lo hi; unfold ImportLink.Captured; omega)

structure Effect (m : Process) (slide sp off dst : Nat) (r : Bank) (c : CPU) : Prop where
  pc : c.pc = dst
  sp' : c.sp = sp-16
  target : c.reg 16 = dst
  image : c.reg 17 = slide+0x1018b5c08
  keep : ∀ i, i ≠ 16 → i ≠ 17 → c.reg i = r i
  record : ReturnBytes.Has (IteratorProcess.byte c.mem) c.sp (writeLE 8 off)
  privateWord : ReturnBytes.Has (IteratorProcess.byte c.mem) (c.sp+8) (writeLE 8 (slide+0x1018b5c08))
  rest : ∀ i, i < c.sp ∨ sp ≤ i → c.mem i = m i

theorem effect (h : Slots m slide t) (a : Ready m slide sp) (off dst : Nat) (r : Bank)
    (width : off < 2^64) : Effect m slide sp off dst r (result m slide sp off r dst) := by
  refine ⟨rfl,rfl,rfl,rfl,?_,?_,?_,?_⟩
  · intro i u v; simp [result,u,v]
  · apply ((HeapWrite.word_iff ..).mp ?_).2
    refine (IteratorProcess.untouched ?_).trans (IteratorProcess.stored a.low width)
    intro i hi
    change store (store m (sp-16) off) (sp-16+8) _ (sp-16+i) = _
    rw [store]
    split <;> first | rfl | omega
  · have can : CanStore (store m (sp-16) off) (sp-16+8) := by
      intro i hi
      rw [store]
      split
      · omega
      · exact a.high i hi
    have bound := h.imports.1.inMemory.2
    exact ((HeapWrite.word_iff ..).mp (IteratorProcess.stored can
      (show slide+0x1018b5c08 < 2^64 by omega))).2
  · intro i sep
    change i < sp-16 ∨ sp ≤ i at sep
    exact outside _ _ _ _ (by have := a.room; omega)

structure Checked : Prop where
  stp : decrement common = some 16
  zero : ∀ {m slide t sp}, Slots m slide t → t.zero = none → Ready m slide sp → ∀ r,
    transfer m (slide+zeroPC) sp r =
      (read64 m (slide+0x1018a34d8)).map (result m slide sp 0x2a1 r)
  copy : ∀ {m slide t sp}, Slots m slide t → t.copy = none → Ready m slide sp → ∀ r,
    transfer m (slide+copyPC) sp r =
      (read64 m (slide+0x1018a34d8)).map (result m slide sp 0x5af r)
  state : ∀ {m slide t sp}, Slots m slide t → Ready m slide sp → ∀ off dst r, off < 2^64 →
    Effect m slide sp off dst r (result m slide sp off r dst)

theorem checked : Checked := ⟨decoded,bzero,memcpy,effect⟩

end
end Fastpq.Security.ImportBinder
