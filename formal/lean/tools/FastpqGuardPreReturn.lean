import FastpqGuardHandoff

/-! Keep the stack returned by the preimage test. Its final packing
stores end exactly at offset 240, below four saved register pairs.
The strict caller's locals start at 304 and its save area at 800. -/
namespace Fastpq.Security.GuardPreReturn
open WideStack (Stack get)
open GuardInlineOps (State)
open GuardPre (Op execute eval read invoke eSlot wpSlot)
open GuardHandoff (view frame zSlot coefficient finalState)
open StrictField (Fp)
open ReturnSave (store load)
set_option maxRecDepth 16384
set_option maxHeartbeats 550000

private def fits : Op → Bool
  | .twice d _ | .add d .. | .sub d .. | .mul d .. | .copy d _ | .pow d _ =>
    decide (d+40 ≤ 240)
  | .sq d p _ => decide (d+40 ≤ 240 ∧ p+40 ≤ 240)
  | .pack d _ => decide (d+32 ≤ 240)
  | .equal .. => true

private theorem bounded : GuardPre.body.all fits = true := by decide +kernel

private theorem field (s : Stack) (p : Nat) (x : Fp) (i : Nat)
    (hp : p+40 ≤ 240) (hi : 240 ≤ i) : GuardPre.write s p x i = s i :=
  WideStack.outside _ _ _ _ (by rw [GuardPre.width];omega)

private theorem step (s t : Stack) (op : Op) (small : fits op = true)
    (h : execute s op = some t) (i : Nat) (hi : 240 ≤ i) : t i = s i := by
  cases op <;> simp only [fits,decide_eq_true_eq] at small <;>
    simp only [execute,bind,pure,Option.bind_eq_some_iff,Option.some.injEq,
      reduceCtorEq] at h
  · obtain ⟨_,_,rfl⟩ := h
    exact field _ _ _ _ small hi
  · obtain ⟨_,_,_,_,rfl⟩ := h
    exact field _ _ _ _ small hi
  · obtain ⟨_,_,_,_,rfl⟩ := h
    exact field _ _ _ _ small hi
  · obtain ⟨_,_,rfl⟩ := h
    exact (field _ _ _ _ small.1 hi).trans (field _ _ _ _ small.2 hi)
  · obtain ⟨_,_,_,_,rfl⟩ := h
    exact field _ _ _ _ small hi
  · subst t
    simp (disch := (rw [KeyStoreOps.width];omega)) only [GuardPre.copy,WideStack.outside]
  · obtain ⟨_,_,rfl⟩ := h
    exact field _ _ _ _ small hi
  · obtain ⟨x,_,rfl⟩ := h
    exact WideStack.outside _ _ _ _ (by rw [(GuardPack.recovered x).1];omega)

private theorem eval_at (s t : Stack) (ok : Bool) (ops : List Op)
    (small : ops.all fits = true) (h : eval s ops = some (t,ok)) (i : Nat)
    (hi : 240 ≤ i) : t i = s i := by
  induction ops generalizing s with
  | nil => simp [eval] at h
  | cons op rest ih =>
    simp only [List.all_cons,Bool.and_eq_true] at small
    cases rest with
    | nil =>
      cases op <;> simp [eval] at h
      exact congrFun h.1.symm i
    | cons next tail =>
      rw [GuardPre.next] at h
      obtain ⟨mid,before,after⟩ := Option.bind_eq_some_iff.mp h
      exact (ih mid small.2 after).trans (step s mid op small.1 before i hi)

theorem invoke_at (s t : Stack) (ok : Bool) (h : invoke s = some (t,ok))
    (i : Nat) (hi : 240 ≤ i) : t i = s i := by
  rw [GuardPre.invoke,GuardPre.decoded,Option.bind_some] at h
  exact eval_at s t ok _ bounded h i hi

def target (s : State) (stack : Stack) (e four z : Fp) :=
  view (finalState (GuardLive.finish s (coefficient e) (GuardProduct.run four z))) stack

def run (s : State) (stack : Stack) : Option (Stack × Bool) := do
  let e ← read (view s stack) eSlot
  let four ← read (frame s stack e) wpSlot
  let z ← read (frame s stack e) zSlot
  invoke (target s stack e four z)

private theorem through {α β γ : Type} (x : Option α) (f : α → Option β) (g : β → γ) :
    (x.bind f).map g = x.bind (fun a => (f a).map g) := by cases x <;> rfl

theorem projected (s : State) (stack : Stack) :
    (run s stack).map Prod.snd = GuardHandoff.replay s stack := by
  simp only [run,bind,through,GuardHandoff.replay,GuardHandoff.combine]
  rfl

theorem outside (s : State) (stack t : Stack) (ok : Bool) (h : run s stack = some (t,ok))
    (i : Nat) (hi : 240 ≤ i ∧ i < 304 ∨ 800 ≤ i) : t i = stack i := by
  unfold run at h
  obtain ⟨e,_,r⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨four,_,r⟩ := Option.bind_eq_some_iff.mp r
  obtain ⟨z,_,r⟩ := Option.bind_eq_some_iff.mp r
  exact (invoke_at (target s stack e four z) t ok r i (by omega)).trans
    (GuardHandoff.outside _ stack i (by omega))

