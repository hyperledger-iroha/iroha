import FastpqProcessContinuity

/-! Place the captured four-page provider after reserving the bundle.
Use the entire live capacity of each Rust allocation, including unfilled
slots. The loader may use any unoccupied candidate in a 4–8 GiB window
of the address model. The search constructs an admissible mapping and
does not prescribe a host allocator or loader policy. -/
namespace Fastpq.Security.ProcessPlacement
open IteratorAdmission (Input Prepared memory)
open IteratorMapping (Valid load resolver)
open IteratorOwner (plan)
open IteratorFlat (Bank)
open MappedSelection (Changes)
open ProcessContinuity (Separate Space Caller Agrees mounted run)
open NoritoProof (Bytes)
open FieldRealization FixedAirInputs
set_option maxHeartbeats 1200000
set_option maxRecDepth 12288

/-- Skip a candidate only when one of the regions excludes it. -/
def first : Nat → Nat → List Nat → Nat
  | 0, start, _ => start
  | fuel+1, start, ids =>
    if start ∈ ids then first fuel (start+1) (ids.erase start) else start

theorem search (fuel start : Nat) (ids : List Nat) (long : ids.length ≤ fuel) :
    let k := first fuel start ids
    start ≤ k ∧ k ≤ start+ids.length ∧ k ∉ ids := by
  induction fuel generalizing start ids with
  | zero =>
    have h : ids = [] := List.eq_nil_of_length_eq_zero (by omega)
    simp [h,first]
  | succ fuel ih =>
    by_cases hit : start ∈ ids
    · simp only [first,hit,↓reduceIte]
      have positive := List.length_pos_of_mem hit
      have shorter := List.length_erase_of_mem hit
      obtain ⟨lo,hi,free⟩ := ih (start+1) (ids.erase start) (by omega)
      refine ⟨by omega,by omega,fun present => free ?_⟩
      exact (List.mem_erase_of_ne (by omega)).mpr present
    · simp [first,hit]

def base (k : Nat) := 0x100000000 + 8388608*k

/-- Round the start down on a grid shifted by the provider width.
An interval of at most 0x520000 bytes may touch only this candidate. -/
def block (a : Nat) := (a+8323072)/8388608 - 512

theorem apart (k a n : Nat) (small : n ≤ 0x520000) (clear : k ≠ block a) :
    ReturnBytes.Apart (base k) 65536 a n := by
  unfold ReturnBytes.Apart base
  unfold block at clear
  omega

theorem valid {k : Nat} (bound : k < 512) :
    Valid (base k) ∧ 0x100000000 ≤ base k ∧ base k + 65536 ≤ 0x200000000 := by
  unfold base
  exact ⟨⟨by omega,by omega⟩,by omega,by omega⟩

def blocked (u : Input) (t : Prepared) :=
  block u.slide.toNat :: block u.layout.base ::
    (List.range t.wire.frames.length).map fun i => block (u.layout.buffer i)

def pick (u : Input) (t : Prepared) (start : Nat) :=
  first (blocked u t).length start (blocked u t)

/-- Two disjoint bands of 131 candidates let us place the writable
stack and cursor separately from the provider. -/
def scratch (u : Input) (t : Prepared) (b : Nat) :=
  base (pick u t (if b+65536 ≤ base 131 then 131 else 0))

structure Geometry (u : Input) (t : Prepared) : Prop where
  slot : u.layout.outer = 0x12008
  frames : t.wire.frames.length ≤ 128
  capacity : t.wire.frames.length ≤ u.layout.capacity
  small : 24*u.layout.capacity ≤ 3072
  child : ∀ i bs, t.wire.frames[i]? = some bs →
    bs.length ≤ u.layout.reserved i ∧ u.layout.reserved i ≤ 500084
  pointer : ∀ i bs x, t.wire.frames[i]? = some bs →
    IteratorFrames.registers (memory u t.wire) u.layout.outer i = some x →
    x.bytes.toNat = u.layout.buffer i

noncomputable section
variable {σ : Type} (v : Verifier.Profile Base Extension) (p : Bytes)
  (h : StatementVerifier.Program) (raw : RustLib.Failure → Fin 13 → Nat)
  (f : VerifierReport.Event → σ) (q : IteratorExecution.Request) (table : Oracle.Table)

private theorem frame_bound {a t d state}
    (proof : IteratorExecution.Verified v p h raw f q table a t d state)
    {i : Nat} {bs : Bytes} (found : t.wire.frames[i]? = some bs) : bs.length ≤ 500084 := by
  obtain ⟨ys,len,hit,_⟩ := proof.batch.ordered
  have ix : i < ys.length := by
    rw [len]
    exact (List.getElem?_eq_some_iff.mp found).choose
  obtain ⟨⟨root,receipt⟩,pass,_⟩ :=
    Option.map_eq_some_iff.mp ((hit i bs found).symm.trans (List.getElem?_eq_getElem ix))
  unfold IteratorLoop.decision at pass
  exact (BundleWork.regular_result v _ _ _ _ pass).1

