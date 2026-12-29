import FastpqGuardKeyFrame
import FastpqGuardPreReturn

/-! Absolute stack addresses at the strict verifier's call to the
preimage test. The strict caller uses SP = origin+304 and FP = origin+880.
The callee sets FP to origin+288. Its first 240 bytes are scratch and
the next 64 store the four pairs recovered before RET. -/
namespace Fastpq.Security.GuardChildFrame
open WideStack (Stack get put)
open GuardText (strict strictEntry preimage preimageEntry)
open GuardSave (Bank CPU Op set)
open GuardPreReturn (restore)
open ReturnSave (load store)
set_option maxRecDepth 16384
set_option maxHeartbeats 180000

def localize (origin : Nat) (s : Stack) : Stack := fun i => s (origin+i)

theorem same_origin (origin : Nat) (s : Stack) :
    GuardKeyFrame.localize (origin+896) s = localize origin s := by
  unfold GuardKeyFrame.localize localize
  rw [Nat.add_sub_cancel]

def opening : List Op :=
  [.subSP 304,.stp 28 27 240,.stp 22 21 256,.stp 20 19 272,.stp 29 30 288,
   .addSP 29 288,.mov 19 2,.mov 20 1,.mov 21 0]

def closing : List Op :=
  [.ldp 29 30 288,.ldp 20 19 272,.ldp 22 21 256,.ldp 28 27 240,.addSP 31 304,.ret 30]

def Linked : Prop :=
  (preimage.take 9).mapM GuardSave.decode = some opening ∧
  (preimage.drop 163).mapM GuardSave.decode = some closing

theorem sites : Linked := ⟨rfl,rfl⟩

def enter (s : Stack) (origin slide : Nat) (r : Bank) : Option CPU :=
  GuardSave.run ⟨origin+304,slide+preimageEntry,r,s⟩ (preimage.take 9)

def leave (m : Stack) (origin slide : Nat) (last : Bank) : Option CPU :=
  GuardSave.run ⟨origin,slide+preimageEntry+4*163,last,m⟩ (preimage.drop 163)

def active (r : Bank) (origin : Nat) : Bank :=
  set (set (set (set r 29 (origin+288).toUInt64) 19 (r 2)) 20 (r 1)) 21 (r 0)

def saveAt (s : Stack) (origin : Nat) (r : Bank) :=
  GuardPre.saves.foldl (fun t p => store t (origin+p.2.2) (r p.1,r p.2.1)) s

theorem entered (s : Stack) (origin slide : Nat) (r : Bank) :
    enter s origin slide r =
      some ⟨origin,slide+preimageEntry+4*9,active r origin,saveAt s origin r⟩ := by
  rw [enter,GuardSave.run,sites.1]
  simp only [Option.map_some,opening,List.foldl_cons,List.foldl_nil,GuardSave.step,
    show (29 : Nat) ≠ 31 by decide,↓reduceIte,Nat.add_sub_cancel]
  rfl

private theorem put_at (origin : Nat) (s : Stack) (p : Nat) (bs : NoritoProof.Bytes) :
    localize origin (put s (origin+p) bs) = put (localize origin s) p bs := by
  funext i
  simp only [localize,WideStack.put,Nat.add_le_add_iff_left,Nat.add_sub_add_left]

private theorem store_at (origin : Nat) (s : Stack) (p : Nat) (r : ReturnSave.Row) :
    localize origin (store s (origin+p) r) = store (localize origin s) p r := by
  simp only [ReturnSave.store,ChallengeStack.pair,Nat.add_assoc,put_at]

private theorem load_at (origin : Nat) (s : Stack) (p : Nat) :
    load s (origin+p) = load (localize origin s) p := by
  simp only [ReturnSave.load,ChallengeStack.word,WideStack.get,localize,Nat.add_assoc]

theorem save_local (origin : Nat) (s : Stack) (r : Bank) :
    localize origin (saveAt s origin r) = GuardPreReturn.save (localize origin s) r := by
  simp only [saveAt,GuardPreReturn.save,GuardPre.saves,List.foldl_cons,List.foldl_nil,store_at]

theorem save_outside (origin : Nat) (s : Stack) (r : Bank) (i : Nat)
    (hi : i < origin+240 ∨ origin+304 ≤ i) : saveAt s origin r i = s i := by
  simp (disch := (rw [CompactFields.width];omega)) only
    [saveAt,GuardPre.saves,List.foldl_cons,List.foldl_nil,ReturnSave.store,
     ChallengeStack.pair,WideStack.outside]

