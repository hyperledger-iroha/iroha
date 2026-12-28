import FastpqIteratorContinuity
import FastpqIteratorProcess

/-! A single process map through every selected-effect iterator call.
The initial layout must leave the provider image disjoint from the
admitted verifier inputs. Stack and cursor bytes are initialized once.
The byte process checks every store and fetch at its time of use.

The caller selects the next register bank from the preceding return
registers. Intervening caller stores, allocation, dynamic loading and
the compiled verifier body are outside this abstraction. The accepted
child consumes the actual process bytes through BundleVerify.enter. -/
namespace Fastpq.Security.ProcessContinuity
open IteratorMapping (Process Valid Completion load resolver)
open IteratorProcess (Backed localArea descriptor noStores Preserves Outside Clear
  check access address ops byte cpu Cpu)
open IteratorFlat (Bank State Op Placement safe triple enter set takePath stopPath)
open IteratorProcess (launch returned cursorAt dispatch)
open IteratorAdmission (Input Prepared memory)
open IteratorContinuity (At initial)
open MappedSelection (Changes linkReg head)
open NoritoProof (Bytes)
set_option maxHeartbeats 2100000
set_option maxRecDepth 16384
noncomputable section

variable {b sp ptr i : Nat} {m m' prior : Process} {rest : Completion}
    {u : Input} {t : Prepared} {mem regs : Bank}

private theorem terminalOps : ops stopPath =
  [(26,.sub 31 31 80),(27,.stp),(28,.add 29 31 64),(29,.store 0 31 24 false),
    (30,.call 67108834),(0,.sub 31 31 32),(1,.store 0 31 0 false),(2,.load 8 0 0 false),
    (3,.store 8 31 8 false),(4,.load 8 0 8 false),(5,.store 8 31 16 false),(6,.jump 1),
    (7,.load 8 31 8 false),(8,.load 9 31 16 false),(9,.subReg),(10,.eq 7),
    (17,.store 31 31 24 false),(18,.jump 7),(25,.jump 67108861),(22,.load 0 31 24 false),
    (23,.add 31 31 32),(24,.ret),(31,.store 0 29 8 true),(32,.load 8 29 8 true),
    (33,.subZero),(34,.cset),(35,.tbnz 2),(36,.jump 14),
    (50,.store 31 31 40 false),(51,.jump 1),(52,.load 0 31 32 false),(53,.load 1 31 40 false),
    (54,.ldp),(55,.add 31 31 80),(56,.ret)] := rfl

/-- The last next call still saves x29 and x30 and reads its scratch
slot. All accesses stay within the same stack and cursor backing. -/
theorem checked_stop (a : Placement b sp ptr) (m r : Bank)
    (endPos : m ptr = m (ptr+8)) (stop : m (ptr+8) < 2^64)
    (fp : r 29 < 2^64) (lr : r 30 < 2^64) :
    check (localArea sp ptr) (localArea sp ptr) b (ops stopPath) (enter m r sp ptr) := by
  obtain ⟨_,_,_,_,_,_,_⟩ := a
  have a1 (j : Nat) (hj : j < 112) : (ptr = sp+j) = False := by apply eq_false; omega
  have a2 (i j : Nat) (hi : i < 24) (hj : j < 112) : (ptr+i = sp+j) = False := by apply eq_false; omega
  have a3 (i : Nat) (hi : i < 24) : (ptr+i = sp) = False := by apply eq_false; omega
  have a4 (i j : Nat) (hi : i < 24) (hj : j < 112) : (sp+j = ptr+i) = False := by apply eq_false; omega
  have a5 (j : Nat) (hj : j < 112) : (sp+j = ptr) = False := by apply eq_false; omega
  have a6 (i : Nat) (hi : i < 24) : (sp = ptr+i) = False := by apply eq_false; omega
  have a7 : (sp = ptr) = False := by apply eq_false; omega
  have a8 : (ptr = sp) = False := by apply eq_false; omega
  have s96 : (sp+96)%2^64 = sp+96 := Nat.mod_eq_of_lt (by omega)
  have s32 : (sp+32)%2^64 = sp+32 := Nat.mod_eq_of_lt (by omega)
  have s112 : (sp+112)%2^64 = sp+112 := Nat.mod_eq_of_lt (by omega)
  rw [terminalOps]
  simp (config := {maxSteps := 460000}) (disch := first | decide | omega)
    [check,access,address,localArea,Op.apply,IteratorFlat.put,IteratorFlat.write,IteratorFlat.set,
     enter,safe, *,Nat.add_assoc]
  <;> omega

/-- Exactly the verifier's table, ceiling, outer header, descriptor
array, and initialized bytes of each registered slice. -/
def Data (u : Input) (t : Prepared) (p : Nat) : Prop :=
  (0x11030 ≤ p ∧ p < 0x11030+72) ∨
  (0x12000 ≤ p ∧ p < 0x12008) ∨
  (u.layout.outer ≤ p ∧ p < u.layout.outer+24) ∨
  (u.layout.base ≤ p ∧ p < u.layout.base+24*t.wire.frames.length) ∨
  ∃ i bs x, t.wire.frames[i]? = some bs ∧
    IteratorFrames.registers (memory u t.wire) u.layout.outer i = some x ∧
    x.bytes.toNat ≤ p ∧ p < x.bytes.toNat+bs.length

def Separate (u : Input) (t : Prepared) (b : Nat) :=
  ∀ p, Data u t p → p < b ∨ b+65536 ≤ p

def Agrees (u : Input) (t : Prepared) (m : Process) :=
  ∀ p, Data u t p → ∀ x, memory u t.wire p = some x → byte m p = some x

structure Space (u : Input) (t : Prepared) (b sp ptr : Nat) : Prop where
  bank : IteratorContinuity.Space u t b sp ptr
  stack : sp+112 ≤ b ∨ b+65536 ≤ sp
  cursor : ptr+24 ≤ b ∨ b+65536 ≤ ptr
  data : ∀ p, Data u t p → (p < sp ∨ sp+112 ≤ p) ∧ (p < ptr ∨ ptr+24 ≤ p)

private theorem supplied (ok : IteratorAdmission.prepare u = some t) {j bs x}
    (found : t.wire.frames[j]? = some bs)
    (reg : IteratorFrames.registers (memory u t.wire) u.layout.outer j = some x) :
    BundleVerify.Supplied x (memory u t.wire) bs u.limits := by
  obtain ⟨_,hit,_,_,sup⟩ := IteratorFrames.supplied_at (IteratorAdmission.stored ok) found
  cases Option.some.inj (reg.symm.trans hit)
  exact sup

theorem lower (ok : IteratorAdmission.prepare u = some t) (outer : 0x11030 ≤ u.layout.outer)
    {p : Nat} (atData : Data u t p) : 0x11030 ≤ p := by
  have high := (u.allocated t.wire ((IteratorAdmission.prepared ..).mp ok).2.1).high
  rcases atData with h|h|h|h|⟨_,_,_,found,reg,_,_⟩
  all_goals first | omega | have := (supplied ok found reg).separate; omega

private theorem lowSlots (image : Valid b) (ok : IteratorAdmission.prepare u = some t)
    (outer : 0x11030 ≤ u.layout.outer)
    (aligned : sp%16 = 0) (low : sp+136 ≤ 0x11030)
    (away : sp+136 ≤ b ∨ b+65536 ≤ sp) : Space u t b sp (sp+112) := by
  have layout := u.allocated t.wire ((IteratorAdmission.prepared ..).mp ok).2.1
  have high := layout.high
  obtain ⟨_,align,capacity,_,bound⟩ := layout.outer
  simp only [IteratorMemory.array] at align capacity bound
  have base := image.aligned
  have room := image.room
  refine ⟨⟨⟨by omega,by omega,aligned,by omega,by omega,by omega,by omega⟩,?_,?_⟩,
    by omega,by omega,?_⟩
  · intro j live
    exact ⟨by omega,by omega,aligned,by omega,by omega,by omega,by omega⟩
  · intro j _
    exact Or.inl (by omega)
  · intro p used
    have := lower ok outer used
    omega

theorem available (image : Valid b) (ok : IteratorAdmission.prepare u = some t)
    (outer : 0x11030 ≤ u.layout.outer) : ∃ sp ptr, Space u t b sp ptr := by
  by_cases zero : b = 0
  · exact ⟨65536,_,lowSlots image ok outer (by decide) (by decide) (by omega)⟩
  · have := image.aligned
    exact ⟨64,_,lowSlots image ok outer (by decide) (by decide) (by omega)⟩

theorem Space.clear (place : Space u t b sp ptr) : Clear b (localArea sp ptr) := by
  intro p low hi a localSlot
  have := place.stack
  have := place.cursor
  unfold localArea at localSlot
  omega

def mounted (m : Process) (b sp ptr : Nat) (u : Input) (t : Prepared) (fill : Bank) :=
  let overlay : Process := fun p =>
    if b ≤ p ∧ p < b+65536 then m p
    else match memory u t.wire p with
      | none => m p
      | some value => some ⟨value,1,none⟩
  IteratorProcess.mount overlay sp ptr (IteratorProcess.frame u)
    (initial u t ptr fill) (memory u t.wire)

private theorem bounded (ok : IteratorAdmission.prepare u = some t)
    (ptr : Nat) (fill : Bank) (fits : ∀ p, fill p < 2^64) (p : Nat) :
    initial u t ptr fill p < 2^64 := by
  obtain ⟨_,_,capacity,extent,bound⟩ := (IteratorAdmission.stored ok).valid
  simp only [IteratorMemory.array] at capacity extent bound
  have small : IteratorSelected.words (memory u t.wire) fill p < 2^64 := by
    unfold IteratorSelected.words
    cases eq : ReportDrop.word (memory u t.wire) p with
    | none => exact fits p
    | some n => exact ((HeapWrite.word_iff ..).mp eq).1
  simp only [initial,IteratorSelected.install,IteratorFlat.set,IteratorFrames.cursor,head,
    IteratorMemory.array]
  repeat' first | omega | split

private theorem Space.outside (place : Space u t b sp ptr) {p : Nat} (used : Data u t p) :
    Outside (localArea sp ptr) p := by
  intro a localSlot
  have := place.data _ used
  unfold localArea at localSlot
  omega

theorem installed (keep : Changes b (load rest prior b) m)
    (ok : IteratorAdmission.prepare u = some t) (place : Space u t b sp ptr)
    (apart : Separate u t b) (fill : Bank) (fits : ∀ p, fill p < 2^64) :
    let first := mounted m b sp ptr u t fill
    Changes b (load rest prior b) first ∧ Agrees u t first ∧
      Backed (localArea sp ptr) (localArea sp ptr) first (initial u t ptr fill) := by
  have live := (IteratorAdmission.issued ok).live
  refine ⟨?_,?_,IteratorProcess.mount_local _ _ _ _ _ _ (bounded ok ptr fill fits)⟩
  · intro p c lo hi hit ro
    have stack := place.stack
    have cursor := place.cursor
    have frame : ¬(IteratorProcess.frame u ≤ p ∧ p < IteratorProcess.frame u+24) := by
      intro inside
      unfold IteratorProcess.frame at inside
      have outside := apart p (.inr (.inr (.inr (.inl (by omega)))))
      omega
    simp [mounted,IteratorProcess.mount,show ¬((sp ≤ p ∧ p < sp+112) ∨
      (ptr ≤ p ∧ p < ptr+24)) by omega,frame,lo,hi,keep _ _ lo hi hit ro]
  · intro p used x hit
    have bounds := place.data p used
    have outside := apart p used
    simp only [mounted,IteratorProcess.mount,byte]
    split
    · omega
    split
    · rw [hit]; rfl
    split
    · omega
    rw [hit]
    rfl

private theorem kept (place : Space u t b sp ptr) (agree : Agrees u t m)
    (saved : Preserves (localArea sp ptr) m m') : Agrees u t m' := by
  intro p used x hit
  have eq := saved p (place.outside used)
  have old := agree p used x hit
  unfold byte at old ⊢
  rw [eq,old]

private theorem readSlot (place : Space u t b sp ptr) (agree : Agrees u t m)
    (a : At u t sp ptr i mem) (ok : IteratorAdmission.prepare u = some t)
    (live : i < t.wire.frames.length) :
    Backed (descriptor (u.layout.base+24*i)) noStores m mem := by
  refine ⟨?_,fun _ bad => False.elim bad⟩
  intro p slot _
  obtain ⟨buf,header,_⟩ := (IteratorAdmission.stored ok).inner _ _
    (List.getElem?_eq_getElem live)
  obtain ⟨_,_,tail⟩ := Option.bind_eq_some_iff.mp header
  obtain ⟨_,data,tail⟩ := Option.bind_eq_some_iff.mp tail
  obtain ⟨_,len,_⟩ := Option.bind_eq_some_iff.mp tail
  have cover (k : Nat) (hk : k < 8) : Data u t (p+k) := by
    unfold descriptor at slot
    exact .inr (.inr (.inr (.inl (by omega))))
  have here := place.data p (cover 0 (by decide))
  have found : ∃ n, ReportDrop.word (memory u t.wire) p = some n := by
    rcases slot with rfl|rfl
    · exact ⟨_,data⟩
    · exact ⟨_,len⟩
  obtain ⟨n,read⟩ := found
  rw [a.words p n here.1 here.2 read]
  obtain ⟨small,present⟩ := (HeapWrite.word_iff ..).mp read
  apply (HeapWrite.word_iff ..).mpr
  refine ⟨small,?_⟩
  intro j x get
  have width := (List.getElem?_eq_some_iff.mp get).choose
  exact agree _ (cover _ width) x (present _ _ get)

theorem received {x bs} (agree : Agrees u t m) (ok : IteratorAdmission.prepare u = some t)
    (found : t.wire.frames[i]? = some bs)
    (reg : IteratorFrames.registers (memory u t.wire) u.layout.outer i = some x) :
    BundleVerify.enter .effect u.slide x (byte m) = some (bs,u.limits) := by
  have sup := supplied ok found reg
  apply BundleVerify.read _ _ u.mapped
  refine ⟨sup.frame,sup.separate,sup.size,?_,?_,sup.allocation,sup.fit⟩
  · intro j x' get
    have width := (List.getElem?_eq_some_iff.mp get).choose
    exact agree _ (.inr (.inr (.inr (.inr ⟨i,bs,x,found,reg,by omega,by omega⟩))))
      x' (sup.proof _ _ get)
  · intro j x' get
    have width := (List.getElem?_eq_some_iff.mp get).choose
    rw [ReturnBytes.width] at width
    change j < 72 at width
    exact agree _ (.inl (by omega)) x' (sup.table _ _ get)

variable {ref : Process}

def item (u : Input) (t : Prepared) (b sp ptr i : Nat) (x : BundleCall.Input UInt64)
    (m : Process) (regs : Bank) (cont : Cpu → Prop) :=
  let entry := set regs 30 (linkReg u .next)
  dispatch u b m .next ∧ cursorAt m ptr (IteratorFrames.cursor (head u t) i) ∧
  IteratorProcess.run b (fun ret s =>
    returned entry sp ret s ∧ s.reg 0 = i ∧ s.reg 1 = x.frame.toNat ∧
    cursorAt s.mem ptr (IteratorFrames.cursor (head u t) (i+1)) ∧
    Preserves (localArea sp ptr) m s.mem ∧ Agrees u t s.mem ∧ dispatch u b s.mem .deref ∧
    IteratorProcess.run b (fun ret' z =>
      returned (set s.reg 30 (linkReg u .deref)) sp ret' z ∧ z.reg 0 = x.bytes.toNat ∧
      z.reg 1 = x.length.toNat ∧ z.mem = s.mem ∧ cont z)
      [68,69,70,71] (IteratorRoute.address b .deref).toNat
      (launch s.mem (set s.reg 30 (linkReg u .deref)) sp (s.reg 1)))
    takePath (IteratorRoute.address b .next).toNat (launch m entry sp ptr)

private theorem target (v : Valid b) (keep : Changes b (load rest prior b) m)
    (ok : IteratorAdmission.prepare u = some t) (x : IteratorLink.External) :
    dispatch u b m x := ((MappedSelection.calls v keep ok).dispatch x).1

theorem item_run (v : Valid b) (original : Changes b (load rest prior b) ref)
    (keep : Changes b (load rest prior b) m) (agree : Agrees u t m)
    (ok : IteratorAdmission.prepare u = some t) (place : Space u t b sp ptr)
    (maps : Backed (localArea sp ptr) (localArea sp ptr) m mem)
    (a : At u t sp ptr i mem) (live : i < t.wire.frames.length)
    {x : BundleCall.Input UInt64} (addressEq : x.frame.toNat = u.layout.base+24*i)
    (fp : regs 29 < 2^64) {post : State → Prop} {goal : Cpu → Prop}
    (ran : IteratorContinuity.item ref b sp ptr u t i x mem regs post)
    (finish : ∀ z next, post z → At u t sp ptr (i+1) z.mem →
      Changes b (load rest prior b) next → Agrees u t next →
      Backed (localArea sp ptr) (localArea sp ptr) next z.mem →
      z.reg 29 < 2^64 → goal (cpu z next)) :
    item u t b sp ptr i x m regs goal := by
  unfold IteratorContinuity.item at ran
  rw [MappedSelection.runner v original] at ran
  let entry := set regs 30 (linkReg u .next)
  have valid : IteratorFrames.Valid (head u t) := (IteratorAdmission.stored ok).valid
  have inside : i < (head u t).length := live
  have win : IteratorSource.Window (triple mem ptr) :=
    a.cur.symm ▸ IteratorSource.window valid (Nat.le_of_lt inside)
  have pos : mem ptr = (head u t).pointer+24*i := congrArg IteratorMachine.Triple.first a.cur
  have last : mem (ptr+8) = (head u t).pointer+24*(head u t).length :=
    congrArg IteratorMachine.Triple.middle a.cur
  have count : mem (ptr+16) = i := congrArg IteratorMachine.Triple.last a.cur
  have room : mem (ptr+16)+1 < 2^64 := by have := valid.extent; have := valid.capacity; omega
  have tested := IteratorProcess.checked_next place.bank.cursor mem entry win (by omega) room
    (by simpa [entry,IteratorFlat.set] using fp)
    (by simpa [entry,IteratorFlat.set,linkReg] using (IteratorLink.lr .effect .next u.slide).toNat_lt)
  have desc := readSlot place agree a ok live
  refine ⟨target v keep ok _,a.cur ▸ IteratorProcess.cursor_at place.bank.cursor maps,?_⟩
  apply IteratorProcess.simulate v keep place.clear maps tested ran
  rintro ret s next ⟨back,num,addr,saved,ready,borrow⟩ newMap same
  have changed := IteratorProcess.preserved keep place.clear same
  have bytes := kept place agree same
  have nextCursor := IteratorProcess.cursor_at place.bank.cursor newMap
  rw [ready.cur] at nextCursor
  refine ⟨back,num,addr,nextCursor,same,bytes,target v changed ok _,?_⟩
  have frameEq := addr.trans addressEq
  have loc : IteratorSelected.Space {u with position := i} b sp ptr :=
    ⟨place.bank.cursor,place.bank.frame i live,place.bank.apart i live⟩
  have active : Placement b sp (s.reg 1) := by rw [frameEq]; exact place.bank.frame i live
  have backed : Backed (descriptor (s.reg 1)) noStores next s.mem := by
    rw [frameEq]
    exact IteratorProcess.retain_descriptor loc desc same saved
  have test := IteratorProcess.checked_deref active s.mem (set s.reg 30 (linkReg u .deref))
  apply IteratorProcess.simulate
    (s := enter s.mem (set s.reg 30 (linkReg u .deref)) sp (s.reg 1))
    v changed (fun _ _ _ _ bad => False.elim bad) backed test borrow
  rintro ret' z out ⟨back',data,len,equal,passed⟩ _ noWrite
  have old := IteratorProcess.no_stores noWrite
  subst out
  refine ⟨back',data,len,rfl,finish z next passed (equal.symm ▸ ready) changed bytes
    (equal.symm ▸ newMap) ?_⟩
  rw [back'.2.2.1]
  simpa [IteratorFlat.set,back.2.2.1] using fp

def stop (u : Input) (t : Prepared) (b sp ptr : Nat) (m : Process) (regs : Bank) :=
  let entry := set regs 30 (linkReg u .next)
  let d := IteratorFrames.cursor (head u t) t.wire.frames.length
  dispatch u b m .next ∧ cursorAt m ptr d ∧
  IteratorProcess.run b (fun ret z =>
    returned entry sp ret z ∧ IteratorProcess.word m (sp+64) = some (z.reg 0) ∧
    z.reg 1 = 0 ∧ cursorAt z.mem ptr d ∧ Preserves (localArea sp ptr) m z.mem ∧
    Agrees u t z.mem ∧ resolver z.mem b = IteratorExports.resolver b)
    stopPath (IteratorRoute.address b .next).toNat (launch m entry sp ptr)

theorem stop_run (v : Valid b) (original : Changes b (load rest prior b) ref)
    (keep : Changes b (load rest prior b) m) (agree : Agrees u t m)
    (ok : IteratorAdmission.prepare u = some t) (place : Space u t b sp ptr)
    (maps : Backed (localArea sp ptr) (localArea sp ptr) m mem)
    (a : At u t sp ptr t.wire.frames.length mem)
    (fp : regs 29 < 2^64) (ran : IteratorContinuity.stop ref b sp ptr u t mem regs) :
    stop u t b sp ptr m regs := by
  unfold IteratorContinuity.stop at ran
  rw [MappedSelection.runner v original] at ran
  have endPos : mem ptr = mem (ptr+8) :=
    (congrArg IteratorMachine.Triple.first a.cur).trans
      (congrArg IteratorMachine.Triple.middle a.cur).symm
  have last : mem (ptr+8) < 2^64 := by
    have valid : IteratorFrames.Valid (head u t) := (IteratorAdmission.stored ok).valid
    have win := IteratorSource.window valid (Nat.le_refl _)
    have cur : triple mem ptr = IteratorFrames.cursor (head u t) (head u t).length := a.cur
    rw [← cur] at win
    exact win.bound
  let entry := set regs 30 (linkReg u .next)
  have tested := checked_stop place.bank.cursor mem entry endPos last
    (by simpa [entry,IteratorFlat.set] using fp)
    (by simpa [entry,IteratorFlat.set,linkReg] using (IteratorLink.lr .effect .next u.slide).toNat_lt)
  refine ⟨target v keep ok _,a.cur ▸ IteratorProcess.cursor_at place.bank.cursor maps,?_⟩
  apply IteratorProcess.simulate v keep place.clear maps tested ran
  rintro ret z next ⟨back,old,zero,_,ready⟩ newMap same
  have changed := IteratorProcess.preserved keep place.clear same
  refine ⟨back,?_,zero,ready.cur ▸ IteratorProcess.cursor_at place.bank.cursor newMap,
    same,kept place agree same,MappedSelection.resolved v changed⟩
  change IteratorProcess.word m (sp+64) = some (z.reg 0)
  rw [old]
  have := place.bank.cursor.stack
  have := place.bank.cursor.top
  exact maps.reads _ (.inl (by omega)) (by unfold safe; omega)

/-- The caller can keep the returned registers or install another bank.
It must not pass a frame pointer wider than the saved machine word. -/
structure Caller where
  resume : Nat → Bank → Bank
  bounded : ∀ i r, r 29 < 2^64 → resume i r 29 < 2^64

def direct : Caller := ⟨fun _ r => r,fun _ _ h => h⟩

open FieldRealization FixedAirInputs
variable {σ : Type} (v : Verifier.Profile Base Extension)
    (raw : RustLib.Failure → Fin 13 → Nat) (f : VerifierReport.Event → σ)

/-- The verifier consumes the post-dereference map. That very same map
is the input to the next iterator call, including at exhaustion. -/
def run (b sp ptr : Nat) (u : Input) (t : Prepared)
    (ctx : Nat → IteratorLoop.Context) (final : BundleWork.State) (caller : Caller) :
    Nat → Nat → Process → Bank → BundleWork.State → Prop
  | 0,i,m,r,acc => i = t.wire.frames.length ∧ acc = final ∧ stop u t b sp ptr m r
  | n+1,i,m,r,acc =>
    ∃ bs x receipt next, t.wire.frames[i]? = some bs ∧
      x.ordinal.toNat = i ∧ x.frame.toNat = u.layout.base+24*i ∧ x.frame ≠ 0 ∧
      IteratorLoop.decision v ctx u.limits i bs = some receipt ∧
      final.roots[i]? = some receipt.1 ∧
      item u t b sp ptr i x m r (fun z =>
        BundleVerify.enter .effect u.slide x (byte z.mem) = some (bs,u.limits) ∧
        BundleWork.invoke v raw f .effect u.slide (IteratorLoop.bindCall ctx (byte z.mem) x) =
          some (IteratorLoop.report v ctx u.limits i bs receipt) ∧
        BundleWork.append acc (IteratorLoop.report v ctx u.limits i bs receipt) = some next ∧
        run b sp ptr u t ctx final caller n (i+1) z.mem (caller.resume i z.reg) next)

variable {ctx : Nat → IteratorLoop.Context} {final acc : BundleWork.State} {n : Nat}

theorem transfer (image : Valid b) (original : Changes b (load rest prior b) ref)
    (keep : Changes b (load rest prior b) m) (agree : Agrees u t m)
    (ok : IteratorAdmission.prepare u = some t) (place : Space u t b sp ptr)
    (maps : Backed (localArea sp ptr) (localArea sp ptr) m mem)
    (a : At u t sp ptr i mem) (fp : regs 29 < 2^64) (caller : Caller)
    (ran : IteratorContinuity.run v raw f ref b sp ptr u t ctx final
      (fun j z => caller.resume j z.reg) n i mem regs acc) :
    run v raw f b sp ptr u t ctx final caller n i m regs acc := by
  induction n generalizing i m regs mem acc with
  | zero =>
    rw [IteratorContinuity.run] at ran
    obtain ⟨rfl,done,last⟩ := ran
    exact ⟨rfl,done,stop_run image original keep agree ok place maps a fp last⟩
  | succ n ih =>
    rw [IteratorContinuity.run] at ran
    obtain ⟨bs,x,receipt,next,found,reg,order,addr,nonnull,entered,decision,root,
      child,append,body⟩ := ran
    rw [run]
    refine ⟨bs,x,receipt,next,found,order,addr,nonnull,decision,root,
      item_run image original keep agree ok place maps a
        (List.getElem?_eq_some_iff.mp found).choose addr fp body ?_⟩
    intro z bytes tail ready changed retained backing bounded
    have read := received retained ok found reg
    refine ⟨read,?_,append,ih changed retained backing ready
      (caller.bounded i z.reg bounded) tail⟩
    have same : BundleWork.invoke v raw f .effect u.slide
          (IteratorLoop.bindCall ctx (byte bytes) x) =
        BundleWork.invoke v raw f .effect u.slide
          (IteratorLoop.bindCall ctx (memory u t.wire) x) := by
      simp only [BundleWork.invoke,IteratorLoop.bindCall,BundleWork.child,read,entered]
    exact same.trans child

theorem executed (p : Bytes) (h : StatementVerifier.Program)
    (q : IteratorExecution.Request) (table : Oracle.Table) {d state}
    (image : Valid q.base)
    (ok : IteratorExecution.execute v p h raw f q table = some (d,state)) :
    ∃ a t, IteratorExecution.Verified v p h raw f q table a t d state ∧
      a.env.provider = q.base ∧ a.input.slide = q.slide ∧
      (∃ sp ptr, Space a.input t q.base sp ptr) ∧
      (Separate a.input t q.base →
        ∀ rest prior m, Changes q.base (load rest prior q.base) m →
        ∀ sp ptr, Space a.input t q.base sp ptr →
        ∀ fill regs : Bank, (∀ k, fill k < 2^64) → regs 29 < 2^64 →
        ∀ caller : Caller,
          let process := mounted m q.base sp ptr a.input t fill
          a.env.resolver = resolver process q.base ∧ Agrees a.input t process ∧
          run v raw f q.base sp ptr a.input t (IteratorBatch.contextAt p h a.input a.env table t.wire)
            state caller t.wire.frames.length 0 process regs BundleWork.initial) := by
  obtain ⟨a,t,verified,provider,slide,_,all⟩ :=
    IteratorContinuity.executed v raw f p h q table image ok
  have prep := verified.batch.prepared
  have outer : a.input.layout.outer = 0x12008 := by
    obtain ⟨_,_,rfl⟩ := Option.map_eq_some_iff.mp verified.prepared
    rfl
  refine ⟨a,t,verified,provider,slide,available image prep (by rw [outer]; decide),?_⟩
  intro apart rest prior m keep sp ptr place fill regs fits fp caller
  obtain ⟨names,_,accepted⟩ := all rest prior m keep
  obtain ⟨mapping,agree,back⟩ := installed keep prep place apart fill fits
  have same := (MappedSelection.resolved image keep).trans
    (MappedSelection.resolved image mapping).symm
  exact ⟨names.trans same,agree,transfer v raw f image keep mapping agree prep place back
    (IteratorContinuity.initialized _ _ _ _ fill) fp caller
    (accepted sp ptr place.bank fill regs _)⟩

end
end Fastpq.Security.ProcessContinuity