private theorem capacity {n limit : Nat} (stride : Nat) (positive : 0 < stride)
    (small : n ≤ limit) (room : 8 ≤ limit) :
    n ≤ Runtime.Vec.capacity n stride ∧ Runtime.Vec.capacity n stride ≤ limit := by
  have minimum : Runtime.Vec.minimum stride ≤ 8 := by
    unfold Runtime.Vec.minimum
    split
    · exact Nat.le_refl _
    · split <;> decide
  unfold Runtime.Vec.capacity
  split
  · omega
  · split <;> omega

theorem geometry {a t d state}
    (proof : IteratorExecution.Verified v p h raw f q table a t d state) :
    Geometry a.input t := by
  obtain ⟨_,_,_,cap,_,_,size,_⟩ := proof.batch.bound.limits
  have limit : t.wire.frames.length ≤ 128 := by rw [size]; exact cap
  obtain ⟨r,_,rfl⟩ := Option.map_eq_some_iff.mp proof.prepared
  have eq : r.wire = t.wire := proof.wire
  have layout : (IteratorExecution.assemble q r).input.layout = plan q.addresses t.wire.frames := by
    rw [← eq]
    rfl
  obtain ⟨fits,bound⟩ := capacity 24 (by decide) limit (by decide)
  refine ⟨rfl,limit,?_,?_,?_,?_⟩
  · rw [layout]
    exact fits
  · rw [layout]
    exact Nat.mul_le_mul_left 24 bound
  · intro i bs found
    have small := frame_bound v p h raw f q table proof found
    rw [layout]
    simp only [plan,found,Option.getD_some]
    exact capacity 1 (by decide) small (by decide)
  · intro i bs x found reg
    obtain ⟨_,_,borrow,_⟩ := IteratorOwner.lifetime r.read r.small r.fit r.ready q.initial
    obtain ⟨y,reg',_,_,_,ptr,_⟩ := borrow i bs (by rw [eq]; exact found)
    rw [← eq] at reg
    cases Option.some.inj (reg.symm.trans reg')
    exact ptr

variable {u : Input} {t : Prepared} {k b : Nat}

/-- A provider placement avoids the caller's retained image and every
reserved allocation. This also separates it from initialized data. -/
structure Placed (u : Input) (t : Prepared) (b : Nat) : Prop where
  image : Valid b
  window : 0x100000000 ≤ b ∧ b + 65536 ≤ 0x200000000
  caller : ReturnBytes.Apart b 65536 u.slide.toNat 0x520000
  array : ReturnBytes.Apart b 65536 u.layout.base (24*u.layout.capacity)
  buffers : ∀ i, i < t.wire.frames.length →
    ReturnBytes.Apart b 65536 (u.layout.buffer i) (u.layout.reserved i)
  separate : Separate u t b

theorem placed (shape : Geometry u t) (bound : k < 512) (free : k ∉ blocked u t) :
    Placed u t (base k) := by
  obtain ⟨image,low,high⟩ := valid bound
  simp only [blocked,List.mem_cons,not_or] at free
  have array := apart k u.layout.base _ (Nat.le_trans shape.small (by decide)) free.2.1
  have buffers : ∀ i, i < t.wire.frames.length →
      ReturnBytes.Apart (base k) 65536 (u.layout.buffer i) (u.layout.reserved i) := by
    intro i live
    obtain ⟨_,lim⟩ := shape.child _ _ (List.getElem?_eq_getElem live)
    apply apart _ _ _ (Nat.le_trans lim (by decide))
    intro eq
    exact free.2.2 (List.mem_map.mpr ⟨i,List.mem_range.mpr live,eq.symm⟩)
  refine ⟨image,⟨low,high⟩,apart _ _ _ (by decide) free.1,array,buffers,?_⟩
  intro addr used
  have outer := shape.slot
  have fits := shape.capacity
  unfold ReturnBytes.Apart at array
  rcases used with tab | limit | head | desc | ⟨i,bs,x,found,reg,lo,hi⟩
  · omega
  · omega
  · omega
  · omega
  · have bytes := (shape.child i bs found).1
    have ptr := shape.pointer i bs x found reg
    have buf := buffers i (List.getElem?_eq_some_iff.mp found).choose
    unfold ReturnBytes.Apart at buf
    omega

theorem selected (shape : Geometry u t) (start : Nat) (room : start ≤ 381) :
    start ≤ pick u t start ∧ pick u t start ≤ start+130 ∧
      Placed u t (base (pick u t start)) := by
  have bound : (blocked u t).length ≤ 130 := by
    have lim := shape.frames
    simp only [blocked,List.length_cons,List.length_map,List.length_range]
    omega
  unfold pick
  obtain ⟨lo,hi,free⟩ := search _ start (blocked u t) (Nat.le_refl _)
  exact ⟨lo,by omega,placed shape (by omega) free⟩

private theorem space_at {sp : Nat} (ok : IteratorAdmission.prepare u = some t)
    (image : Valid b) (localSlot : Placed u t sp) (away : ReturnBytes.Apart b 65536 sp 65536) :
    Space u t b sp (sp+112) := by
  have layout := u.allocated t.wire ((IteratorAdmission.prepared ..).mp ok).2.1
  obtain ⟨_,align,capacity,_,bound⟩ := layout.outer
  simp only [IteratorMemory.array] at align capacity bound
  have code := image.aligned
  have room := image.room
  have aligned := localSlot.image.aligned
  have top := localSlot.image.room
  have array := localSlot.array
  unfold ReturnBytes.Apart at away array
  refine ⟨⟨⟨by omega,by omega,by omega,by omega,by omega,by omega,by omega⟩,?_,?_⟩,
    by omega,by omega,?_⟩
  · intro j live
    exact ⟨by omega,by omega,by omega,by omega,by omega,by omega,by omega⟩
  · intro j live
    unfold IteratorSelected.Apart
    omega
  · intro p used
    have := localSlot.separate p used
    omega

theorem writable (ok : IteratorAdmission.prepare u = some t)
    (shape : Geometry u t) (image : Valid b) :
    Placed u t (scratch u t b) ∧ Space u t b (scratch u t b) (scratch u t b+112) := by
  unfold scratch
  split
  · obtain ⟨lo,_,slot⟩ := selected shape 131 (by decide)
    refine ⟨slot,space_at ok image slot (Or.inl ?_)⟩
    unfold base at *
    omega
  · obtain ⟨_,hi,slot⟩ := selected shape 0 (by decide)
    refine ⟨slot,space_at ok image slot (Or.inr ?_)⟩
    unfold base at *
    omega

/-- Change only the provider's load address. -/
def relocate (image : Valid b) : IteratorExecution.Request :=
  { q with base := b
           aligned := by have := image.aligned; omega
           room := by have := image.room; omega }

private def reservation (image : Valid b) (r : IteratorExecution.Reservation q) :
    IteratorExecution.Reservation (relocate q image) :=
  ⟨r.wire,r.owners,r.actions,r.read,r.small,r.fit,r.ready,r.past⟩

private theorem acquires (r : IteratorExecution.Reservation q) :
    IteratorExecution.acquire q = some r := by
  have history := r.past
  have read := r.read
  have ready := r.ready
  unfold IteratorExecution.acquire
  split
  · rename_i failed
    rw [history] at failed
    contradiction
  · rename_i actions seen
    cases Option.some.inj (history.symm.trans seen)
    split
    · rename_i failed
      rw [read] at failed
      contradiction
    · rename_i wire seen
      cases Option.some.inj (read.symm.trans seen)
      simp only [r.small,↓reduceDIte]
      split
      case isFalse =>
        rename_i no
        exact False.elim (no r.fit)
      split
      · rename_i _ _ failed
        rw [ready] at failed
        contradiction
      · rename_i owners done
        cases HeapGrants.Outcome.ready.inj (ready.symm.trans done)
        rfl

private theorem independent (e e' : IteratorBatch.Environment u) (other : e.other = e'.other) :
    IteratorBatch.execute v p h raw f u e table =
      IteratorBatch.execute v p h raw f u e' table := by
  have eq : IteratorBatch.contextAt p h u e table = IteratorBatch.contextAt p h u e' table := by
    funext w i
    simp only [IteratorBatch.contextAt,other]
  simp only [IteratorBatch.execute,eq,IteratorLoop.linked v raw f .effect u.slide _ e.link,
    IteratorLoop.linked v raw f .effect u.slide _ e'.link]

theorem relocated {a t d state}
    (proof : IteratorExecution.Verified v p h raw f q table a t d state) (image : Valid b) :
    ∃ a', IteratorExecution.prepare (relocate q image) = some a' ∧
      a'.input = a.input ∧ a'.owners = a.owners ∧ a'.wire = a.wire ∧
      IteratorExecution.execute v p h raw f (relocate q image) table = some (d,state) := by
  obtain ⟨r,_,rfl⟩ := Option.map_eq_some_iff.mp proof.prepared
  let moved := IteratorExecution.assemble (relocate q image) (reservation q image r)
  have prep : IteratorExecution.prepare (relocate q image) = some moved := by
    rw [IteratorExecution.prepare,acquires _ (reservation q image r)]
    rfl
  have batch : IteratorBatch.execute v p h raw f moved.input moved.env table = some (d,state) :=
    (independent v p h raw f table moved.env (IteratorExecution.assemble q r).env rfl).trans
      proof.accepted
  obtain ⟨z,closed,_⟩ := IteratorExecution.cleanup prep
  refine ⟨moved,prep,rfl,rfl,rfl,?_⟩
  exact Option.bind_eq_some_iff.mpr ⟨moved,prep,
    Option.bind_eq_some_iff.mpr ⟨_,batch,
      Option.bind_eq_some_iff.mpr ⟨_,closed,rfl⟩⟩⟩

/-- Same request, allocation addresses, evidence and ordered receipts.
Only the address at which the provider is installed changes. -/
def Realized (a : IteratorExecution.Prepared) (t : Prepared)
    (d : AuthenticatedExecution.Evidence) (state : BundleWork.State) (b : Nat) : Prop :=
  ∃ (place : Placed a.input t b) (moved : IteratorExecution.Prepared),
    IteratorExecution.execute v p h raw f (relocate q place.image) table = some (d,state) ∧
    IteratorExecution.Verified v p h raw f (relocate q place.image) table moved t d state ∧
    moved.input = a.input ∧ moved.owners = a.owners ∧ moved.wire = a.wire ∧
    moved.env.provider = b ∧ moved.input.slide = q.slide ∧
    Placed moved.input t (scratch moved.input t b) ∧
    Space moved.input t b (scratch moved.input t b) (scratch moved.input t b+112) ∧
    ∀ rest prior m, Changes b (load rest prior b) m →
      ∀ sp ptr, Space moved.input t b sp ptr →
      ∀ fill regs : Bank, (∀ k, fill k < 2^64) → regs 29 < 2^64 →
      ∀ caller : Caller,
        let process := mounted m b sp ptr moved.input t fill
        moved.env.resolver = resolver process b ∧ Agrees moved.input t process ∧
        run v raw f b sp ptr moved.input t
          (IteratorBatch.contextAt p h moved.input moved.env table t.wire)
          state caller t.wire.frames.length 0 process regs BundleWork.initial

theorem realized {a t d state}
    (proof : IteratorExecution.Verified v p h raw f q table a t d state)
    (place : Placed a.input t b) : Realized v p h raw f q table a t d state b := by
  obtain ⟨moved,prep,same,owners,wire,ok⟩ := relocated v p h raw f q table proof place.image
  obtain ⟨a',t',proof',provider,slide,_,all⟩ :=
    ProcessContinuity.executed v raw f p h (relocate q place.image) table place.image ok
  cases Option.some.inj (prep.symm.trans proof'.prepared)
  have prepared := proof'.batch.prepared
  rw [same] at prepared
  cases Option.some.inj (proof.batch.prepared.symm.trans prepared)
  obtain ⟨slot,space⟩ := writable proof'.batch.prepared
    (geometry v p h raw f (relocate q place.image) table proof') place.image
  exact ⟨place,moved,ok,proof',same,owners,wire,provider,slide,slot,space,
    all (by rw [same]; exact place.separate)⟩

/-- Construct a free provider window in at most 131 probes, from any
accepted execution, with no disjointness or additional alignment premise
on its original provider. All free candidates realize the same result. -/
theorem executed {d state}
    (ok : IteratorExecution.execute v p h raw f q table = some (d,state)) :
    ∃ a t, IteratorExecution.Verified v p h raw f q table a t d state ∧
      Geometry a.input t ∧
      (∀ k, k < 512 → k ∉ blocked a.input t →
        Realized v p h raw f q table a t d state (base k)) ∧
      ∀ start, start ≤ 381 →
        start ≤ pick a.input t start ∧ pick a.input t start ≤ start+130 ∧
        Realized v p h raw f q table a t d state (base (pick a.input t start)) := by
  obtain ⟨a,_,_,t,proof⟩ := IteratorExecution.verified v p h raw f q table ok
  have shape := geometry v p h raw f q table proof
  refine ⟨a,t,proof,shape,fun _ size free =>
    realized v p h raw f q table proof (placed shape size free),?_⟩
  intro start room
  obtain ⟨lo,hi,place⟩ := selected shape start room
  exact ⟨lo,hi,realized v p h raw f q table proof place⟩

end
end Fastpq.Security.ProcessPlacement
