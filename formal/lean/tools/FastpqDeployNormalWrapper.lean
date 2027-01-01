import FastpqDeployNormalWrapperRead

/-! Compose the setup and wrapper with the projected dispatcher. A
successful check returns to the ordinary caller with a byte at SP+160.
A failed check stops at the BL destination of the error service. -/
namespace Fastpq.Security.DeployFlow.Normal
open GuardSave (CPU)
open WideStack (Stack get)
open DeployConsumer (Image)
open DeployService (Locations)
open DeployAdmission (Ready)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open SignatureInput (verifyEd)
open DecoderRefinement (writeLE)
open IteratorMapping (Process)
open DeployVerify (Work)
open ReturnSave (load)
set_option maxHeartbeats 1400000
set_option maxRecDepth 30000

def run (s cache : Nat) (u : Work) (reg : Nat → ImportBinder.Bank)
    (prior : Process) (a : CPU) : Option CPU := do
  let b ← enter s a
  let fin ← invoke s cache u reg prior b
  let t ← choose s fin
  finish s t

noncomputable section
structure Outcome (disk : Stack) (s : Nat) (a out : CPU) (code : Nat) (yes : Bool) : Prop where
  image : Image disk out.mem (a.sp-64-528-1216) s
  tag : get out.mem (a.sp-64) 8 = writeLE 8 code
  success : yes = true → out.pc = s+0x105bc3ed0 ∧ out.sp = a.sp ∧ out.mem (a.sp+160) = 255 ∧
    ∀ i, 19 ≤ i → i ≤ 29 → out.reg i = a.reg i
  failure : yes = false → out.pc = s+0x107e01104 ∧ out.sp = a.sp-64 ∧
    (out.reg 0).toNat = out.sp ∧ (out.reg 8).toNat = a.sp+160 ∧
    (out.reg 30).toNat = s+0x107d7e564

variable {disk : Stack} {s cache code : Nat} {a b t : CPU} {kp sigp : UInt64}
  {k sig : Bytes} {msg : Hash}

private theorem rows (h : ∀ i, a.sp-64+32 ≤ i → i < a.sp-64+64 → t.mem i = saved s a i)
    (sp : t.sp = a.sp-64) :
    load t.mem (t.sp+48) = (a.reg 29,(s+0x105bc3ed0).toUInt64) ∧
    load t.mem (t.sp+32) = (a.reg 20,a.reg 19) := by
  have read (p : Nat) (lo : a.sp-64+32 ≤ p) (hi : p+8 ≤ a.sp-64+64) :
      get t.mem p 8 = get (saved s a) p 8 := by
    apply List.map_congr_left
    intro i hi
    have := List.mem_range.mp hi
    exact h _ (by omega) (by omega)
  have pair (p : Nat) (lo : a.sp-64+32 ≤ p) (hi : p+16 ≤ a.sp-64+64) :
      load t.mem p = load (saved s a) p := by
    simp (disch := omega) only [load,ChallengeStack.word,read]
  simp (disch := omega) only [sp,pair,saved,ReturnSave.stored,ReturnSave.disjoint,and_self]

private theorem success (ok : check disk = true) (l : Locations s cache)
    (args : Before s cache a kp sigp k sig msg)
    (e : Entered disk s cache a b kp sigp k sig msg)
    (r : Returned disk s b t code) (yes : verifyEd k msg sig = true)
    (eq : b = initial s a) (atPC : (selected s code t).pc = s+0x107d7e568) :
    ∃ out, finish s (selected s code t) = some out ∧ Outcome disk s a out code (verifyEd k msg sig) := by
  have deep := args.frame.deep
  have fit := args.stackFits
  have gap := args.away
  have lim : s+0x118d08000 ≤ 2^64 := l.fit
  have sp := r.stack.trans e.stack
  have addr : (t.reg 19).toNat = a.sp+160 := by
    rw [r.regs 19 (by decide) (by decide),e.x19]; exact GuardPowerBytes.repr (by omega)
  let v := stamped s (selected s code t)
  have keep (i : Nat) (ne : i ≠ a.sp+160) : v.mem i = t.mem i :=
    WideStack.outside t.mem (t.reg 19).toNat [255] i (by simp only [List.length_cons,List.length_nil]; omega)
  have image : Image disk v.mem (b.sp-528-1216) s :=
    ⟨r.image.accepted,r.image.layout,r.image.text.afterReturn (fun i lo hi => keep i (by omega))⟩
  have spill (i : Nat) (lo : a.sp-64+32 ≤ i) (hi : i < a.sp-64+64) :
      v.mem i = saved s a i := by
    rw [keep i (by omega),r.kept i (by rw [e.stack]; exact lo),e.mem]
  obtain ⟨top,low⟩ := rows spill (show v.sp = a.sp-64 from sp)
  have ret := GuardPowerBytes.repr (n:=s+0x105bc3ed0) (by omega)
  refine ⟨pop v,exit_eq (a:=selected s code t) ok r.image atPC image,?_,?_,?_,fun no => Bool.noConfusion (yes.symm.trans no)⟩
  · rw [← e.stack]; exact image
  · change get v.mem (a.sp-64) 8 = _
    rw [← e.stack,← r.tag]
    apply List.map_congr_left
    intro i hi
    have := List.mem_range.mp hi
    exact keep _ (by rw [e.stack];omega)
  · intro _
    change (load v.mem (v.sp+48)).2.toNat = _ ∧ v.sp+64 = _ ∧ v.mem _ = _ ∧ _
    rw [top]
    refine ⟨ret,by change t.sp+64 = _;omega,?_,?_⟩
    · change WideStack.put t.mem (t.reg 19).toNat [255] (a.sp+160) = _
      simp [addr,WideStack.put]
    · intro i lo hi
      simp only [pop,top,low,DeployConsumerFrame.pair,GuardSave.set]
      split
      · subst i; rfl
      split
      · subst i; rfl
      split
      · omega
      split
      · subst i; rfl
      change GuardSave.set (GuardSave.set t.reg 8 code.toUInt64) 8 255 i = _
      simp only [GuardSave.set,show i ≠ 8 by omega,↓reduceIte]
      rw [r.regs i lo (by omega)]
      rw [eq]
      simp only [initial,atWrapper,GuardSave.set,show i ≠ 8 by omega,show i ≠ 0 by omega,
        show i ≠ 1 by omega,show i ≠ 2 by omega,show i ≠ 3 by omega,show i ≠ 19 by omega,
        show i ≠ 29 by omega,show i ≠ 30 by omega,↓reduceIte]

