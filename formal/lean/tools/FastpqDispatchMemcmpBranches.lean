import FastpqDispatchMemcmpLink
import FastpqDispatchMemcmpCore
import FastpqDispatchDigest
import FastpqDispatchLink

/-! Calls in the linked Core test use several branch islands. Check every
hop in the same slid byte map. Only BL writes the link register. A direct
branch disassembly or the development object offsets alone would miss the
islands and the different field layout in the test build.

TODO: derive the symbol and island allocation for the production build
and relate its State layout and load commands to the live borrows. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn direct_trigger_lifecycle_origin(
-- Rust: crates/iroha_crypto/src/hash.rs::impl<T> PartialEq for HashOf<T>
namespace Fastpq.Security.DispatchMemcmpBranches
open DispatchMemcmpCore
open IteratorMapping (Process fetch)
open PlatformLink (Block put)
open DispatchNative (destination)
open DispatchMemcmpLink (fetched)
set_option maxRecDepth 16384
set_option maxHeartbeats 1300000

abbrev Section := Nat × List Nat
abbrev Island := Nat × Nat

structure Route where
  origin : Section
  index : Nat
  jumps : List Island
  dest : Nat
  deriving DecidableEq

def routes : List Route :=
  [⟨(entryPrepPC,entryPrep),10,entryNeIslands,entryNePC⟩,
   ⟨(callPrepPC,callPrep),11,fromEntryIslands,fromEntryPC⟩,
   ⟨(callPrepPC,callPrep),21,callNeIslands,callNePC⟩,
   ⟨(txPrepPC,txPrep),6,txHashIslands,txHashPC⟩,
   ⟨(txPrepPC,txPrep),16,txNeIslands,txNePC⟩,
   ⟨(entryNePC,entryNe),2,[],entryEqPC⟩,
   ⟨(callNePC,callNe),2,[],callEqPC⟩,
   ⟨(txNePC,txNe),2,txEqIslands,txEqPC⟩,
   ⟨(entryEqPC,entryEq),27,entryBytesIslands,entryBytesPC⟩,
   ⟨(callEqPC,callEq),27,[],callBytesPC⟩,
   ⟨(txEqPC,txEq),27,[],txBytesPC⟩,
   ⟨(entryBytesPC,entryBytes),4,[],stubPC⟩,
   ⟨(callBytesPC,callBytes),4,[],stubPC⟩,
   ⟨(txBytesPC,txBytes),4,[],stubPC⟩]

def callers : List Section :=
  [(entryPrepPC,entryPrep),(callPrepPC,callPrep),(txPrepPC,txPrep),
   (entryNePC,entryNe),(callNePC,callNe),(txNePC,txNe),
   (entryEqPC,entryEq),(callEqPC,callEq),(txEqPC,txEq),
   (entryBytesPC,entryBytes),(callBytesPC,callBytes),(txBytesPC,txBytes),
   (fromEntryPC,fromEntry),(originEntryHashPC,originEntryHash),
   (originCallHashPC,originCallHash),(originTxHashPC,originTxHash)]

def sections := callers ++ [(stubPC,stub),(helperPC,helper),(commonPC,common)] ++
  (routes.flatMap Route.jumps).map (fun h => (h.1,[h.2]))

def inside (a : Section) : Bool :=
  a.1 % 4 == 0 && 0x100000000 ≤ a.1 && a.1+4*a.2.length ≤ 0x13311c000 &&
    a.2.all (· < 2^32)

def separate (a b : Section) :=
  a.1+4*a.2.length ≤ b.1 ∨ b.1+4*b.2.length ≤ a.1

def head (dest : Nat) (xs : List Island) : Nat :=
  match xs with | [] => dest | x::_ => x.1

def chained (dest : Nat) : List Island → Bool
  | [] => true
  | (p,w)::xs => w / 2^26 == 5 && 2^28 ≤ p &&
    destination p w == head dest xs && chained dest xs

def pc (r : Route) := r.origin.1 + 4*r.index

def checked (r : Route) :=
  r.origin ∈ callers ∧ r.index < r.origin.2.length ∧
  DispatchNative.relocate 0x94000000 (pc r) (head r.dest r.jumps) =
    r.origin.2[r.index]? ∧ chained r.dest r.jumps = true

instance (r : Route) : Decidable (checked r) := by unfold checked; infer_instance
instance (a b : Section) : Decidable (separate a b) := by unfold separate; infer_instance

theorem census :
    routes.length = 14 ∧ (routes.flatMap Route.jumps).length = 18 ∧
    (sections.map fun s => s.2.length).sum = 232 ∧
    sections.all inside = true ∧ sections.Pairwise separate ∧
    ∀ r ∈ routes, checked r := by decide +kernel

/-- The original BL resolves to the head of the chain. Rebase both
addresses together before forming the displacement. -/
theorem relocation (r : Route) (hr : r ∈ routes) (slide : Nat) :
    Link.patch (slide + pc r : Nat) (slide + head r.dest r.jumps : Nat) = r.origin.2[r.index]? := by
  obtain ⟨_,hi,eq,_⟩ := census.2.2.2.2.2 r hr
  rw [DispatchLink.patch] at eq
  split at eq
  · rw [← eq]
    have same : (↑(slide + head r.dest r.jumps) : Int) - ↑(slide + pc r) =
        (↑(head r.dest r.jumps) : Int) - ↑(pc r) := by omega
    simp only [Link.patch,same]
  · rw [List.getElem?_eq_getElem hi] at eq; contradiction

structure Valid (slide : Nat) : Prop where
  align : slide % 4096 = 0
  bound : slide + 0x1344b8000 ≤ 2^64

def place (prior : Process) (slide : Nat) : List Section → Process
  | [] => prior
  | (p,ws)::xs => put (place prior slide xs) (slide+p) ws

def Mapped (m : Process) (slide : Nat) :=
  ∀ a ∈ sections, Block m (slide+a.1) a.2

theorem fit {a : Section} (mem : a ∈ sections) :
    a.1 % 4 = 0 ∧ 0x100000000 ≤ a.1 ∧ a.1+4*a.2.length ≤ 0x13311c000 ∧
      ∀ w ∈ a.2, w < 2^32 := by
  have h := List.all_eq_true.mp census.2.2.2.1 _ mem
  simp only [inside,Bool.and_eq_true,beq_iff_eq,decide_eq_true_eq,List.all_eq_true] at h
  exact ⟨h.1.1.1,h.1.1.2,h.1.2,h.2⟩

theorem mapped (prior : Process) {slide : Nat} (v : Valid slide) :
    Mapped (place prior slide sections) slide := by
  suffices ∀ xs : List Section, (∀ a ∈ xs, a ∈ sections) → xs.Pairwise separate →
      ∀ b ∈ xs, Block (place prior slide xs) (slide+b.1) b.2 from
    this sections (fun _ h => h) census.2.2.2.2.1
  intro xs
  induction xs with
  | nil => simp
  | cons a xs ih =>
    intro mem pair b hb
    obtain ⟨al,_,hi,_⟩ := fit (mem _ hb)
    have := v.align
    have := v.bound
    refine ⟨by omega,by omega,?_⟩
    intro j hj
    obtain ⟨apart,tail⟩ := List.pairwise_cons.mp pair
    rcases List.mem_cons.mp hb with e|h
    · subst b
      rw [place,put]
      split
      · rw [Nat.add_sub_cancel_left]
      · omega
    · have sep := apart _ h
      unfold separate at sep
      rw [place,put]
      split
      · omega
      · exact (ih (fun y k => mem y (List.mem_cons_of_mem _ k)) tail b h).cells _ hj

variable {m : Process} {slide : Nat}

theorem outside (prior : Process) (slide p : Nat)
    (away : p < slide+0x100000000 ∨ slide+0x13311c000 ≤ p) :
    place prior slide sections p = prior p := by
  suffices ∀ xs : List Section, (∀ a ∈ xs, a ∈ sections) →
      place prior slide xs p = prior p from this sections (fun _ h => h)
  intro xs
  induction xs with
  | nil => intro _; rfl
  | cons a xs ih =>
    intro mem
    obtain ⟨_,lo,hi,_⟩ := fit (mem a (.head _))
    rw [place,put]
    split
    · omega
    · exact ih (fun y k => mem y (List.mem_cons_of_mem _ k))

private theorem shift (slide p w : Nat) (hi : 2^28 ≤ p) :
    destination (slide+p) w = slide+destination p w := by
  simp only [destination,Nat.blt_eq]
  split <;> omega

/-- An island executes B, leaving X30 unchanged. The number of words
to fetch comes from the chain, not a guessed final address. -/
def follow (m : Process) (lr p : Nat) : Nat → Option (Nat × Nat)
  | 0 => some (p,lr)
  | n+1 => do
    let w ← fetch m p
    guard (w / 2^26 = 5)
    follow m lr (destination p w) n

def call (m : Process) (pc n : Nat) : Option (Nat × Nat) := do
  let w ← fetch m pc
  guard (w / 2^26 = 37)
  follow m (pc+4) (destination pc w) n

private theorem hops (h : Mapped m slide) (d lr : Nat) (xs : List Island)
    (ok : chained d xs = true) (present : ∀ x ∈ xs, (x.1,[x.2]) ∈ sections) :
    follow m lr (slide+head d xs) xs.length = some (slide+d,lr) := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    rcases x with ⟨p,w⟩
    obtain ⟨⟨⟨tag,hi⟩,dst⟩,next⟩ :
        ((w / 2^26 = 5 ∧ 2^28 ≤ p) ∧ destination p w = head d xs) ∧ chained d xs = true := by
      simpa only [chained,Bool.and_eq_true,beq_iff_eq,decide_eq_true_eq] using ok
    have block := h _ (present (p,w) (.head _))
    have size : w < 2^32 := (fit (present (p,w) (.head _))).2.2.2 _ (.head _)
    have load : fetch m (slide+p) = some w := fetched block (i := 0) rfl size
    change follow m lr (slide+p) (xs.length+1) = _
    rw [follow,load]
    simp only [tag,guard,Option.bind_eq_bind,Option.bind_some,↓reduceIte,Option.pure_def,
      shift slide p w hi,dst]
    exact ih next (fun x k => present x (List.mem_cons_of_mem _ k))

theorem called (h : Mapped m slide) (r : Route) (mem : r ∈ routes) :
    call m (slide+pc r) r.jumps.length = some (slide+r.dest,slide+pc r+4) := by
  obtain ⟨src,hi,patch,chain⟩ := census.2.2.2.2.2 r mem
  have inText : r.origin ∈ sections :=
    List.mem_append_left _ (List.mem_append_left _ src)
  have lt := (fit inText).2.2.2 _ (List.getElem_mem hi)
  have load : fetch m (slide+pc r) = some r.origin.2[r.index] := by
    rw [pc,← Nat.add_assoc]
    exact fetched (h _ inText) (List.getElem?_eq_getElem hi) lt
  rw [List.getElem?_eq_getElem hi] at patch
  obtain ⟨_,_,_,tag,dst,_⟩ := DispatchLink.correct patch
  have large : 2^28 ≤ pc r := by have := (fit inText).2.1; unfold pc; omega
  rw [call,load]
  simp only [tag,guard,Option.bind_eq_bind,Option.bind_some,↓reduceIte,Option.pure_def,
    shift _ _ _ large,dst]
  apply hops h _ _ _ chain
  intro x hx
  exact List.mem_append_right _ (List.mem_map.mpr ⟨x,List.mem_flatMap.mpr ⟨r,mem,hx⟩,rfl⟩)

#print axioms census
#print axioms relocation
#print axioms fit
#print axioms mapped
#print axioms outside
#print axioms called
end Fastpq.Security.DispatchMemcmpBranches
