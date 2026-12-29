import FastpqIteratorPlacement

/-! Once the two lazy pointers have been published, every iterator call
obtains its initial PC and link register from the caller's stub and its
byte-addressed pointer slot. The proof follows the same process map through
the nested dereference, the loop continuation and the exhaustion return. -/
namespace Fastpq.Security.IteratorCached
open IteratorAdmission (Input Prepared)
open IteratorLink (External)
open IteratorMapping (Process resolver)
open IteratorPlacement (Warm pointers)
open IteratorProcess (Preserves localArea word applyOp launch Cpu Post returned cursorAt byte)
open IteratorFlat (Op Bank set takePath stopPath)
open MappedSelection (head linkReg)
open ProcessContinuity (Agrees Caller)
set_option maxHeartbeats 900000
set_option maxRecDepth 12288
noncomputable section

variable {u : Input} {t : Prepared} {b sp i : Nat} {m after : Process} {regs : Bank}

/-- Both pointer words lie outside every local store, including the
cursor immediately above the 112-byte stack frame. -/
theorem stable (whereSp : ProcessPlacement.Placed u t sp)
    (off : Preserves (localArea sp (sp+112)) m after) (x : External) :
    word after (IteratorPlacement.slot u.slide x) = word m (IteratorPlacement.slot u.slide x) := by
  apply IteratorProcess.untouched
  intro j hj
  apply off
  intro a ha
  have apart := whereSp.caller
  have bound := (IteratorPlacement.segment x).2
  unfold ReturnBytes.Apart at apart
  unfold localArea at ha
  unfold IteratorPlacement.slot
  omega

theorem retained (whereSp : ProcessPlacement.Placed u t sp)
    (warm : ∀ x, Warm u.slide b m x)
    (off : Preserves (localArea sp (sp+112)) m after) :
    ∀ x, Warm u.slide b after x := by
  intro x r
  have hit : IteratorLink.bound r x u.slide (pointers after) =
      IteratorLink.bound r x u.slide (pointers m) := by
    have read := stable whereSp off x
    unfold IteratorPlacement.slot at read
    simp only [IteratorLink.bound,IteratorLink.pointer r x u.slide u.mapped,
      bind,Option.bind_some,pointers,read]
  refine ⟨hit.trans (warm x r).1,?_⟩
  intro d
  rw [IteratorRoute.cached,hit]
  exact (warm x r).2 d

private theorem step {s : Cpu} {p q : Post} {op : Op}
    (ok : applyOp b i s p op) (more : ∀ pc z, p pc z → q pc z) :
    applyOp b i s q op := by
  cases op <;> simp only [applyOp,Op.apply] at ok ⊢
  all_goals first
    | exact False.elim ok
    | exact more _ _ ok
    | exact ⟨ok.1,more _ _ ok.2⟩
    | skip
  case ldp =>
    obtain ⟨a,c,x,y,r,h,last⟩ := ok
    exact ⟨a,c,x,y,r,h,more _ _ last⟩
  case stp =>
    obtain ⟨a,c,r,h,last⟩ := ok
    exact ⟨a,c,r,h,more _ _ last⟩
  case load =>
    obtain ⟨a,c,x,r,last⟩ := ok
    exact ⟨a,c,x,r,more _ _ last⟩
  case store =>
    obtain ⟨a,c,r,last⟩ := ok
    exact ⟨a,c,r,more _ _ last⟩

theorem extend {path : List Nat} {pc : Nat} {s : Cpu} {p q : Post}
    (ok : IteratorProcess.run b p path pc s) (more : ∀ j z, p j z → q j z) :
    IteratorProcess.run b q path pc s := by
  induction path generalizing pc s with
  | nil => exact more _ _ ok
  | cons i path ih =>
    rw [IteratorProcess.run] at ok ⊢
    obtain ⟨addr,range,w,read,op⟩ := ok
    exact ⟨addr,range,w,read,step op (fun _ _ h => ih h)⟩

/-- A missing or unreadable pointer fails the call. The stub supplies
the PC and LR used for execution on this very same byte map. -/
def call (u : Input) (b sp ptr : Nat) (m : Process) (regs : Bank)
    (x : External) (path : List Nat) (post : Bank → Post) :=
  match IteratorLink.bound .effect x u.slide (pointers m) with
  | none => False
  | some (pc,lr) =>
    let entry := set regs 30 lr.toNat
    IteratorProcess.run b (post entry) path pc.toNat (launch m entry sp ptr)

private theorem enter {ptr : Nat} {x : External} {path : List Nat} {post : Bank → Post}
    {p : Post} (warm : Warm u.slide b m x)
    (ok : IteratorProcess.run b p path (IteratorRoute.address b x).toNat
      (launch m (set regs 30 (linkReg u x)) sp ptr))
    (more : ∀ j z, p j z → post (set regs 30 (linkReg u x)) j z) :
    call u b sp ptr m regs x path post := by
  rw [call,(warm .effect).1]
  exact extend ok more

