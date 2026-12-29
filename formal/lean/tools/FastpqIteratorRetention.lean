import FastpqBoundPayment

/-! Preserve all four pages of the selected provider, including writable
data and the final permissions of the constant segment, across each store
to the caller slots, the input overlay and the iterator instruction paths.
The reference image is the process after dyld fixups. The caller's resume
function acts only on registers, as in `ProcessContinuity.Caller`. -/
namespace Fastpq.Security.IteratorRetention
open IteratorAdmission (Input Prepared)
open IteratorFixups (File Imports Installed Values FinalPermissions)
open IteratorMapping (Process fetch)
open IteratorProcess (Post Cpu cpu word Preserves localArea Clear store applyOp
  check access ops Area CanStore launch returned cursorAt)
open IteratorFlat (Bank Op State safe set pc enter triple takePath stopPath)
open IteratorLink (External)
open IteratorPlacement (Warm Published cold)
open ProcessPlacement (Placed scratch relocate)
open ProcessContinuity (Space Caller)
open MappedSelection (head)
set_option maxHeartbeats 2200000
set_option maxRecDepth 16384
noncomputable section

def SameImage (b : Nat) (orig m : Process) :=
  ∀ p, b ≤ p → p < b+65536 → m p = orig p

structure Retained (b : Nat) (links : Imports) (orig m : Process) : Prop where
  image : SameImage b orig m
  values : Values m b links
  permissions : FinalPermissions b m
  code : ∀ i, i < 72 → fetch m (pc b i) = IteratorImage.code[i]?