private def setPair (r : Bank) (a b : Nat) (row : ReturnSave.Row) :=
  set (set r a row.1) b row.2

private def install (last : Bank) (fp x20 x22 x28 : ReturnSave.Row) : Bank :=
  let r := setPair last 29 30 fp
  let r := setPair r 20 19 x20
  let r := setPair r 22 21 x22
  setPair r 28 27 x28

def reload (last r : Bank) :=
  install last (r 29,r 30) (r 20,r 19) (r 22,r 21) (r 28,r 27)

private theorem back (m : Stack) (origin slide : Nat) (last : Bank) :
    let t := localize origin m
    let bank := install last (load t 288) (load t 272) (load t 256) (load t 240)
    leave m origin slide last = some ⟨origin+304,(load t 288).2.toNat,bank,m⟩ := by
  rw [leave,GuardSave.run,sites.2]
  simp only [Option.map_some,closing,List.foldl_cons,List.foldl_nil,GuardSave.step,
    ↓reduceIte,load_at]
  rfl

theorem left (m : Stack) (origin slide : Nat) (r last : Bank)
    (h : restore (localize origin m) = GuardPreReturn.pairs r) :
    leave m origin slide last = some ⟨origin+304,(r 30).toNat,reload last r,m⟩ := by
  let t := localize origin m
  change [load t 288,load t 272,load t 256,load t 240] =
    [(r 29,r 30),(r 20,r 19),(r 22,r 21),(r 28,r 27)] at h
  simp only [List.cons.injEq,and_true] at h
  rw [back,h.1,h.2.1,h.2.2.1,h.2.2.2]
  rfl

private theorem kept (s m : Stack) (p : Nat) (lo : 240 ≤ p) (hi : p+16 ≤ 304)
    (h : ∀ i, 240 ≤ i → i < 304 → m i = s i) : load m p = load s p := by
  have word (a : Nat) (a0 : p ≤ a) (a1 : a+8 ≤ p+16) : get m a 8 = get s a 8 := by
    apply List.map_congr_left
    intro j hj
    have b := List.mem_range.mp hj
    exact h _ (by omega) (by omega)
  simp (disch := omega) only [ReturnSave.load,ChallengeStack.word,word]

theorem restored (s m : Stack) (origin : Nat) (r : Bank)
    (h : ∀ i, 240 ≤ i → i < 304 → localize origin m i =
      GuardPreReturn.save (localize origin s) r i) : restore (localize origin m) = GuardPreReturn.pairs r := by
  change [load (localize origin m) 288,load (localize origin m) 272,
    load (localize origin m) 256,load (localize origin m) 240] =
    [(r 29,r 30),(r 20,r 19),(r 22,r 21),(r 28,r 27)]
  simp (disch := first | exact h | decide) only [kept (GuardPreReturn.save (localize origin s) r)
    (localize origin m)]
  simp (disch := decide) only [GuardPreReturn.save,GuardPre.saves,List.foldl_cons,List.foldl_nil,
    ReturnSave.disjoint,ReturnSave.stored]

private theorem installed (last r : Bank) : GuardPreReturn.pairs (reload last r) = GuardPreReturn.pairs r ∧
    reload last r 0 = last 0 := by
  simp [GuardPreReturn.pairs,GuardPre.saves,reload,install,setPair,GuardSave.set]

theorem resumed (s m : Stack) (origin slide : Nat) (r last : Bank)
    (link : (r 30).toNat = slide+strictEntry+4*360)
    (h : ∀ i, 240 ≤ i → i < 304 → localize origin m i =
      GuardPreReturn.save (localize origin s) r i) :
    leave m origin slide last =
      some ⟨origin+304,slide+strictEntry+4*360,reload last r,m⟩ ∧
    GuardPreReturn.pairs (reload last r) = GuardPreReturn.pairs r ∧ reload last r 0 = last 0 := by
  refine ⟨?_,installed last r⟩
  rw [left m origin slide r last (restored s m origin r h),link]

