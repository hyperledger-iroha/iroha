import FastpqGuardChildFrame
import FastpqGuardRootPlan

/-! Absolute addresses for the two square-root calls. The strict
routine's SP is origin+304. Both calls subtract 224 bytes from SP
and place their two register pairs at origin+272 and origin+288. -/
namespace Fastpq.Security.GuardRootCall
open WideStack (Stack get put)
open GuardText (strict strictEntry root rootEntry)
open GuardSave (Bank CPU Op set)
open GuardChildFrame (localize)
open ReturnSave (load store)
set_option maxRecDepth 8192
set_option maxHeartbeats 140000

structure Context where
  origin : Nat
  slide : Nat
  reg : Nat → Nat

def link (c : Context) (arg : Nat) :=
  c.slide+strictEntry+4*(if arg = 744 then 159 else 183)

/-- X21 and FP are local pointers in the strict register model. -/
def caller (c : Context) : Bank := fun i =>
  if i = 29 ∨ i = 21 then (c.origin+c.reg i).toUInt64 else (c.reg i).toUInt64

def incoming (c : Context) (arg : Nat) : Bank :=
  set (set (set (caller c) 0 (c.origin+608).toUInt64) 1 (c.origin+arg).toUInt64)
    30 (link c arg).toUInt64

def save (c : Context) (s : Stack) (arg : Nat) : Stack :=
  let r := incoming c arg
  store (store s 272 (r 20,r 19)) 288 (r 29,r 30)

def reload (m : Stack) := (load m 288,load m 272)

def pairs (c : Context) (arg : Nat) :=
  let r := incoming c arg
  ((r 29,r 30),(r 20,r 19))

theorem reload_save (c : Context) (s : Stack) (arg : Nat) :
    reload (save c s arg) = pairs c arg := by
  simp (disch := decide) only [reload,save,ReturnSave.stored,ReturnSave.disjoint,pairs]

theorem saved_outside (c : Context) (s : Stack) (arg p n : Nat)
    (sep : p+n ≤ 272 ∨ 304 ≤ p) : get (save c s arg) p n = get s p n := by
  simp (disch := omega) only [save,ReturnSave.elsewhere]

def index (arg : Nat) := if arg = 744 then 158 else 182

/-- Decode ADD X0,SP, SUB X1,FP and the positive BL displacement.
The SUB immediate is unshifted and the branch displacement is in bytes. -/
def callWords (ws : List Nat) (i : Nat) : Option (Nat × Nat × Nat) := do
  let .addSP 0 out ← GuardSave.decode (← ws[i-2]?) | none
  let sub ← ws[i-1]?
  guard (sub/2^22 == 0xd1000000/2^22 && sub%1024 == 32*29+1)
  let .call jump ← GuardSave.decode (← ws[i]?) | none
  return (out,sub/1024%4096,jump)

def opening : List Op :=
  [.subSP 224,.stp 20 19 192,.stp 29 30 208,.addSP 29 208,.mov 20 1,.mov 19 0]

def closing : List Op := [.ldp 29 30 208,.ldp 20 19 192,.addSP 31 224,.ret 30]

def Linked : Prop :=
  callWords strict 158 = some (304,136,1156) ∧ callWords strict 182 = some (304,216,1060) ∧
  (root.take 6).mapM GuardSave.decode = some opening ∧
  (root.drop 104).mapM GuardSave.decode = some closing

theorem sites : Linked := ⟨rfl,rfl,rfl,rfl⟩

/-- The relative caller also decodes the following CBZ or TBZ. -/
theorem relative (arg : Nat) (site : arg = 744 ∨ arg = 664) :
    GuardRootPlan.caller (index arg) =
      some (608,arg,strictEntry+4*(index arg+1),608,if arg = 744 then 8 else 4) := by
  rcases site with rfl|rfl
  · exact GuardRootPlan.callers.1
  · exact GuardRootPlan.callers.2

def transfer (s : CPU) (out k jump : Nat) : Option CPU :=
  let t := GuardSave.step s (.addSP 0 out)
  let fp := (t.reg 29).toNat
  if k ≤ fp then
    let u := {t with pc := t.pc+4, reg := set t.reg 1 (fp-k).toUInt64}
    some (GuardSave.step u (.call jump))
  else none

def issue (c : Context) (s : Stack) (arg : Nat) : Option CPU :=
  (callWords strict (index arg)).bind fun (out,k,jump) =>
    transfer ⟨c.origin+304,c.slide+strictEntry+4*(index arg-2),caller c,s⟩ out k jump

private theorem address (n : Nat) (small : n < 2^64) : n.toUInt64.toNat = n := by
  rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt small]