section traversal
variable {b sp ptr i n : Nat} {orig m m' prior : Process} {file : File} {links : Imports}
  {u : Input} {t : Prepared} {rd wr : Area} {regs : Bank}

theorem installed (h : Installed file prior b links orig) : Retained b links orig orig :=
  ⟨fun _ _ _ => rfl,h.cells,h.protectedData,h.code⟩

theorem transport (kept : Retained b links orig m) (same : SameImage b m m') :
    Retained b links orig m' := by
  have read (j : Nat) (small : j+8 ≤ 65536) : word m' (b+j) = word m (b+j) :=
    IteratorProcess.untouched fun _ _ => same _ (by omega) (by omega)
  refine ⟨fun p lo hi => (same _ lo hi).trans (kept.image _ lo hi),?_,?_,?_⟩
  · unfold Values
    rw [read _ (by decide),read _ (by decide),read _ (by decide)]
    exact kept.values
  · intro p inside
    obtain ⟨c,hit,perm⟩ := kept.permissions p inside
    unfold IteratorFixups.InData at inside
    exact ⟨c,(same _ (by omega) (by omega)).trans hit,perm⟩
  · intro j hj
    rw [← kept.code j hj]
    unfold fetch IteratorMapping.readX pc
    rw [same (b+(1456+4*j)) (by omega) (by omega),
      same (b+(1456+4*j)+1) (by omega) (by omega),
      same (b+(1456+4*j)+2) (by omega) (by omega),
      same (b+(1456+4*j)+3) (by omega) (by omega)]

theorem published (place : Placed u t b) (h : Installed file prior b links orig)
    (slots : IteratorPlacement.Slots u.slide orig m) : Retained b links orig m :=
  transport (installed h) (IteratorPlacement.preserved place slots)

theorem mounted (ok : IteratorAdmission.prepare u = some t) (space : Space u t b sp ptr)
    (apart : ProcessContinuity.Separate u t b) (kept : Retained b links orig m) (fill : Bank) :
    Retained b links orig (ProcessContinuity.mounted m b sp ptr u t fill) := by
  apply transport kept
  intro p lo hi
  have live := (IteratorAdmission.issued ok).live
  have stack := space.stack
  have cursor := space.cursor
  have frame : ¬(IteratorProcess.frame u ≤ p ∧ p < IteratorProcess.frame u+24) := by
    intro inside
    unfold IteratorProcess.frame at inside
    have away := apart p (.inr (.inr (.inr (.inl (by omega)))))
    omega
  simp [ProcessContinuity.mounted,IteratorProcess.mount,show ¬((sp ≤ p ∧ p < sp+112) ∨
    (ptr ≤ p ∧ p < ptr+24)) by omega,frame,lo,hi]

theorem local_write (kept : Retained b links orig m) (clear : Clear b wr)
    (off : Preserves wr m m') : Retained b links orig m' :=
  transport kept fun p lo hi => off p (clear p lo hi)

/-- A partial agreement suffices. The byte interpreter already supplies
a successful read for every load it takes. -/
def Reads (m : Process) (w : Bank) :=
  ∀ a n, safe a → word m a = some n → w a = n

def words (m : Process) : Bank := fun a => (word m a).getD 0

theorem reads (m : Process) : Reads m (words m) := by
  intro a n _ h
  simp [words,h]

theorem write {a v : Nat} {w : Bank} (maps : Reads m w)
    (align : safe a) (can : CanStore m a) (fits : v < 2^64) :
    Reads (store m a v) (set w a v) := by
  intro p n good hit
  by_cases eq : p = a
  · subst p
    rw [IteratorProcess.stored can fits] at hit
    simp [IteratorFlat.set,Option.some.inj hit]
  have apart : p+8 ≤ a ∨ a+8 ≤ p := by unfold safe at align good; omega
  have untouched : word (store m a v) p = word m p := by
    apply IteratorProcess.untouched
    intro j hj
    unfold store
    split
    · omega
    rfl
  rw [untouched] at hit
  simpa [IteratorFlat.set,eq] using maps p n good hit

private theorem lift {s : State} {k : Op} {checkPost : IteratorFlat.Post} {post goal : Post}
    (maps : Reads m s.mem) (allowed : access rd wr s k)
    (test : k.apply b i s checkPost) (ran : applyOp b i (cpu s m) post k)
    (more : ∀ p t next, checkPost p t → Reads next t.mem →
      Preserves wr m next → post p (cpu t next) → goal p (cpu t next)) :
    applyOp b i (cpu s m) goal k := by
  have same : Preserves wr m m := fun _ _ => rfl
  cases k <;> simp only [access,Op.apply] at allowed test <;>
    simp only [applyOp,Op.apply,cpu] at ran ⊢
  all_goals first
    | exact False.elim ran
    | (have base := more _ _ m test maps same ran; exact base)
    | (have base := more _ _ m test.2 maps same ran.2; exact ⟨ran.1,base⟩)
    | skip
  case ldp =>
    obtain ⟨a,c,x,y,rx,ry,run⟩ := ran
    have ex := maps _ _ a rx
    have ey := maps _ _ c ry
    subst x y
    exact ⟨a,c,_,_,rx,ry,more _ _ m test.2.2 maps same run⟩
  case stp =>
    obtain ⟨a,c,first,second,run⟩ := ran
    have one := write maps a first allowed.2.2.1
    have two := write one c second allowed.2.2.2
    suffices off : Preserves wr m (store (store m (s.reg 31+64) (s.reg 29)) (s.reg 31+64+8) (s.reg 30)) by
      have done := more _ _ _ test.2.2 two off run
      exact ⟨a,c,first,second,done⟩
    intro p off
    exact (IteratorProcess.saved allowed.2.1 p off).trans (IteratorProcess.saved allowed.1 p off)
  case load =>
    obtain ⟨a,c,x,read,run⟩ := ran
    have ex := maps _ _ c read
    subst x
    exact ⟨a,c,_,read,more _ _ m test.2.2 maps same run⟩
  case store =>
    obtain ⟨a,c,can,run⟩ := ran
    have after := write maps c can allowed.2
    have done := more _ _ _ test.2.2 after (IteratorProcess.saved allowed.1) run
    exact ⟨a,c,can,done⟩

/-- The instruction interpreter with an assertion at each fetch and
at the terminal continuation. No instruction or data source is replaced. -/
def walk (b : Nat) (links : Imports) (orig : Process) (post : Post) : List Nat → Post
  | [],p,s => Retained b links orig s.mem ∧ post p s
  | j::js,p,s => Retained b links orig s.mem ∧ p = pc b j ∧ j < 72 ∧ ∃ w,
      fetch s.mem p = some w ∧ applyOp b j s (walk b links orig post js) (IteratorFlat.decode w)

theorem instructions {s : State} {path : List Nat} {entry : Nat} {post goal : Post}
    (kept : Retained b links orig m) (clear : Clear b wr) (maps : Reads m s.mem)
    (tested : check rd wr b (ops path) s)
    (ran : IteratorProcess.run b post path entry (cpu s m))
    (finish : ∀ p z, Retained b links orig z.mem → post p z → goal p z) :
    walk b links orig goal path entry (cpu s m) := by
  induction path generalizing entry s m with
  | nil => exact ⟨kept,finish _ _ kept ran⟩
  | cons j js ih =>
    rw [IteratorProcess.run] at ran
    obtain ⟨rfl,bound,w,hit,op⟩ := ran
    rw [walk]
    refine ⟨kept,rfl,bound,w,hit,?_⟩
    have decoded : IteratorFlat.op j = IteratorFlat.decode w := by
      have val := (kept.code _ bound).symm.trans hit
      simp [IteratorFlat.op,val]
    change check rd wr b ((j,IteratorFlat.op j)::ops js) s at tested
    rw [check,decoded] at tested
    apply lift maps tested.1 tested.2 op
    intro p t next checks reads off run
    exact ih (local_write kept clear off) reads checks run

/-- The same stub and byte-addressed pointer as `IteratorCached.call`.
Each dynamic PC comes from the caller's binding in that process. -/
def call (orig : Process) (links : Imports) (u : Input) (b sp ptr : Nat) (m : Process)
    (r : Bank) (x : External) (path : List Nat) (post : Bank → Post) :=
  match IteratorLink.bound .effect x u.slide (IteratorPlacement.pointers m) with
  | none => False
  | some (start,lr) =>
    let entry := set r 30 lr.toNat
    walk b links orig (post entry) path start.toNat (launch m entry sp ptr)

private theorem checked {x : External} {path : List Nat} {post goal : Bank → Post}
    (kept : Retained b links orig m) (clear : Clear b wr)
    (tested : ∀ entry : Bank, entry 29 = regs 29 → entry 30 < 2^64 →
      check rd wr b (ops path) (enter (words m) entry sp ptr))
    (ran : IteratorCached.call u b sp ptr m regs x path post)
    (more : ∀ entry ret z, entry 29 = regs 29 → Retained b links orig z.mem →
      post entry ret z → goal entry ret z) :
    call orig links u b sp ptr m regs x path goal := by
  unfold IteratorCached.call at ran
  unfold call
  cases e : IteratorLink.bound .effect x u.slide (IteratorPlacement.pointers m) with
  | none => rw [e] at ran; contradiction
  | some pair =>
    obtain ⟨start,lr⟩ := pair
    rw [e] at ran
    have test := tested (set regs 30 lr.toNat) rfl lr.toNat_lt
    exact instructions kept clear (reads m) test ran (fun p z => more _ p z rfl)

private theorem viewed {d : IteratorMachine.Triple} (cur : cursorAt m ptr d) :
    triple (words m) ptr = d := by
  simp only [triple,words,cur.1,cur.2.1,cur.2.2,Option.getD_some]

def stop (orig : Process) (links : Imports) (u : Input) (t : Prepared)
    (b sp ptr : Nat) (m : Process) (r : Bank) :=
  let d := IteratorFrames.cursor (head u t) t.wire.frames.length
  cursorAt m ptr d ∧
  call orig links u b sp ptr m r .next stopPath (fun entry ret z =>
    returned entry sp ret z ∧ word m (sp+64) = some (z.reg 0) ∧
    z.reg 1 = 0 ∧ cursorAt z.mem ptr d ∧ Preserves (localArea sp ptr) m z.mem ∧
    ProcessContinuity.Agrees u t z.mem ∧ IteratorMapping.resolver z.mem b = IteratorExports.resolver b ∧
    ∀ x, Warm u.slide b z.mem x)

theorem exhausted (ok : IteratorAdmission.prepare u = some t) (space : Space u t b sp ptr)
    (kept : Retained b links orig m) (fp : regs 29 < 2^64)
    (ran : IteratorCached.stop u t b sp ptr m regs) :
    stop orig links u t b sp ptr m regs := by
  obtain ⟨cur,body⟩ := ran
  have eq := viewed cur
  have endPos : words m ptr = words m (ptr+8) :=
    (congrArg IteratorMachine.Triple.first eq).trans
      (congrArg IteratorMachine.Triple.middle eq).symm
  have valid : IteratorFrames.Valid (head u t) := (IteratorAdmission.stored ok).valid
  have win := IteratorSource.window valid (Nat.le_refl _)
  have last : words m (ptr+8) < 2^64 := by
    change (triple (words m) ptr).middle < 2^64
    rw [congrArg IteratorMachine.Triple.middle eq]
    exact win.bound
  refine ⟨cur,checked (rd := localArea sp ptr) kept space.clear ?_ body (fun _ _ _ _ _ h => h)⟩
  intro entry same lr
  exact ProcessContinuity.checked_stop space.bank.cursor _ _ endPos last (same.symm ▸ fp) lr

def item (orig : Process) (links : Imports) (u : Input) (t : Prepared)
    (b sp ptr i : Nat) (x : BundleCall.Input UInt64)
    (m : Process) (r : Bank) (cont : Cpu → Prop) :=
  cursorAt m ptr (IteratorFrames.cursor (head u t) i) ∧
  call orig links u b sp ptr m r .next takePath (fun entry ret s =>
    returned entry sp ret s ∧ s.reg 0 = i ∧ s.reg 1 = x.frame.toNat ∧
    cursorAt s.mem ptr (IteratorFrames.cursor (head u t) (i+1)) ∧
    Preserves (localArea sp ptr) m s.mem ∧ ProcessContinuity.Agrees u t s.mem ∧
    call orig links u b sp (s.reg 1) s.mem s.reg .deref [68,69,70,71] (fun entry' ret' z =>
      returned entry' sp ret' z ∧ z.reg 0 = x.bytes.toNat ∧
      z.reg 1 = x.length.toNat ∧ z.mem = s.mem ∧ cont z))

theorem next {x : BundleCall.Input UInt64} {post goal : Cpu → Prop}
    (ok : IteratorAdmission.prepare u = some t) (space : Space u t b sp ptr)
    (kept : Retained b links orig m) (fp : regs 29 < 2^64)
    (live : i < t.wire.frames.length) (addr : x.frame.toNat = u.layout.base+24*i)
    (ran : IteratorCached.item u t b sp ptr i x m regs post)
    (more : ∀ z, Retained b links orig z.mem → z.reg 29 < 2^64 → post z → goal z) :
    item orig links u t b sp ptr i x m regs goal := by
  obtain ⟨cur,body⟩ := ran
  refine ⟨cur,checked (rd := localArea sp ptr) kept space.clear ?_ body ?_⟩
  · have eq := viewed cur
    have valid : IteratorFrames.Valid (head u t) := (IteratorAdmission.stored ok).valid
    have inside : i < (head u t).length := live
    have win : IteratorSource.Window (triple (words m) ptr) :=
      eq.symm ▸ IteratorSource.window valid (Nat.le_of_lt inside)
    have pos : words m ptr = (head u t).pointer+24*i := congrArg IteratorMachine.Triple.first eq
    have last : words m (ptr+8) = (head u t).pointer+24*(head u t).length :=
      congrArg IteratorMachine.Triple.middle eq
    have count : words m (ptr+16) = i := congrArg IteratorMachine.Triple.last eq
    have room : words m (ptr+16)+1 < 2^64 := by have := valid.extent; have := valid.capacity; omega
    intro entry same lr
    exact IteratorProcess.checked_next space.bank.cursor _ _ win (by omega) room (same.symm ▸ fp) lr
  · rintro entry ret s same warm ⟨back,num,frame,cursor,off,agree,borrow⟩
    have loc : IteratorFlat.Placement b sp (s.reg 1) := by
      rw [frame,addr]; exact space.bank.frame i live
    refine ⟨back,num,frame,cursor,off,agree,checked (rd := IteratorProcess.descriptor (s.reg 1))
      (wr := IteratorProcess.noStores) warm (fun _ _ _ _ bad => False.elim bad)
      (fun _ _ _ => IteratorProcess.checked_deref loc _ _) borrow ?_⟩
    rintro entry' ret' z fresh ready ⟨returned,bytes,len,mem,done⟩
    refine ⟨returned,bytes,len,mem,more z ready ?_ done⟩
    rw [returned.2.2.1,fresh,back.2.2.1,same]
    exact fp

open FieldRealization FixedAirInputs
open AuthenticatedExecution (Evidence)
open NoritoProof (Bytes)

variable {σ : Type} (v : Verifier.Profile Base Extension)
    (raw : RustLib.Failure → Fin 13 → Nat) (f : VerifierReport.Event → σ)

/-- Preserve the receipt, verifier invocation and accumulator transition
while checking each instruction of both provider calls and the final stop. -/
def loop (orig : Process) (links : Imports) (b sp ptr : Nat) (u : Input) (t : Prepared)
    (ctx : Nat → IteratorLoop.Context) (final : BundleWork.State) (caller : Caller) :
    Nat → Nat → Process → Bank → BundleWork.State → Prop
  | 0,i,m,r,acc =>
    i = t.wire.frames.length ∧ acc = final ∧ stop orig links u t b sp ptr m r
  | n+1,i,m,r,acc =>
    ∃ bs x receipt next, t.wire.frames[i]? = some bs ∧
      x.ordinal.toNat = i ∧ x.frame.toNat = u.layout.base+24*i ∧ x.frame ≠ 0 ∧
      IteratorLoop.decision v ctx u.limits i bs = some receipt ∧
      final.roots[i]? = some receipt.1 ∧
      item orig links u t b sp ptr i x m r (fun z =>
        BundleVerify.enter .effect u.slide x (IteratorProcess.byte z.mem) = some (bs,u.limits) ∧
        BundleWork.invoke v raw f .effect u.slide (IteratorLoop.bindCall ctx (IteratorProcess.byte z.mem) x) =
          some (IteratorLoop.report v ctx u.limits i bs receipt) ∧
        BundleWork.append acc (IteratorLoop.report v ctx u.limits i bs receipt) = some next ∧
        loop orig links b sp ptr u t ctx final caller n (i+1) z.mem (caller.resume i z.reg) next)

variable {v raw f} {ctx : Nat → IteratorLoop.Context} {state acc : BundleWork.State}
    {caller : Caller}

theorem run (ok : IteratorAdmission.prepare u = some t) (space : Space u t b sp ptr)
    (kept : Retained b links orig m) (fp : regs 29 < 2^64)
    (ran : IteratorCached.run v raw f b sp ptr u t ctx state caller n i m regs acc) :
    loop v raw f orig links b sp ptr u t ctx state caller n i m regs acc := by
  induction n generalizing i m regs acc with
  | zero =>
    rw [IteratorCached.run] at ran
    exact ⟨ran.1,ran.2.1,exhausted ok space kept fp ran.2.2⟩
  | succ n ih =>
    rw [IteratorCached.run] at ran
    obtain ⟨bs,x,receipt,acc',found,order,frame,addr,decision,root,body⟩ := ran
    have live := (List.getElem?_eq_some_iff.mp found).choose
    rw [loop]
    refine ⟨bs,x,receipt,acc',found,order,frame,addr,decision,root,
      next ok space kept fp live frame body ?_⟩
    rintro z ready fits ⟨read,invoked,append,tail⟩
    exact ⟨read,invoked,append,ih ready (caller.bounded i z.reg fits) tail⟩

end traversal

open FieldRealization FixedAirInputs
open AuthenticatedExecution (Evidence)
open NoritoProof (Bytes)

variable {σ : Type} (v : Verifier.Profile Base Extension) (p : Bytes) (h : StatementVerifier.Program)
    (raw : RustLib.Failure → Fin 13 → Nat) (f : VerifierReport.Event → σ)
    (q : IteratorExecution.Request) (calls : Oracle.Table)
    (file : File) (prior : Process) (links : Imports)
    {a : IteratorExecution.Prepared} {d : Evidence} {t : Prepared} {b : Nat} {state : BundleWork.State}

/-- Retention starts before the first caller pointer is published. Both
orders are allowed. The same post-fixup image backs the entire execution. -/
def Loaded (a : IteratorExecution.Prepared) (t : Prepared) (d : Evidence)
    (state : BundleWork.State) (b : Nat) : Prop :=
  ∃ place : Placed a.input t b, ∃ moved orig,
    IteratorExecution.Verified v p h raw f (relocate q place.image) calls moved t d state ∧
    moved.input = a.input ∧ moved.owners = a.owners ∧ moved.env.provider = b ∧
    Installed file prior b links orig ∧
    Retained b links orig (cold moved.input.slide orig) ∧
    ∀ (r s : Native.Abi.Relation) (x y : External), y ≠ x →
      ∃ mid last, Published moved.input.slide b r x orig (cold moved.input.slide orig) mid ∧
        Published moved.input.slide b s y orig mid last ∧
        Retained b links orig mid ∧ Retained b links orig last ∧
        BoundPayment.Running v p h raw f calls moved t b last state ∧
        ∀ fill regs : Bank, (∀ k, fill k < 2^64) → regs 29 < 2^64 → ∀ caller : Caller,
          let sp := scratch moved.input t b
          let m := ProcessContinuity.mounted last b sp (sp+112) moved.input t fill
          Retained b links orig m ∧
          loop v raw f orig links b sp (sp+112) moved.input t
            (IteratorBatch.contextAt p h moved.input moved.env calls t.wire)
            state caller t.wire.frames.length 0 m regs BundleWork.initial

theorem loaded (ready : BoundPayment.Loaded v p h raw f q calls file prior links a t d state b) :
    Loaded v p h raw f q calls file prior links a t d state b := by
  obtain ⟨place,moved,base,verified,input,owners,provider,image,all⟩ := ready
  have actual : Placed moved.input t b := input.symm ▸ place
  have shape := ProcessPlacement.geometry v p h raw f (relocate q place.image) calls verified
  have ok := verified.batch.prepared
  have space := (ProcessPlacement.writable ok shape actual.image).2
  refine ⟨place,moved,base,verified,input,owners,provider,image,
    published actual image (IteratorPlacement.slots ..),?_⟩
  intro r s x y diff
  obtain ⟨mid,last,one,two,active⟩ := all r s x y diff
  have after := published actual image two.slots
  refine ⟨mid,last,one,two,published actual image one.slots,after,active,?_⟩
  intro fill regs fits fp caller
  have same := mounted ok space actual.separate after fill
  exact ⟨same,run ok space same fp (active.2 fill regs fits fp caller).2.2.2⟩

theorem placed (checked : IteratorFixups.accepts file = true)
    (real : ProcessPlacement.Realized v p h raw f q calls a t d state b)
    (reserve : BoundPayment.Reserved a.input t) :
    Loaded v p h raw f q calls file prior links a t d state b :=
  loaded v p h raw f q calls file prior links
    (BoundPayment.placed v p h raw f q calls file prior links checked real reserve)

end
end Fastpq.Security.IteratorRetention
