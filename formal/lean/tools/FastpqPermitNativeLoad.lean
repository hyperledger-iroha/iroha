import FastpqPermitNative
import FastpqCaptureLoading

/-! Load the arm64 Core test executable's __TEXT segment at any admissible
page-aligned slide. The captured file is sparse. Its 65 instruction words
are fixed, and every other byte is free. An instruction read checks all
four byte permissions, the address boundary and machine alignment.

The machine uses relative stack and data coordinates and unslid PCs. The
caller reserves the virtual range. TODO: establish the actual OS reservation,
dyld fixups outside __TEXT and frame invariants of the entry point. -/
namespace Fastpq.Security.PermitNativeLoad
open PermitNativeLink
open PermitNative (fetch fetchBody executeWith initial observe retire)
open IteratorMapping (Process Completion)
open IteratorProcess (CanStore store)
set_option maxRecDepth 16384
set_option maxHeartbeats 2200000

def command : List Nat := [
  25,0,0,0,200,2,0,0,95,95,84,69,88,84,0,0,0,0,0,0,0,0,0,0,
  0,0,0,0,1,0,0,0,0,192,115,50,0,0,0,0,0,0,0,0,0,0,0,0,
  0,192,115,50,0,0,0,0,5,0,0,0,5,0,0,0,8,0,0,0,0,0,0,0]

def image := 0x100000000
def size := 846446592

theorem layout :
    IteratorMapping.segment command = ⟨image,51663*16384,0,size,5,5,0⟩ := by rfl

def valid (slide : Nat) :=
  slide % 16384 = 0 ∧ slide+image+size ≤ 2^64

/-- Place the captured words in file order, with no constraints on the
contents of any bytes outside the windows and branch islands. -/
def disk (rest : Completion) (i : Nat) : UInt8 :=
  match fetch (image + 4*(i/4)) with
  | none => rest i
  | some w => (w/256^(i%4)).toUInt8

def load (rest : Completion) (prior : Process) (slide : Nat) : Process := fun p =>
  let seg := IteratorMapping.segment command
  let page := p/16384
  let start := (slide+seg.vm)/16384
  if start ≤ page ∧ page < start+seg.span/16384 then
    let i := (page-start)*16384+p%16384
    if i < seg.size then some ⟨disk rest (seg.off+i),seg.initProt,some (seg.off+i)⟩
    else some ⟨0,seg.initProt,none⟩
  else prior p

def mapped (rest : Completion) (slide : Nat) (m : Process) :=
  ∀ i, i < size → m (slide+image+i) = some ⟨disk rest i,5,some i⟩