private theorem caller_fp (c : Context) (fp : c.reg 29 = 880) (room : c.origin+896 < 2^64) :
    (caller c 29).toNat = c.origin+880 := by
  simp only [caller,true_or,↓reduceIte,fp]
  exact address _ (by omega)

private theorem transferred (s : Stack) (r : Bank) (origin pc k jump arg : Nat)
    (fp : (r 29).toNat = origin+880) (offset : k+arg = 880) :
    transfer ⟨origin+304,pc,r,s⟩ 304 k jump =
      some ⟨origin+304,pc+8+jump,
        set (set (set r 0 (origin+608).toUInt64) 1 (origin+arg).toUInt64)
          30 (pc+12).toUInt64,s⟩ := by
  have old : set r 0 (origin+304+304).toUInt64 29 = r 29 := rfl
  simp only [transfer,GuardSave.step,show (0 : Nat) ≠ 31 by decide,↓reduceIte,old,fp,
    show k ≤ origin+880 by omega,show origin+880-k = origin+arg by omega]

private theorem issued_at (c : Context) (s : Stack) (arg k jump : Nat)
    (fp : (caller c 29).toNat = c.origin+880)
    (decode : callWords strict (index arg) = some (304,k,jump)) (offset : k+arg = 880)
    (dest : c.slide+strictEntry+4*(index arg-2)+8+jump = c.slide+rootEntry)
    (next : c.slide+strictEntry+4*(index arg-2)+12 = link c arg) :
    issue c s arg = some ⟨c.origin+304,c.slide+rootEntry,incoming c arg,s⟩ := by
  simp only [issue,decode,Option.bind_some,transferred _ _ _ _ _ _ _ fp offset,dest,next,incoming]

theorem issued (c : Context) (s : Stack) (arg : Nat) (site : arg = 744 ∨ arg = 664)
    (fp : c.reg 29 = 880) (room : c.origin+896 < 2^64) :
    issue c s arg = some ⟨c.origin+304,c.slide+rootEntry,incoming c arg,s⟩ := by
  have valid := caller_fp c fp room
  rcases site with rfl|rfl
  · refine issued_at c s 744 136 1156 valid sites.1 (by decide) ?_ ?_
    · simp only [index,↓reduceIte,Nat.add_assoc]
      exact congrArg (c.slide + ·) (by decide +kernel)
    · rfl
  · refine issued_at c s 664 216 1060 valid sites.2.1 (by decide) ?_ ?_
    · simp only [index,show (664 : Nat) ≠ 744 by decide,↓reduceIte,Nat.add_assoc]
      exact congrArg (c.slide + ·) (by decide +kernel)
    · rfl

def enter (c : Context) (s : Stack) (arg : Nat) : Option CPU :=
  GuardSave.run ⟨c.origin+304,c.slide+rootEntry,incoming c arg,s⟩ (root.take 6)

def saveAt (c : Context) (s : Stack) (arg : Nat) : Stack :=
  let r := incoming c arg
  store (store s (c.origin+272) (r 20,r 19)) (c.origin+288) (r 29,r 30)

def active (c : Context) (arg : Nat) : Bank :=
  let r := incoming c arg
  set (set (set r 29 (c.origin+288).toUInt64) 20 (r 1)) 19 (r 0)

private theorem start (s : Stack) (origin pc : Nat) (r : Bank) :
    GuardSave.run ⟨origin+304,pc,r,s⟩ (root.take 6) =
      some ⟨origin+80,pc+24,set (set (set r 29 (origin+288).toUInt64) 20 (r 1)) 19 (r 0),
        store (store s (origin+272) (r 20,r 19)) (origin+288) (r 29,r 30)⟩ := by
  rw [GuardSave.run,sites.2.2.1]
  simp [opening,GuardSave.step,GuardSave.set,show origin+304-224 = origin+80 by omega,
    Nat.add_assoc]

theorem entered (c : Context) (s : Stack) (arg : Nat) :
    enter c s arg = some ⟨c.origin+80,c.slide+rootEntry+24,active c arg,saveAt c s arg⟩ :=
  start s c.origin (c.slide+rootEntry) (incoming c arg)

private theorem put_at (origin : Nat) (s : Stack) (p : Nat) (bs : NoritoProof.Bytes) :
    localize origin (put s (origin+p) bs) = put (localize origin s) p bs := by
  funext i
  simp only [GuardChildFrame.localize,WideStack.put,Nat.add_le_add_iff_left,Nat.add_sub_add_left]

private theorem store_at (origin : Nat) (s : Stack) (p : Nat) (r : ReturnSave.Row) :
    localize origin (store s (origin+p) r) = store (localize origin s) p r := by
  simp only [ReturnSave.store,ChallengeStack.pair,Nat.add_assoc,put_at]

