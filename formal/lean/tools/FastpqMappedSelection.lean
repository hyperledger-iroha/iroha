import FastpqIteratorMapping
import FastpqIteratorSelected

/-! The effect iterator and its slice dereference resolve and fetch from
the same provider image. The two calls share a word bank for data. Its
initial descriptor comes from the admitted byte memory. Changes outside
read-only cells of the mapped image are permitted before dispatch.

As in IteratorMapping, the image needs a full 64 KiB reservation at a
16 KiB boundary. The caller and provider have independent slides. The
data bank and the instruction map remain distinct models. Establishing
the host's reservations and a common physical address space is separate. -/
namespace Fastpq.Security.MappedSelection
open IteratorMapping (Process Completion Valid load resolver trace fetch)
open IteratorFlat (Bank State Post Placement Preserved executes set enter restored triple pc takePath)
open IteratorSelected (Space install words)
open IteratorAdmission (Input Prepared memory)
open IteratorFrames (cursor)
open NoritoProof (Bytes)
set_option maxHeartbeats 1100000
set_option maxRecDepth 12288
noncomputable section

/-- A change may touch any initially writable cell or any address outside
the image. Neither text nor the read-only link-edit segment can change. -/
def Changes (base : Nat) (initial now : Process) : Prop :=
  ∀ p c, base ≤ p → p < base+65536 → initial p = some c →
    IteratorMapping.writable c.perm = false → now p = some c

variable {b sp ptr : Nat} {rest : Completion} {prior m : Process}

theorem unchanged (b : Nat) (m : Process) : Changes b m m :=
  fun _ _ _ _ hit _ => hit

private theorem sameByte (v : Valid b) (keep : Changes b (load rest prior b) m)
    (s : IteratorMapping.Segment) (mem : s ∈ IteratorMapping.segments)
    (ro : IteratorMapping.writable s.initProt = false)
    (i : Nat) (hi : i < s.size) :
    m (b+s.vm+i) = load rest prior b (b+s.vm+i) := by
  have hit := (IteratorMapping.file_backed rest prior v mem i hi).2.2
  have bound := (IteratorMapping.bounds v mem).2.2.2.2.2
  have off := (IteratorMapping.bounds v mem).2.2.2.1
  exact (keep _ _ (by omega) (by omega) hit ro).trans hit.symm

private theorem sameText (v : Valid b) (keep : Changes b (load rest prior b) m)
    (i : Nat) (hi : i < 288) :
    IteratorMapping.readX m (b+(1456+i)) =
      IteratorMapping.readX (load rest prior b) (b+(1456+i)) := by
  have eq := sameByte v keep IteratorMapping.text (by simp [IteratorMapping.decoded]) rfl
    (1456+i) (by change 1456+i < 16384; omega)
  unfold IteratorMapping.readX
  exact congrArg (fun cell : Option IteratorMapping.Cell => cell.bind fun c =>
    if IteratorMapping.executable c.perm then some c.value.toNat else none) eq

theorem fetched (v : Valid b) (keep : Changes b (load rest prior b) m)
    (i : Nat) (hi : i < 72) :
    fetch m (pc b i) = IteratorImage.code[i]? := by
  rw [← IteratorMapping.fetch_code rest prior v i hi]
  simp only [fetch,pc,Nat.add_assoc b,Nat.add_assoc 1456]
  rw [sameText v keep _ (by omega),sameText v keep _ (by omega),
    sameText v keep _ (by omega),sameText v keep _ (by omega)]