/-- Word 356 subtracts an immediate from the strict FP into X0. The
next two words use SP to prepare X1 and X2. BL has a negative displacement. -/
def site : Option (Nat × List Op × Nat) := do
  let sub := strict[356]!
  guard (sub/2^22 == 0xd1000000/2^22 && sub%1024 == 32*29)
  let ops ← ((strict.drop 357).take 2).mapM GuardSave.decode
  let bl := strict[359]!
  guard (bl/2^26 == 37)
  return (sub/1024%4096,ops,bl)

theorem site_eq : site = some (216,[.addSP 1 304,.addSP 2 216],0x97fffdf0) := by
  decide +kernel

def issue (s : Stack) (origin slide : Nat) (r : Bank) : Option CPU :=
  site.bind fun (k,ops,bl) =>
    let fp := (r 29).toNat
    if k ≤ fp then
      let t := ops.foldl GuardSave.step
        ⟨origin+304,slide+strictEntry+4*357,set r 0 (fp-k).toUInt64,s⟩
      some {t with pc := GuardControl.target t.pc bl,reg := set t.reg 30 (t.pc+4).toUInt64}
    else none

def parameters (r : Bank) (origin slide : Nat) :=
  let r := set r 0 (origin+GuardPre.upSlot).toUInt64
  let r := set r 1 (origin+GuardPre.wpSlot).toUInt64
  let r := set r 2 (origin+GuardPre.eSlot).toUInt64
  set r 30 (slide+strictEntry+4*360).toUInt64

theorem same_fp (r : Bank) (origin slide : Nat) : parameters r origin slide 29 = r 29 := rfl

theorem caller_pairs (r : Bank) (origin slide : Nat) :
    GuardPreReturn.pairs (parameters r origin slide) =
      [(r 29,(slide+strictEntry+4*360).toUInt64),(r 20,r 19),(r 22,r 21),(r 28,r 27)] := rfl

theorem issued (s : Stack) (origin slide : Nat) (r : Bank) (fp : (r 29).toNat = origin+880) :
    issue s origin slide r = some ⟨origin+304,slide+preimageEntry,parameters r origin slide,s⟩ := by
  have target : GuardControl.target (slide+strictEntry+4*359) 0x97fffdf0 =
      slide+preimageEntry := by
    have siteTarget : GuardControl.target (strictEntry+4*359) 0x97fffdf0 = preimageEntry :=
      by decide +kernel
    rw [Nat.add_assoc,GuardControl.shifted _ _ _ (by decide +kernel),siteTarget]
  simp only [issue,site_eq,Option.bind_some,fp,show 216 ≤ origin+880 by omega,
    ↓reduceIte,List.foldl_cons,List.foldl_nil,GuardSave.step,
    show (1 : Nat) ≠ 31 by decide,show (2 : Nat) ≠ 31 by decide,
    show origin+880-216 = origin+664 by omega]
  exact congrArg (fun pc => some (GuardSave.CPU.mk (origin+304) pc
    (parameters r origin slide) s)) target

private theorem address (n : Nat) (small : n < 2^64) : n.toUInt64.toNat = n := by
  rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt small]

theorem link_pc (r : Bank) (origin slide : Nat) (valid : ScalarLink.Valid slide) :
    (parameters r origin slide 30).toNat = slide+strictEntry+4*360 := by
  have hi := valid.2
  unfold ScalarLink.base ScalarLink.span at hi
  exact address (slide+strictEntry+4*360) (by unfold strictEntry;omega)

theorem pointers (r : Bank) (origin slide : Nat) (room : origin+896 < 2^64)
    (valid : ScalarLink.Valid slide) :
    let regs := active (parameters r origin slide) origin
    (regs 19).toNat = origin+GuardPre.eSlot ∧ (regs 20).toNat = origin+GuardPre.wpSlot ∧
    (regs 21).toNat = origin+GuardPre.upSlot ∧ (regs 29).toNat = origin+288 ∧
    (regs 30).toNat = slide+strictEntry+4*360 := by
  have inRegs (x : Bank) :
      active x origin 19 = x 2 ∧ active x origin 20 = x 1 ∧ active x origin 21 = x 0 ∧
      active x origin 29 = (origin+288).toUInt64 ∧ active x origin 30 = x 30 := by
    simp [active,GuardSave.set]
  obtain ⟨a,b,c,d,e⟩ := inRegs (parameters r origin slide)
  have args : parameters r origin slide 2 = (origin+GuardPre.eSlot).toUInt64 ∧
      parameters r origin slide 1 = (origin+GuardPre.wpSlot).toUInt64 ∧
      parameters r origin slide 0 = (origin+GuardPre.upSlot).toUInt64 := by
    simp [parameters,GuardSave.set]
  simp only [a,b,c,d,e,args.1,args.2.1,args.2.2,link_pc _ _ _ valid,and_true]
  exact ⟨address _ (by unfold GuardPre.eSlot;omega),address _ (by unfold GuardPre.wpSlot;omega),
    address _ (by unfold GuardPre.upSlot;omega),address _ (by omega)⟩