theorem preserved (s : State) (stack t : Stack) (ok : Bool) (h : run s stack = some (t,ok))
    (i : Nat) (hi : 800 ≤ i) : t i = stack i := outside s stack t ok h i (Or.inr hi)

/-- Use the same four STP and reverse-order LDP operands as the
preimage decoder. In particular the last store saves FP and LR. -/
def save (stack : Stack) (regs : Nat → UInt64) :=
  GuardPre.saves.foldl (fun t p => store t p.2.2 (regs p.1,regs p.2.1)) stack

def restore (t : Stack) : List ReturnSave.Row := GuardPre.saves.reverse.map (fun p => load t p.2.2)

def pairs (regs : Nat → UInt64) : List ReturnSave.Row :=
  GuardPre.saves.reverse.map (fun p => (regs p.1,regs p.2.1))

theorem save_at (stack : Stack) (regs : Nat → UInt64) (i : Nat) (hi : 304 ≤ i) :
    save stack regs i = stack i := by
  simp (disch := (rw [CompactFields.width];omega)) only
    [save,GuardPre.saves,List.foldl_cons,List.foldl_nil,ReturnSave.store,ChallengeStack.pair,
     WideStack.outside]

private theorem slots (stack : Stack) (regs : Nat → UInt64) :
    restore (save stack regs) = pairs regs := by
  simp (disch := decide) only [restore,save,pairs,GuardPre.saves,List.foldl_cons,List.foldl_nil,
    List.reverse_cons,List.reverse_nil,List.cons_append,List.nil_append,
    List.map_cons,List.map_nil,ReturnSave.disjoint,ReturnSave.stored]

private theorem kept (stack t : Stack) (p : Nat)
    (h : ∀ i, 240 ≤ i → i < 304 → t i = stack i) (lo : 240 ≤ p) (hi : p+16 ≤ 304) :
    load t p = load stack p := by
  have word (a : Nat) (a0 : p ≤ a) (a1 : a+8 ≤ p+16) : get t a 8 = get stack a 8 := by
    apply List.map_congr_left
    intro j hj
    have b := List.mem_range.mp hj
    exact h _ (by omega) (by omega)
  simp (disch := omega) only [ReturnSave.load,ChallengeStack.word,word]

theorem restored (s : State) (stack : Stack) (regs : Nat → UInt64) (t : Stack) (ok : Bool)
    (h : run s (save stack regs) = some (t,ok)) : restore t = pairs regs := by
  have isSaved : ∀ i, 240 ≤ i → i < 304 → t i = save stack regs i :=
    fun i lo hi => outside _ _ _ _ h i (.inl ⟨lo,hi⟩)
  rw [← slots stack regs]
  change [load t 288,load t 272,load t 256,load t 240] = _
  simp (disch := decide) only [kept _ _ _ isSaved]
  rfl

/-- On a valid handoff the four stores leave the decision unchanged. -/
theorem saved_result (s : State) (stack : Stack) (regs : Nat → UInt64) (u e r z : Fp)
    (a : GuardWiring.inputA s = e.raw) (b : GuardInlineOps.load s 440 = u.raw)
    (d : GuardLive.rootBefore s = r.raw) (h : GuardInlineOps.load s 216 = e.raw)
    (k : GuardInlineOps.load s 256 = z.raw) :
    (run s (save stack regs)).map Prod.snd = GuardHandoff.replay s stack := by
  rw [projected,GuardHandoff.agrees s (save stack regs) u e r z a b d h k,
    GuardHandoff.agrees s stack u e r z a b d h k]

structure Checked : Prop where
  reads : ∀ s stack, (run s stack).map Prod.snd = GuardHandoff.replay s stack
  body : ∀ s t ok, invoke s = some (t,ok) → ∀ i, 240 ≤ i → t i = s i
  parent : ∀ s stack t ok, run s stack = some (t,ok) → ∀ i, 800 ≤ i → t i = stack i
  enter : ∀ stack regs i, 304 ≤ i → save stack regs i = stack i
  leave : ∀ s stack regs t ok, run s (save stack regs) = some (t,ok) →
    restore t = pairs regs
  result : ∀ s stack regs (u e r z : Fp), GuardWiring.inputA s = e.raw →
    GuardInlineOps.load s 440 = u.raw → GuardLive.rootBefore s = r.raw →
    GuardInlineOps.load s 216 = e.raw → GuardInlineOps.load s 256 = z.raw →
    (run s (save stack regs)).map Prod.snd = GuardHandoff.replay s stack

theorem checked : Checked := ⟨projected,invoke_at,preserved,save_at,restored,saved_result⟩

end Fastpq.Security.GuardPreReturn