private theorem sameTrie (v : Valid b) (keep : Changes b (load rest prior b) m)
    (is : List Nat) (inside : ∀ i ∈ is, i < 512) :
    is.mapM (fun i => IteratorMapping.readR m (b+49272+i)) =
    is.mapM (fun i => IteratorMapping.readR (load rest prior b) (b+49272+i)) := by
  induction is with
  | nil => rfl
  | cons i is ih =>
    have h := inside i (by simp)
    have eq := sameByte v keep IteratorMapping.link (by simp [IteratorMapping.decoded]) rfl
      (120+i) (by change 120+i < 1360; omega)
    rw [show b+IteratorMapping.link.vm+(120+i) = b+49272+i by
      change b+49152+(120+i) = b+49272+i; omega] at eq
    rw [List.mapM_cons,List.mapM_cons,ih (fun j hj => inside j (.tail _ hj))]
    unfold IteratorMapping.readR
    rw [eq]

theorem resolved (v : Valid b) (keep : Changes b (load rest prior b) m) :
    resolver m b = IteratorExports.resolver b := by
  have trie : IteratorMapping.readRange m (b+49272) 512 =
      IteratorMapping.readRange (load rest prior b) (b+49272) 512 :=
    sameTrie v keep _ (fun _ h => List.mem_range.mp h)
  rw [← IteratorMapping.resolves rest prior v]
  funext key
  simp only [resolver,IteratorMapping.mappedExports,IteratorExports.layout,bind,
    Option.bind_some,trie]

/-- A single equality of runners transfers nested continuations as well
as the first trace. The permission and alignment tests stay in fetch. -/
theorem runner (v : Valid b) (keep : Changes b (load rest prior b) m) :
    trace m b = executes b := by
  funext post path
  rw [← IteratorMapping.executes rest prior v]
  induction path with
  | nil => rfl
  | cons i is ih =>
    funext p s
    rw [trace,trace,ih]
    apply propext
    apply and_congr_right
    intro atPC
    apply and_congr_right
    intro valid
    rw [atPC,fetched v keep i valid,IteratorMapping.fetch_code rest prior v i valid]