variable {slide pc w : Nat} {rest : Completion} {prior m m' : Process}

theorem mapping (v : valid slide) : mapped rest slide (load rest prior slide) := by
  intro i bound
  have align := v.1
  have idx : ((slide+image+i)/16384-(slide+image)/16384)*16384 +
      (slide+image+i)%16384 = i := by unfold image; omega
  simp only [load,layout,idx,bound,↓reduceIte,Nat.zero_add]
  split
  · rfl
  · unfold image size at *
    omega

theorem outside (v : valid slide) {p : Nat}
    (apart : p < slide+image ∨ slide+image+size ≤ p) :
    load rest prior slide p = prior p := by
  have align := v.1
  simp only [load,layout]
  split
  · unfold image size at *
    omega
  · rfl

theorem maintained (h : mapped rest slide m)
    (same : ∀ p c, m p = some c → IteratorMapping.writable c.perm = false → m' p = m p) :
    mapped rest slide m' := by
  intro i small
  rw [same _ _ (h _ small) (show IteratorMapping.writable 5 = false by decide),h i small]

theorem retained (h : mapped rest slide m) (writes : CaptureLoading.Stores m m') :
    mapped rest slide m' := by
  induction writes with
  | refl => exact h
  | @step t a n prev ok ih =>
    apply maintained ih
    intro p c hit ro
    rw [store]
    split
    · obtain ⟨d,there,can,_⟩ := ok (p-a) (by omega)
      rw [show a+(p-a) = p by omega,hit] at there
      cases there
      rw [ro] at can
      contradiction
    · rfl

theorem inside (b : Body) (read : fetchBody b pc = some w) :
    image ≤ pc ∧ pc+4 ≤ image+size ∧ w < 2^32 := by
  have fine : image ≤ entry b ∧ entry b+4*(linked b).length+3 ≤ image+size ∧
      ∀ x ∈ linked b, x < 2^32 := by cases b <;> decide
  unfold fetchBody at read
  split at read
  · obtain ⟨hit,_⟩ := List.getElem?_eq_some_iff.mp read
    exact ⟨by omega,by omega,fine.2.2 _ (List.mem_of_getElem? read)⟩
  · contradiction

private theorem present {xs : List (Nat × Nat)} (hit : xs.lookup pc = some w) :
    (pc,w) ∈ xs := by
  induction xs with
  | nil => contradiction
  | cons x xs ih =>
    obtain ⟨a,b⟩ := x
    by_cases eq : pc = a
    · subst a
      simp [List.lookup] at hit
      subst b
      exact .head _
    · simp only [List.lookup,show (pc == a) = false by simp [eq]] at hit
      exact .tail _ (ih hit)

theorem bounds (read : fetch pc = some w) :
    pc%4 = 0 ∧ image ≤ pc ∧ pc+4 ≤ image+size ∧ w < 2^32 := by
  simp only [fetch] at read
  split at read
  · rename_i align
    refine ⟨align,?_⟩
    cases ha : fetchBody .apply pc with
    | some x => simp [ha] at read; subst x; exact inside _ ha
    | none =>
      cases hg : fetchBody .glue pc with
      | some x => simp [ha,hg] at read; subst x; exact inside _ hg
      | none =>
        cases hd : fetchBody .destroy pc with
        | some x => simp [ha,hg,hd] at read; subst x; exact inside _ hd
        | none =>
          simp [ha,hg,hd] at read
          have small : ∀ p ∈ islands, image ≤ p.1 ∧ p.1+4 ≤ image+size ∧ p.2 < 2^32 :=
            by decide
          exact small (pc,w) (present read)
  · contradiction

private theorem packed (w : Nat) (width : w < 2^32) :
   w%256+256*((w/256)%256 +256*((w/65536)%256+256*((w/16777216)%256))) = w := by omega

private theorem window {base n : Nat} (aligned : pc%4 = 0) (lo : base ≤ pc)
    (a : base%4 = 0) (small : n < 4) :
    base+4*((pc-base+n)/4) = pc ∧ (pc-base+n)%4 = n := by omega

private theorem cell (n : Nat) (small : n < 4) (word : fetch pc = some w)
    (aligned : pc%4 = 0) (lo : image ≤ pc) :
    (disk rest (pc-image+n)).toNat = w/256^n%256 := by
  obtain ⟨base,lane⟩ := window aligned lo (by decide) small
  rw [disk,base,word,lane]
  rfl

private theorem moved (h : mapped rest slide m) {p : Nat} (k : p < size) :
    IteratorMapping.readX m (slide+image+p) = some (disk rest p).toNat := by
  rw [IteratorMapping.readX,h p k]
  simp [IteratorMapping.executable]

private theorem view (h : mapped rest slide m) (word : fetch pc = some w) (n : Nat)
    (small : n < 4) : IteratorMapping.readX m (slide+pc+n) = some (w/256^n%256) := by
  obtain ⟨aligned,lo,hi,_⟩ := bounds word
  have k := moved h (p := pc-image+n) (by omega)
  rw [show slide+image+(pc-image+n) = slide+pc+n by omega,cell n small word aligned lo] at k
  exact k

private theorem assembled {pos : Nat} (ok : pos%4 = 0 ∧ pos+4 ≤ 2^64)
    (byte : ∀ n, n < 4 → IteratorMapping.readX m (pos+n) = some (w/256^n%256))
    (width : w < 2^32) : IteratorMapping.fetch m pos = some w := by
  have first : IteratorMapping.readX m pos = some (w%256) := by simpa using byte 0 (by decide)
  simp only [IteratorMapping.fetch,ok,and_self,↓reduceIte]
  rw [first,byte 1 (by decide),byte 2 (by decide),byte 3 (by decide)]
  exact congrArg some (packed w width)

theorem fetched (v : valid slide) (h : mapped rest slide m) (word : fetch pc = some w) :
    IteratorMapping.fetch m (slide+pc) = some w := by
  obtain ⟨aligned,lo,hi,width⟩ := bounds word
  exact assembled (by unfold valid at v; omega) (view h word) width

/-- Use the sparse capture as a domain restriction only. The instruction
itself is fetched from executable bytes of the process. -/
def read (slide : Nat) (m : Process) (pc : Nat) : Option Nat :=
  if (fetch pc).isSome then IteratorMapping.fetch m (slide+pc) else none

theorem agreement (v : valid slide) (h : mapped rest slide m) : read slide m = fetch := by
  funext pc
  unfold read
  cases hw : fetch pc with
  | none => rfl
  | some w => exact fetched v h hw

def run (slide : Nat) (m : Process) (s : WritePermits.Cursor) (applied : Bool) :=
  observe (executeWith (read slide m) 80 (if applied then entry .apply else entry .glue)
    (initial s false))

theorem simulated (v : valid slide) (writes : CaptureLoading.Stores (load rest prior slide) m)
    (s : WritePermits.Cursor) (applied : Bool) (fit : s.consumed+1 < 2^64) :
    run slide m s applied = PermitMir.run PermitMir.silent 6
      (if applied then PermitMir.applyCode else PermitMir.dropCode) 0 (PermitMir.init s) := by
  rw [run,agreement v (retained (mapping v) writes)]
  exact PermitNative.refinement s applied fit

end Fastpq.Security.PermitNativeLoad
