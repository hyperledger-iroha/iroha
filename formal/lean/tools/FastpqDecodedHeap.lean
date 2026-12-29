import FastpqDecodedRecipe

/-! Execute the vector drops on the post-binding byte memory. The traversal
reads capacity, pointer and length at offsets 0, 8 and 16. The effect pass
reads each descriptor again at its call site, checks the live grant,
consumes it once and removes access to its full capacity. Child vectors
therefore have to be released before the slice that contains them. -/

-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct DecodedProof {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct FriRound {
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::struct MultiproofPlan {
namespace Fastpq.Security.DecodedHeap
open DecodedRecipe (Field Task program cursor)
open ReportDrop (Owners unmap consume word)
open ReturnBytes (Memory)
set_option maxRecDepth 16384
set_option maxHeartbeats 1000000

structure Header where
  pointer : Nat
  length : Nat
  capacity : Nat
  deriving DecidableEq, Repr

structure Request where
  slot : Nat
  alignment : Nat
  stride : Nat
  header : Header
  deriving DecidableEq, Repr

def Request.bytes (q : Request) := q.header.capacity*q.stride

def header (m : Memory) (p : Nat) : Option Header := do
  let cap ← word m p
  let ptr ← word m (p+8)
  let len ← word m (p+16)
  return ⟨ptr,len,cap⟩

def read (m : Memory) (base : Nat) (f : Field) : Option Request := do
  let p := base+f.offset
  guard (p%8 = 0 ∧ p+24 ≤ 2^64)
  let h ← header m p
  let _ ← ReportDrop.layout h.pointer h.length h.capacity f.alignment f.stride
  return ⟨p,f.alignment,f.stride,h⟩

def visit (m : Memory) (p : Nat) (t : Task) : Option (List Request) := do
  let q ← read m p t.field
  if t.nested.isEmpty then return [q]
  else
    let locs ← cursor q.header.pointer q.stride q.header.length (q.header.length+1) 0
    let parts ← locs.mapM fun base => t.nested.mapM (read m base)
    return parts.flatten ++ [q]

def gather (m : Memory) (p : Nat) (tasks : List Task) :=
  (tasks.mapM (visit m p)).map List.flatten

def schedule (m : Memory) (p : Nat) := program.bind (gather m p)

theorem schedule_eq (m : Memory) (p : Nat) :
    schedule m p = gather m p (DecodedRecipe.proof ++ DecodedRecipe.plans) := by
  rw [schedule,DecodedRecipe.decoded,Option.bind_some]

theorem header_iff (m : Memory) (p : Nat) (h : Header) :
    header m p = some h ↔ word m p = some h.capacity ∧
      word m (p+8) = some h.pointer ∧ word m (p+16) = some h.length := by
  cases h
  simp [header,Option.bind_eq_some_iff]
  constructor
  · rintro ⟨_,cap,_,ptr,_,len,rfl,rfl,rfl⟩
    exact ⟨cap,ptr,len⟩
  · rintro ⟨cap,ptr,len⟩
    exact ⟨_,cap,_,ptr,_,len,rfl,rfl,rfl⟩

theorem read_iff (m : Memory) (p : Nat) (f : Field) (q : Request) :
    read m p f = some q ↔
      q.slot = p+f.offset ∧ q.alignment = f.alignment ∧ q.stride = f.stride ∧
      q.slot%8 = 0 ∧ q.slot+24 ≤ 2^64 ∧ header m q.slot = some q.header ∧
      0 < q.header.pointer ∧ 0 < q.alignment ∧ 0 < q.stride ∧
      q.header.pointer % q.alignment = 0 ∧ q.header.length ≤ q.header.capacity ∧
      q.bytes < 2^63 ∧ q.header.pointer+q.bytes ≤ 2^64 := by
  cases q with
  | mk pos a w h =>
    simp only [read,guard,bind,Option.bind_eq_some_iff,pure,Option.some.injEq,Request.mk.injEq]
    simp only [ReportDrop.layout,Request.bytes]
    split
    · rename_i addr
      constructor
      · rintro ⟨_,_,r,eq,act,ok,rfl,rfl,rfl,rfl⟩
        split at ok
        · exact ⟨rfl,rfl,rfl,addr.1,addr.2,eq,by assumption⟩
        · cases ok
      · rintro ⟨rfl,rfl,rfl,_,_,eq,valid⟩
        refine ⟨(),rfl,h,eq,?_,?_,rfl,rfl,rfl,rfl⟩
        · exact if h.capacity = 0 then .empty else .free h.pointer (h.capacity*f.stride) f.alignment
        · split
          · split <;> rfl
          · contradiction
    · rename_i addr
      constructor
      · rintro ⟨_,bad,_⟩; cases bad
      · rintro ⟨rfl,_,_,a₁,a₂,_⟩
        exact (addr ⟨a₁,a₂⟩).elim

theorem elements (m : Memory) (p : Nat) (f : Field) (q : Request)
    (got : read m p f = some q) :
    cursor q.header.pointer q.stride q.header.length (q.header.length+1) 0 =
      some (List.ofFn fun j : Fin q.header.length => q.header.pointer+j.val*q.stride) := by
  obtain ⟨_,_,_,_,_,_,_,_,stride,_,len,lim,addr⟩ := (read_iff m p f q).mp got
  have length := Nat.mul_le_mul_right q.stride len
  have lower := Nat.le_mul_of_pos_right q.header.length stride
  unfold Request.bytes at lim addr
  simpa only [Nat.zero_add] using
    DecodedRecipe.loop q.header.pointer q.stride q.header.length 0 q.header.length
      (by omega) (by omega) (by omega) stride

abbrev State := Owners × Memory

/-- An empty capacity has no grant. A nonzero capacity requires the
original live allocation with exactly the computed layout. -/
def step (s : State) (q : Request) : Option State :=
  if header s.2 q.slot = some q.header then
    if q.bytes = 0 then some s
    else if s.1.live q.header.pointer = some (.allocation q.bytes q.alignment) then
      some (consume s.1 q.header.pointer,unmap s.2 q.header.pointer q.bytes)
    else none
  else none

def retire (s : State) : List Request → Option State
  | [] => some s
  | q::qs => (step s q).bind fun s' => retire s' qs

def run (h : Owners) (p : Nat) (m : Memory) :=
  (schedule m p).bind (retire (h,m))

theorem request (s t : State) (q : Request) (ok : step s q = some t) :
    header s.2 q.slot = some q.header ∧
    ((q.bytes = 0 ∧ t = s) ∨
      (q.bytes ≠ 0 ∧ s.1.live q.header.pointer = some (.allocation q.bytes q.alignment) ∧
       t = (consume s.1 q.header.pointer,unmap s.2 q.header.pointer q.bytes))) := by
  unfold step at ok
  split at ok
  · refine ⟨by assumption,?_⟩
    split at ok
    · exact .inl ⟨by assumption,(Option.some.inj ok).symm⟩
    · split at ok
      · exact .inr ⟨by assumption,by assumption,(Option.some.inj ok).symm⟩
      · cases ok
  · cases ok

theorem fresh (s : State) (q : Request) (size : 0 < q.bytes) :
    (step s q).isSome = true ↔ header s.2 q.slot = some q.header ∧
      s.1.live q.header.pointer = some (.allocation q.bytes q.alignment) := by
  simp only [step,show q.bytes ≠ 0 by omega,↓reduceIte]
  split <;> simp_all

def released : List Request → List Nat
  | [] => []
  | q::qs => if q.bytes = 0 then released qs else q.header.pointer :: released qs

theorem remaining (s t : State) (qs : List Request) (ok : retire s qs = some t) (p : Nat) :
    t.1.live p = if p ∈ released qs then none else s.1.live p := by
  induction qs generalizing s with
  | nil => cases ok; simp [released]
  | cons q qs ih =>
    obtain ⟨u,first,tail⟩ := Option.bind_eq_some_iff.mp ok
    rw [ih u tail]
    rcases (request _ _ _ first).2 with ⟨empty,rfl⟩|⟨large,_,rfl⟩
    · simp [released,empty]
    · simp only [released,large,↓reduceIte,List.mem_cons,consume]
      split <;> split <;> simp_all

theorem unique (s t : State) (qs : List Request) (ok : retire s qs = some t) :
    (released qs).Nodup ∧ ∀ p ∈ released qs, (s.1.live p).isSome = true := by
  induction qs generalizing s with
  | nil => simp [released]
  | cons q qs ih =>
    obtain ⟨u,first,tail⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨nd,each⟩ := ih u tail
    rcases (request _ _ _ first).2 with ⟨empty,rfl⟩|⟨large,live,rfl⟩
    · simpa only [released,empty,↓reduceIte] using And.intro nd each
    · have unused : q.header.pointer ∉ released qs := by
        intro mem
        have use := each _ mem
        rw [show (consume s.1 q.header.pointer,unmap s.2 q.header.pointer q.bytes).1.live
          q.header.pointer = none from (ReportDrop.consumed ..).1] at use
        cases use
      simp only [released,large,↓reduceIte,List.nodup_cons]
      refine ⟨⟨unused,nd⟩,?_⟩
      intro p hp
      rcases List.mem_cons.mp hp with rfl|mem
      · rw [live]; rfl
      · have ne : p ≠ q.header.pointer := by intro eq; subst p; exact unused mem
        simpa only [consume,ne,↓reduceIte] using each p mem

theorem frame (s t : State) (qs : List Request) (ok : retire s qs = some t)
    (i : Nat) (off : s.1.unowned i) : t.2 i = s.2 i := by
  induction qs generalizing s with
  | nil => cases ok; rfl
  | cons q qs ih =>
    obtain ⟨u,first,tail⟩ := Option.bind_eq_some_iff.mp ok
    rcases (request _ _ _ first).2 with ⟨_,rfl⟩|⟨_,live,rfl⟩
    · exact ih _ tail off
    · have clear : (consume s.1 q.header.pointer).unowned i := by
        intro ptr b hit
        unfold consume at hit
        simp only at hit
        split at hit
        · cases hit
        · exact off ptr b hit
      have outside : i < q.header.pointer ∨ q.header.pointer+q.bytes ≤ i := off _ _ live
      rw [ih _ tail clear]
      change unmap _ _ _ i = _
      unfold unmap
      split <;> first | rfl | omega

theorem gone (s t : State) (qs : List Request) (ok : retire s qs = some t)
    (i : Nat) (q : Request) (mem : q ∈ qs)
    (inside : q.header.pointer ≤ i ∧ i < q.header.pointer+q.bytes) : t.2 i = none := by
  have noRestore (l : List Request) (u : State) (done : retire u l = some t)
      (absent : u.2 i = none) : t.2 i = none := by
    induction l generalizing u with
    | nil => cases done; exact absent
    | cons x xs ih =>
      obtain ⟨v,call,more⟩ := Option.bind_eq_some_iff.mp done
      apply ih v more
      rcases (request _ _ _ call).2 with ⟨_,rfl⟩|⟨_,_,rfl⟩
      · exact absent
      · change unmap _ _ _ i = _
        unfold unmap
        split <;> first | rfl | assumption
  induction qs generalizing s with
  | nil => cases mem
  | cons x xs ih =>
    obtain ⟨u,call,tail⟩ := Option.bind_eq_some_iff.mp ok
    rcases List.mem_cons.mp mem with rfl|later
    · apply noRestore _ u tail
      rcases (request _ _ _ call).2 with ⟨zero,_⟩|⟨_,_,rfl⟩
      · omega
      · change unmap _ _ _ i = _
        unfold unmap
        split <;> first | rfl | omega
    · exact ih _ tail later

end Fastpq.Security.DecodedHeap