/-- Deterministic fetch and decoded instructions let two properties of
the same execution be established independently, then joined at return. -/
private theorem joined {p q : Post} {path : List Nat} {entry : Nat} {start : State}
    (one : executes b p path entry start) (two : executes b q path entry start) :
    executes b (fun ret s => p ret s ∧ q ret s) path entry start := by
  induction path generalizing entry start with
  | nil => exact ⟨one,two⟩
  | cons i is ih =>
    rw [executes] at one two ⊢
    obtain ⟨atPC,w,read,left⟩ := one
    obtain ⟨_,w',read',right⟩ := two
    cases Option.some.inj (read.symm.trans read')
    refine ⟨atPC,w,read,?_⟩
    generalize IteratorFlat.decode w = op at left right ⊢
    cases op <;> simp only [IteratorFlat.Op.apply] at left right ⊢ <;>
      first | exact left | exact ih left right | exact ⟨left.1,ih left.2 right.2⟩ |
        exact ⟨left.1,left.2.1,ih left.2.2 right.2.2⟩

variable {u : Input} {t : Prepared}

def head (u : Input) (t : Prepared) := IteratorMemory.array u.layout t.wire.frames

def bank (u : Input) (t : Prepared) (ptr : Nat) (fill : Bank) :=
  install (words (memory u t.wire) fill) ptr (cursor (head u t) u.position)

def ReadableWords (u : Input) (t : Prepared) (sp ptr : Nat) (after : Bank) :=
  ∀ k n, (k < sp ∨ sp+112 ≤ k) → (k < ptr ∨ ptr+24 ≤ k) →
    ReportDrop.word (memory u t.wire) k = some n → after k = n

private theorem readable {fill after : Bank}
    (saved : Preserved sp ptr (bank u t ptr fill) after) :
    ReadableWords u t sp ptr after := by
  intro k n hs hp got
  have n0 : k ≠ ptr := by omega
  have n8 : k ≠ ptr+8 := by omega
  have n16 : k ≠ ptr+16 := by omega
  rw [saved k hs hp]
  simp [bank,install,IteratorFlat.set,n0,n8,n16,words,got]

private theorem saved (ok : IteratorAdmission.prepare u = some t) (a : Placement b sp ptr)
    (fill regs : Bank) :
    executes b (fun _ s => Preserved sp ptr (bank u t ptr fill) s.mem)
      takePath (IteratorRoute.address b .next).toNat (enter (bank u t ptr fill) regs sp ptr) := by
  let h := head u t
  let mem := bank u t ptr fill
  have live : u.position < h.length := (IteratorAdmission.issued ok).live
  have valid : IteratorFrames.Valid h := (IteratorAdmission.stored ok).valid
  have cur : triple mem ptr = cursor h u.position := IteratorSelected.cursor_read ..
  have win : IteratorSource.Window (triple mem ptr) :=
    cur.symm ▸ IteratorSource.window valid (Nat.le_of_lt live)
  have pos : mem ptr = h.pointer+24*u.position := congrArg IteratorMachine.Triple.first cur
  have stop : mem (ptr+8) = h.pointer+24*h.length := congrArg IteratorMachine.Triple.middle cur
  have count : mem (ptr+16) = u.position := congrArg IteratorMachine.Triple.last cur
  have more : mem ptr ≠ mem (ptr+8) := by omega
  have room : mem (ptr+16)+1 < 2^64 := by have := valid.extent; have := valid.capacity; omega
  have link := IteratorExports.linked u.mapped a.aligned
    (show b+16384+24 ≤ 2^64 by have := a.room; omega)
  rw [IteratorRoute.valid _ link,Nat.add_assoc b]
  exact IteratorFlat.weaken (fun _ _ h => h.2.2.2.2) (IteratorFlat.advanced a mem regs win more room)

def linkReg (u : Input) (x : IteratorLink.External) := (IteratorLink.lr .effect x u.slide).toNat

/-- Both returns are checked. The second call gets the first return's
x1, registers and data bank. Its returned slice and the final readable
words therefore concern the same run, not two independent executions. -/
def pair (image : Process) (b sp ptr : Nat) (u : Input) (t : Prepared)
    (fill r : Bank) : Prop :=
  let entry := set r 30 (linkReg u .next)
  let initial := bank u t ptr fill
  trace image b (fun ret s =>
    restored entry sp ret s ∧ s.reg 0 = t.args.ordinal.toNat ∧ s.reg 1 = t.args.frame.toNat ∧
    triple s.mem ptr = cursor (head u t) (u.position+1) ∧
    Preserved sp ptr initial s.mem ∧
    trace image b (fun ret' s' =>
      restored (set s.reg 30 (linkReg u .deref)) sp ret' s' ∧
      s'.reg 0 = t.args.bytes.toNat ∧ s'.reg 1 = t.args.length.toNat ∧
      s'.mem = s.mem ∧ ReadableWords u t sp ptr s'.mem)
      [68,69,70,71] (IteratorRoute.address b .deref).toNat
        (enter s.mem (set s.reg 30 (linkReg u .deref)) sp (s.reg 1)))
    takePath (IteratorRoute.address b .next).toNat (enter initial entry sp ptr)

theorem selected (v : Valid b) (keep : Changes b (load rest prior b) m)
    (ok : IteratorAdmission.prepare u = some t) (space : Space u b sp ptr) (fill r : Bank) :
    pair m b sp ptr u t fill r := by
  obtain ⟨a,frame,apart⟩ := space
  obtain ⟨e,lr,e',lr',first,second,ran⟩ := IteratorSelected.selected ok a frame apart fill r
  have d1 := IteratorExports.dispatch .effect .next u.mapped a.aligned a.room
  have d2 := IteratorExports.dispatch .effect .deref u.mapped a.aligned a.room
  obtain ⟨rfl,rfl⟩ := Prod.mk.inj (Option.some.inj (first.symm.trans d1))
  obtain ⟨rfl,rfl⟩ := Prod.mk.inj (Option.some.inj (second.symm.trans d2))
  have kept := saved ok a fill (set r 30 (linkReg u .next))
  unfold IteratorSelected.consecutive at ran
  have both := joined ran kept
  unfold pair
  rw [runner v keep]
  refine IteratorFlat.weaken ?_ both
  rintro ret s ⟨⟨back,i,p,next,borrow⟩,preserved⟩
  refine ⟨back,i,p,next,preserved,IteratorFlat.weaken ?_ borrow⟩
  rintro ret' s' ⟨back',data,len,eq⟩
  exact ⟨back',data,len,eq,eq.symm ▸ readable preserved⟩

structure Calls (m : Process) (b : Nat) (u : Input) (t : Prepared) : Prop where
  provider : IteratorRoute.Linked u.slide b (resolver m b)
  dispatch : ∀ x : IteratorLink.External,
    IteratorLink.dispatch .effect x u.slide (resolver m b) =
      some (IteratorRoute.address b x,IteratorLink.lr .effect x u.slide) ∧
    ∃ w, fetch m (IteratorRoute.address b x).toNat = some w ∧
      IteratorImage.code[IteratorRoute.index x]? = some w
  available : ∃ sp ptr, Space u b sp ptr
  each : ∀ sp ptr, Space u b sp ptr → ∀ fill r, pair m b sp ptr u t fill r

theorem calls (v : Valid b) (keep : Changes b (load rest prior b) m)
    (ok : IteratorAdmission.prepare u = some t) : Calls m b u t := by
  have aligned : b%4096 = 0 := by have := v.aligned; omega
  have room : b+16384+24 ≤ 2^64 := by have := v.room; omega
  have link : IteratorRoute.Linked u.slide b (resolver m b) := by
    rw [resolved v keep]
    exact IteratorExports.linked u.mapped aligned room
  refine ⟨link,?_,IteratorSelected.available ok aligned room,fun _ _ => selected v keep ok⟩
  intro x
  have hi := (IteratorRoute.identity x).2.2
  have ix : IteratorRoute.index x < IteratorImage.code.length := by
    rw [IteratorImage.total.1]; exact hi
  refine ⟨(IteratorRoute.dispatch .effect x link).2,_,?_,List.getElem?_eq_getElem ix⟩
  rw [IteratorRoute.valid x link,Nat.add_assoc]
  exact (fetched v keep _ hi).trans (List.getElem?_eq_getElem ix)

open FieldRealization FixedAirInputs

variable {σ : Type} (v : Verifier.Profile Base Extension)
  (raw : RustLib.Failure → Fin 13 → Nat) (f : VerifierReport.Event → σ)

/-- The frame belongs to this bundle's accepted loop. Expose its exact
registers and consumed bytes, the returned verifier receipt and root,
and the two machine paths for those same registers. Reindexing changes
only the cursor position and the selected register tuple. -/
def EveryFrame (m : Process) (b : Nat) (u : Input) (t : Prepared)
    (ctx : Nat → IteratorLoop.Context) (state : BundleWork.State) : Prop :=
  ∀ i bs, t.wire.frames[i]? = some bs →
    ∃ x receipt,
      IteratorFrames.registers (memory u t.wire) u.layout.outer i = some x ∧
      x.ordinal.toNat = i ∧ x.frame.toNat = u.layout.base+24*i ∧
      BundleVerify.Supplied x (memory u t.wire) bs u.limits ∧
      BundleVerify.enter .effect u.slide x (memory u t.wire) = some (bs,u.limits) ∧
      IteratorLoop.decision v ctx u.limits i bs = some receipt ∧
      state.roots[i]? = some receipt.1 ∧
      BundleWork.invoke v raw f .effect u.slide (IteratorLoop.bindCall ctx (memory u t.wire) x) =
        some (IteratorLoop.report v ctx u.limits i bs receipt) ∧
      Calls m b { u with position := i } { t with args := x }

theorem all_frames (image : Valid b) (keep : Changes b (load rest prior b) m)
    (ok : IteratorAdmission.prepare u = some t)
    {ctx : Nat → IteratorLoop.Context} {state : BundleWork.State}
    (run : IteratorLoop.linkedRun v raw f .effect u.slide ctx b (resolver m b)
      (memory u t.wire) u.layout.outer = some state) :
    EveryFrame v raw f m b u t ctx state := by
  rw [IteratorLoop.linked _ _ _ _ _ _ (calls image keep ok).provider] at run
  intro i bs found
  obtain ⟨x,receipt,got,ord,addr,bytes,_,checked,root,child⟩ :=
    IteratorLoop.selected v raw f .effect u.slide ctx u.mapped
      (IteratorAdmission.stored ok) found run
  have orig := (IteratorAdmission.prepared ..).mp ok
  refine ⟨x,receipt,got,ord,addr,bytes,BundleVerify.read .effect u.slide u.mapped bytes,
    checked,root,child,calls image keep ?_⟩
  exact (IteratorAdmission.prepared ..).mpr ⟨orig.1,orig.2.1,got⟩

private theorem from_batch (p : Bytes) (h : StatementVerifier.Program)
    (table : Oracle.Table) {env : IteratorBatch.Environment u} {d state}
    (prep : IteratorAdmission.prepare u = some t)
    (ok : IteratorBatch.execute v p h raw f u env table = some (d,state)) :
    IteratorLoop.linkedRun v raw f .effect u.slide (IteratorBatch.contextAt p h u env table t.wire)
      env.provider env.resolver (memory u t.wire) u.layout.outer = some state := by
  unfold IteratorBatch.execute at ok
  obtain ⟨t',prep',rest'⟩ := Option.bind_eq_some_iff.mp ok
  cases Option.some.inj (prep.symm.trans prep')
  obtain ⟨_,_,next⟩ := Option.bind_eq_some_iff.mp rest'
  obtain ⟨_,ran,eq⟩ := Option.bind_eq_some_iff.mp next
  cases eq
  exact ran

/-- One accepted execution, with the same decision, roots and caller.
For every completion of uncaptured file bytes and every allowed update to
the initial mapping, resolve the exports from process memory and fetch
both paths there. The quantifier over frames also covers every possible
choice of the selected ordinal. -/
theorem executed (p : Bytes) (h : StatementVerifier.Program)
    (q : IteratorExecution.Request) (table : Oracle.Table) {d state}
    (image : Valid q.base)
    (ok : IteratorExecution.execute v p h raw f q table = some (d,state)) :
    ∃ a t, IteratorExecution.Verified v p h raw f q table a t d state ∧
      a.env.provider = q.base ∧ a.input.slide = q.slide ∧
      ∀ rest prior m, Changes q.base (load rest prior q.base) m →
        a.env.resolver = resolver m q.base ∧
        Calls m q.base a.input t ∧
        IteratorLoop.linkedRun v raw f .effect a.input.slide
          (IteratorBatch.contextAt p h a.input a.env table t.wire)
          q.base (resolver m q.base) (memory a.input t.wire) a.input.layout.outer = some state ∧
        EveryFrame v raw f m q.base a.input t
          (IteratorBatch.contextAt p h a.input a.env table t.wire) state := by
  obtain ⟨a,t,verified,slide,_,_⟩ := IteratorSelected.executed v p h raw f q table ok
  have provider : a.env.provider = q.base := by
    obtain ⟨_,_,rfl⟩ := Option.map_eq_some_iff.mp verified.prepared
    rfl
  refine ⟨a,t,verified,provider,slide,?_⟩
  intro rest prior m keep
  have lookup := verified.exports.trans (resolved image keep).symm
  have prep := verified.batch.prepared
  have run := from_batch v raw f p h table prep verified.accepted
  rw [provider,lookup] at run
  exact ⟨lookup,calls image keep prep,run,all_frames v raw f image keep prep run⟩

end
end Fastpq.Security.MappedSelection