private theorem load_at (origin : Nat) (s : Stack) (p : Nat) :
    load s (origin+p) = load (localize origin s) p := by
  simp only [ReturnSave.load,ChallengeStack.word,WideStack.get,GuardChildFrame.localize,Nat.add_assoc]

theorem save_local (c : Context) (s : Stack) (arg : Nat) :
    localize c.origin (saveAt c s arg) = save c (localize c.origin s) arg := by
  simp only [saveAt,save,store_at]

theorem save_outside (c : Context) (s : Stack) (arg i : Nat)
    (sep : i < c.origin+272 ∨ c.origin+304 ≤ i) : saveAt c s arg i = s i := by
  simp (disch := (rw [CompactFields.width];omega)) only
    [saveAt,ReturnSave.store,ChallengeStack.pair,WideStack.outside]

theorem link_pc (c : Context) (arg : Nat) (valid : ScalarLink.Valid c.slide) :
    (incoming c arg 30).toNat = link c arg := by
  have hi := valid.2
  unfold ScalarLink.base ScalarLink.span at hi
  have fit : link c arg < 2^64 := by
    unfold link strictEntry
    split <;> omega
  exact address (link c arg) fit

/-- X20 and X19 retain the argument and output addresses throughout
the helper. FP points at the high pair and X21 keeps the strict base. -/
theorem pointers (c : Context) (arg : Nat) (site : arg = 744 ∨ arg = 664)
    (base : c.reg 21 = 560) (room : c.origin+896 < 2^64) (valid : ScalarLink.Valid c.slide) :
    (active c arg 19).toNat = c.origin+608 ∧ (active c arg 20).toNat = c.origin+arg ∧
    (active c arg 21).toNat = c.origin+560 ∧ (active c arg 29).toNat = c.origin+288 ∧
    (active c arg 30).toNat = link c arg := by
  have values : active c arg 19 = (c.origin+608).toUInt64 ∧
      active c arg 20 = (c.origin+arg).toUInt64 ∧ active c arg 21 = (c.origin+560).toUInt64 ∧
      active c arg 29 = (c.origin+288).toUInt64 ∧ active c arg 30 = incoming c arg 30 := by
    simp [active,incoming,caller,GuardSave.set,base]
  obtain ⟨a,b,d,e,f⟩ := values
  rw [a,b,d,e,f,link_pc c arg valid]
  exact ⟨address _ (by omega),address _ (by omega),address _ (by omega),
    address _ (by omega),rfl⟩

def leave (c : Context) (m : Stack) (last : Bank) : Option CPU :=
  GuardSave.run ⟨c.origin+80,c.slide+rootEntry+4*104,last,m⟩ (root.drop 104)

def restored (rows : ReturnSave.Row × ReturnSave.Row) : GuardSave.Saved :=
  ⟨rows.2.1,rows.2.2,rows.1.1,rows.1.2⟩

theorem left (c : Context) (m : Stack) (last : Bank) :
    let v := restored (reload (localize c.origin m))
    leave c m last = some ⟨c.origin+304,v.x30.toNat,GuardSave.reload last v,m⟩ := by
  rw [leave,GuardSave.run,sites.2.2.2]
  simp only [Option.map_some,closing,List.foldl_cons,List.foldl_nil,GuardSave.step,
    ↓reduceIte,Nat.add_assoc,load_at]
  rfl

private theorem installed (last r : Bank) :
    GuardSave.saved (GuardSave.reload last (GuardSave.saved r)) = GuardSave.saved r ∧
    GuardSave.reload last (GuardSave.saved r) 0 = last 0 := by
  simp [GuardSave.saved,GuardSave.reload,GuardSave.set]

theorem resumed (c : Context) (m : Stack) (arg : Nat) (last : Bank)
    (valid : ScalarLink.Valid c.slide) (h : reload (localize c.origin m) = pairs c arg) :
    let bank := GuardSave.reload last (GuardSave.saved (incoming c arg))
    leave c m last = some ⟨c.origin+304,link c arg,bank,m⟩ ∧
    GuardSave.saved bank = GuardSave.saved (incoming c arg) ∧ bank 0 = last 0 := by
  refine ⟨?_,installed last (incoming c arg)⟩
  rw [left,h]
  exact congrArg (fun pc => some (GuardSave.CPU.mk (c.origin+304) pc
    (GuardSave.reload last (GuardSave.saved (incoming c arg))) m)) (link_pc c arg valid)

/-- Feed the decoded BL result directly to the callee's first SUB. -/
def beginCall (c : Context) (s : Stack) (arg : Nat) :=
  (issue c s arg).bind fun cpu => GuardSave.run cpu (root.take 6)