private theorem failed (ok : check disk = true) (l : Locations s cache)
    (args : Before s cache a kp sigp k sig msg)
    (e : Entered disk s cache a b kp sigp k sig msg)
    (r : Returned disk s b t code) (no : verifyEd k msg sig ≠ true)
    (atPC : (selected s code t).pc = s+0x107d7e558) :
    ∃ out, finish s (selected s code t) = some out ∧ Outcome disk s a out code (verifyEd k msg sig) := by
  have lim : s+0x118d08000 ≤ 2^64 := l.fit
  have room := args.stackFits
  have stk := r.stack.trans e.stack
  refine ⟨failure s (selected s code t),fail_eq (a:=selected s code t) ok r.image atPC,
    ?_,?_,fun yes => (no yes).elim,?_⟩
  · rw [← e.stack]; exact r.image
  · rw [← e.stack]; exact r.tag
  · intro _
    refine ⟨rfl,stk,GuardPowerBytes.repr (n:=t.sp) (by omega),?_,
      GuardPowerBytes.repr (n:=s+0x107d7e564) (by omega)⟩
    change (t.reg 19).toNat = _
    rw [r.regs 19 (by decide) (by decide),e.x19]
    exact GuardPowerBytes.repr (by omega)

theorem executed (ok : check disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-64-528-1216) s) (ready : Ready disk a.mem s cache)
    (pos : a.pc = s+entry) (args : Before s cache a kp sigp k sig msg)
    (u : Work) (reg : Nat → ImportBinder.Bank) (prior : Process) :
    ∃ out, run s cache u reg prior a = some out ∧
      Outcome disk s a out (ReturnPath.tag k sig msg) (verifyEd k msg sig) := by
  obtain ⟨b,go,e⟩ := arrived ok l img ready pos args
  obtain ⟨t,call,r⟩ := invoked ok l e.image e.ready e.pos e.input e.x8 e.output u reg prior
  let code := ReturnPath.tag k sig msg
  have bound : code < 2^64 := by unfold code ReturnPath.tag; split; split <;> decide; decide
  have tag : get t.mem t.sp 8 = writeLE 8 code := by rw [r.stack]; exact r.tag
  have room : t.sp+8 ≤ 2^64 := by rw [r.stack,e.stack]; have := args.stackFits; omega
  have load := chosen ok r.image (r.position.trans e.link) room bound tag
  have branch : ∃ out, finish s (selected s code t) = some out ∧
      Outcome disk s a out code (verifyEd k msg sig) := by
    by_cases yes : verifyEd k msg sig = true
    · have eq := Option.some.inj (go.symm.trans (enter_eq ok img pos args.fp))
      exact success ok l args e r yes eq (by simp only [selected,code,ReturnPath.success,yes,↓reduceIte])
    · exact failed ok l args e r yes (by simp only [selected,code,ReturnPath.success,yes,Bool.false_eq_true,↓reduceIte])
  obtain ⟨out,exit,result⟩ := branch
  exact ⟨out,DeployWide.bindAt go (DeployWide.bindAt call (DeployWide.bindAt load exit)),result⟩

#print axioms executed
end
end Fastpq.Security.DeployFlow.Normal