/-- The projected stack still contains the actual eight words read
by the LDPs, even after all local packing and comparison writes. -/
theorem from_run (s m : Stack) (origin slide : Nat) (r last : Bank)
    (state : GuardInlineOps.State) (ok : Bool)
    (link : (r 30).toNat = slide+strictEntry+4*360)
    (h : GuardPreReturn.run state (GuardPreReturn.save (localize origin s) r) =
      some (localize origin m,ok)) :
    leave m origin slide last = some ⟨origin+304,slide+strictEntry+4*360,reload last r,m⟩ ∧
    GuardPreReturn.pairs (reload last r) = GuardPreReturn.pairs r ∧ reload last r 0 = last 0 := by
  exact resumed s m origin slide r last link fun i lo hi =>
    GuardPreReturn.outside state _ _ ok h i (.inl ⟨lo,hi⟩)

structure Checked : Prop where
  code : Linked
  base : ∀ origin s, GuardKeyFrame.localize (origin+896) s = localize origin s
  fp : ∀ r origin slide, parameters r origin slide 29 = r 29
  registers : ∀ r origin slide, GuardPreReturn.pairs (parameters r origin slide) =
    [(r 29,(slide+strictEntry+4*360).toUInt64),(r 20,r 19),(r 22,r 21),(r 28,r 27)]
  branch : ∀ s origin slide (r : Bank), (r 29).toNat = origin+880 →
    issue s origin slide r = some ⟨origin+304,slide+preimageEntry,parameters r origin slide,s⟩
  entry : ∀ s origin slide r, enter s origin slide r =
    some ⟨origin,slide+preimageEntry+4*9,active r origin,saveAt s origin r⟩
  addresses : ∀ r origin slide, origin+896 < 2^64 → ScalarLink.Valid slide →
    let regs := active (parameters r origin slide) origin
    (regs 19).toNat = origin+GuardPre.eSlot ∧ (regs 20).toNat = origin+GuardPre.wpSlot ∧
    (regs 21).toNat = origin+GuardPre.upSlot ∧ (regs 29).toNat = origin+288 ∧
    (regs 30).toNat = slide+strictEntry+4*360
  writes : ∀ origin s r, localize origin (saveAt s origin r) =
    GuardPreReturn.save (localize origin s) r
  footprint : ∀ origin s r i, i < origin+240 ∨ origin+304 ≤ i → saveAt s origin r i = s i
  exit : ∀ m origin slide r last, restore (localize origin m) = GuardPreReturn.pairs r →
    leave m origin slide last = some ⟨origin+304,(r 30).toNat,reload last r,m⟩
  resume : ∀ s m origin slide (r last : Bank), (r 30).toNat = slide+strictEntry+4*360 →
    (∀ i, 240 ≤ i → i < 304 → localize origin m i = GuardPreReturn.save (localize origin s) r i) →
    leave m origin slide last = some ⟨origin+304,slide+strictEntry+4*360,reload last r,m⟩ ∧
    GuardPreReturn.pairs (reload last r) = GuardPreReturn.pairs r ∧ reload last r 0 = last 0
  executed : ∀ s m origin slide (r last : Bank) state ok, (r 30).toNat = slide+strictEntry+4*360 →
    GuardPreReturn.run state (GuardPreReturn.save (localize origin s) r) =
      some (localize origin m,ok) →
    leave m origin slide last = some ⟨origin+304,slide+strictEntry+4*360,reload last r,m⟩ ∧
    GuardPreReturn.pairs (reload last r) = GuardPreReturn.pairs r ∧ reload last r 0 = last 0

theorem checked : Checked :=
  ⟨sites,same_origin,same_fp,caller_pairs,issued,entered,pointers,save_local,save_outside,left,resumed,from_run⟩

end Fastpq.Security.GuardChildFrame