theorem started (c : Context) (s : Stack) (arg : Nat) (site : arg = 744 ∨ arg = 664)
    (fp : c.reg 29 = 880) (room : c.origin+896 < 2^64) :
    beginCall c s arg = some ⟨c.origin+80,c.slide+rootEntry+24,active c arg,saveAt c s arg⟩ := by
  rw [beginCall,issued c s arg site fp room,Option.bind_some]
  exact entered c s arg

theorem returned (c : Context) (s m : Stack) (arg : Nat) (last : Bank)
    (valid : ScalarLink.Valid c.slide)
    (h : ∀ i, 272 ≤ i → i < 304 → m (c.origin+i) = saveAt c s arg (c.origin+i)) :
    let bank := GuardSave.reload last (GuardSave.saved (incoming c arg))
    leave c m last = some ⟨c.origin+304,link c arg,bank,m⟩ ∧
    GuardSave.saved bank = GuardSave.saved (incoming c arg) ∧ bank 0 = last 0 := by
  apply resumed _ _ _ _ valid
  have keep (p : Nat) (lo : 272 ≤ p) (hi : p+8 ≤ 304) :
      get (localize c.origin m) p 8 = get (localize c.origin (saveAt c s arg)) p 8 := by
    apply List.map_congr_left
    intro i hi'
    have bound := List.mem_range.mp hi'
    exact h _ (by omega) (by omega)
  have eq : reload (localize c.origin m) = reload (localize c.origin (saveAt c s arg)) := by
    simp (disch := decide) only [reload,ReturnSave.load,ChallengeStack.word,keep]
  rw [eq,save_local,reload_save]

structure Checked : Prop where
  code : Linked
  sites : ∀ arg, arg = 744 ∨ arg = 664 →
    GuardRootPlan.caller (index arg) =
      some (608,arg,strictEntry+4*(index arg+1),608,if arg = 744 then 8 else 4)
  slots : ∀ c s arg, reload (save c s arg) = pairs c arg
  localRange : ∀ c s arg p n, p+n ≤ 272 ∨ 304 ≤ p → get (save c s arg) p n = get s p n
  localBytes : ∀ c s arg, localize c.origin (saveAt c s arg) = save c (localize c.origin s) arg
  footprint : ∀ c s arg i, i < c.origin+272 ∨ c.origin+304 ≤ i → saveAt c s arg i = s i
  call : ∀ c s arg, arg = 744 ∨ arg = 664 → c.reg 29 = 880 → c.origin+896 < 2^64 →
    issue c s arg = some ⟨c.origin+304,c.slide+rootEntry,incoming c arg,s⟩
  entry : ∀ c s arg, enter c s arg =
    some ⟨c.origin+80,c.slide+rootEntry+24,active c arg,saveAt c s arg⟩
  combined : ∀ c s arg, arg = 744 ∨ arg = 664 → c.reg 29 = 880 → c.origin+896 < 2^64 →
    beginCall c s arg = some ⟨c.origin+80,c.slide+rootEntry+24,active c arg,saveAt c s arg⟩
  addresses : ∀ c arg, arg = 744 ∨ arg = 664 → c.reg 21 = 560 →
    c.origin+896 < 2^64 → ScalarLink.Valid c.slide →
    (active c arg 19).toNat = c.origin+608 ∧ (active c arg 20).toNat = c.origin+arg ∧
    (active c arg 21).toNat = c.origin+560 ∧ (active c arg 29).toNat = c.origin+288 ∧
    (active c arg 30).toNat = link c arg
  exit : ∀ c m last, let v := restored (reload (localize c.origin m))
    leave c m last = some ⟨c.origin+304,v.x30.toNat,GuardSave.reload last v,m⟩
  resume : ∀ c m arg last, ScalarLink.Valid c.slide → reload (localize c.origin m) = pairs c arg →
    let bank := GuardSave.reload last (GuardSave.saved (incoming c arg))
    leave c m last = some ⟨c.origin+304,link c arg,bank,m⟩ ∧
    GuardSave.saved bank = GuardSave.saved (incoming c arg) ∧ bank 0 = last 0
  fromBytes : ∀ c s m arg last, ScalarLink.Valid c.slide →
    (∀ i, 272 ≤ i → i < 304 → m (c.origin+i) = saveAt c s arg (c.origin+i)) →
    let bank := GuardSave.reload last (GuardSave.saved (incoming c arg))
    leave c m last = some ⟨c.origin+304,link c arg,bank,m⟩ ∧
    GuardSave.saved bank = GuardSave.saved (incoming c arg) ∧ bank 0 = last 0

theorem checked : Checked :=
  ⟨sites,relative,reload_save,saved_outside,save_local,save_outside,issued,entered,started,
    pointers,left,resumed,returned⟩

end Fastpq.Security.GuardRootCall