def item (u : Input) (t : Prepared) (b sp ptr i : Nat) (x : BundleCall.Input UInt64)
    (m : Process) (regs : Bank) (cont : Cpu → Prop) :=
  cursorAt m ptr (IteratorFrames.cursor (head u t) i) ∧
  call u b sp ptr m regs .next takePath (fun entry ret s =>
    returned entry sp ret s ∧ s.reg 0 = i ∧ s.reg 1 = x.frame.toNat ∧
    cursorAt s.mem ptr (IteratorFrames.cursor (head u t) (i+1)) ∧
    Preserves (localArea sp ptr) m s.mem ∧ Agrees u t s.mem ∧
    call u b sp (s.reg 1) s.mem s.reg .deref [68,69,70,71] (fun entry' ret' z =>
      returned entry' sp ret' z ∧ z.reg 0 = x.bytes.toNat ∧
      z.reg 1 = x.length.toNat ∧ z.mem = s.mem ∧ cont z))

theorem next {x : BundleCall.Input UInt64} {p q : Cpu → Prop}
    (whereSp : ProcessPlacement.Placed u t sp) (warm : ∀ y, Warm u.slide b m y)
    (ok : ProcessContinuity.item u t b sp (sp+112) i x m regs p)
    (more : ∀ z, (∀ y, Warm u.slide b z.mem y) → p z → q z) :
    item u t b sp (sp+112) i x m regs q := by
  obtain ⟨_,cur,body⟩ := ok
  refine ⟨cur,enter (warm .next) body ?_⟩
  rintro _ s ⟨ret,idx,frame,cursor,off,same,_,deref⟩
  have ready := retained whereSp warm off
  refine ⟨ret,idx,frame,cursor,off,same,enter (ready .deref) deref ?_⟩
  rintro _ z ⟨back,bytes,len,noWrite,cont⟩
  exact ⟨back,bytes,len,noWrite,more z (by rw [noWrite]; exact ready) cont⟩

def stop (u : Input) (t : Prepared) (b sp ptr : Nat) (m : Process) (regs : Bank) :=
  let d := IteratorFrames.cursor (head u t) t.wire.frames.length
  cursorAt m ptr d ∧
  call u b sp ptr m regs .next stopPath (fun entry ret z =>
    returned entry sp ret z ∧ word m (sp+64) = some (z.reg 0) ∧
    z.reg 1 = 0 ∧ cursorAt z.mem ptr d ∧ Preserves (localArea sp ptr) m z.mem ∧
    Agrees u t z.mem ∧ resolver z.mem b = IteratorExports.resolver b ∧
    ∀ x, Warm u.slide b z.mem x)

theorem exhausted (whereSp : ProcessPlacement.Placed u t sp) (warm : ∀ x, Warm u.slide b m x)
    (ok : ProcessContinuity.stop u t b sp (sp+112) m regs) :
    stop u t b sp (sp+112) m regs := by
  obtain ⟨_,cur,body⟩ := ok
  refine ⟨cur,enter (warm .next) body ?_⟩
  rintro _ z ⟨ret,first,last,cursor,off,same,exported⟩
  exact ⟨ret,first,last,cursor,off,same,exported,retained whereSp warm off⟩

open FieldRealization FixedAirInputs
variable {σ : Type} (v : Verifier.Profile Base Extension)
    (raw : RustLib.Failure → Fin 13 → Nat) (f : VerifierReport.Event → σ)

/-- The callback receives the returned register bank. Neither the callback
nor the recursive step can replace the memory used to execute the next stub. -/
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

variable {v raw f} {ctx : Nat → IteratorLoop.Context} {state acc : BundleWork.State}
    {caller : Caller} {n : Nat}

/-- Only the initial bindings are required. Every later stub uses the
pointer bytes preserved by the preceding calls, even for an empty input. -/
theorem cached (whereSp : ProcessPlacement.Placed u t sp)
    (warm : ∀ x, Warm u.slide b m x)
    (ok : ProcessContinuity.run v raw f b sp (sp+112) u t ctx state caller n i m regs acc) :
    run v raw f b sp (sp+112) u t ctx state caller n i m regs acc := by
  induction n generalizing i m regs acc with
  | zero =>
    rw [ProcessContinuity.run] at ok
    exact ⟨ok.1,ok.2.1,exhausted whereSp warm ok.2.2⟩
  | succ n ih =>
    rw [ProcessContinuity.run] at ok
    obtain ⟨bs,x,receipt,acc',found,order,frame,addr,decision,root,body⟩ := ok
    rw [run]
    refine ⟨bs,x,receipt,acc',found,order,frame,addr,decision,root,
      next whereSp warm body ?_⟩
    rintro z ready ⟨read,invoked,append,tail⟩
    exact ⟨read,invoked,append,ih ready tail⟩

end
end Fastpq.Security.IteratorCached
