import FastpqFundedArena

/-! Byte writes for the measured 64-bit Interval layout. A reservation
supplies a block, not a promise that arbitrary natural numbers are
valid pointers. A nonempty block must start at a nonzero aligned address
and fit the address space. The model observes the 25 field bytes. It
does not read padding. Its update chooses to leave padding alone.
TODO: prove allocator provenance and actual machine-load and store
refinement, including unobservable padding writes and cleanup. -/
namespace Fastpq.Security.FundedMemory
open FundedArena
set_option maxHeartbeats 1600000
set_option maxRecDepth 8192

abbrev Memory := UInt64 → UInt8
abbrev Encoding := Interval → Nat → UInt8

def address (base i : Nat) := base + 32 * i

def Block (back : Backing) : Prop :=
  back.capacity = 0 ∨
    0 < back.address ∧ back.address % 8 = 0 ∧ back.address + back.held ≤ 2^64

structure Safe (back : Backing) (addr : Nat) : Prop where
  positive : 0 < addr
  aligned : addr % 8 = 0
  lower : back.address ≤ addr
  upper : addr + 32 ≤ back.address + back.held
  fits : addr + 32 ≤ 2^64

def write (encode : Encoding) (mem : Memory) (addr : Nat) (n : Interval) : Memory :=
  fun ptr => if addr ≤ ptr.toNat ∧ ptr.toNat < addr + 25
    then encode n (ptr.toNat - addr) else mem ptr

inductive Stores (encode : Encoding) (back : Backing) (start : Memory) : Memory → Prop
  | nil : Stores encode back start start
  | put {m addr} (past : Stores encode back start m) (safe : Safe back addr) (n : Interval) :
      Stores encode back start (write encode m addr n)

def Reflects (encode : Encoding) (a : Arena) (mem : Memory) : Prop :=
  ∀ i n, a.nodes[i]? = some n → ∀ k, k < 25 →
    mem (UInt64.ofNat (address a.backing.address i + k)) = encode n k

variable {a b : Arena} {fs : List Nat} {i j addr k : Nat} {back : Backing}
  {encode : Encoding} {m start : Memory} {n : Interval}

theorem safe (ok : Valid a fs) (block : Block a.backing) (index : i < a.nodes.length) :
    Safe a.backing (address a.backing.address i) := by
  have bound := (FundedArena.slot ok index).2.1
  have len := ok.cap
  rcases block with empty|⟨pos,align,fit⟩
  · omega
  constructor <;> unfold address <;> omega

theorem pointer (p : Safe back addr) (hk : k < 32) :
    (UInt64.ofNat (addr + k)).toNat = addr + k := by
  have endAddr := p.fits
  change (addr + k) % (2^64) = addr + k
  exact Nat.mod_eq_of_lt (by omega)

theorem outside (writes : Stores encode back start m) (ptr : UInt64)
    (disjoint : ptr.toNat < back.address ∨ back.address + back.held ≤ ptr.toNat) :
    m ptr = start ptr := by
  induction writes with
  | nil => rfl
  | put past h n ih =>
    have lo := h.lower
    have hi := h.upper
    unfold write
    split
    · omega
    exact ih

/-- One in-place edit, reuse, release or append. The initialized prefix
may grow. The edited index need only be in the new prefix. -/
theorem cell (block : Block a.backing) (memory : Reflects encode a m)
    (valid : Valid b fs) (same : b.backing = a.backing)
    (hit : b.nodes[i]? = some n) (frame : ∀ j, i ≠ j → b.nodes[j]? = a.nodes[j]?) :
    Safe a.backing (address a.backing.address i) ∧
    Reflects encode b (write encode m (address a.backing.address i) n) := by
  have avail : Block b.backing := same.symm ▸ block
  have target := safe valid avail (List.getElem?_eq_some_iff.mp hit).choose
  rw [same] at target
  refine ⟨target,?_⟩
  intro j x read off small
  have h := safe valid avail (List.getElem?_eq_some_iff.mp read).choose
  rw [same] at h ⊢
  unfold write
  rw [pointer h (by omega : off < 32)]
  by_cases eq : i = j
  · subst j
    cases Option.some.inj (read.symm.trans hit)
    simp [small]
  · rw [frame j eq] at read
    split
    · unfold address at *
      omega
    exact memory j x read off small

/-- Every indexed edit sequence has a realization by aligned in-block
stores starting in the supplied memory. Root updates are metadata. -/
theorem realized (ok : Valid a fs) (block : Block a.backing)
    (memory : Reflects encode a start) (seq : Edits a b) :
    ∃ m, Stores encode a.backing start m ∧ Reflects encode b m := by
  induction seq with
  | nil => exact ⟨start,.nil,memory⟩
  | take past h ih =>
    obtain ⟨m,writes,image⟩ := ih
    obtain ⟨same,_,valid⟩ := FundedArena.retained ok past
    have next := checked_take valid h
    obtain ⟨location,new⟩ := cell (by rw [same];exact block) image next.valid
      next.backing next.write next.keep
    rw [← same] at writes ⊢
    exact ⟨_,.put writes location _,new⟩
  | drop past live ih =>
    obtain ⟨m,writes,image⟩ := ih
    obtain ⟨same,_,valid⟩ := FundedArena.retained ok past
    obtain ⟨hit,_,backing,_,frame⟩ := released_frame valid live
    obtain ⟨location,new⟩ := cell (by rw [same];exact block) image (released valid live)
      backing hit frame
    rw [← same] at writes ⊢
    exact ⟨_,.put writes location _,new⟩
  | @edit b i n past live height ih =>
    obtain ⟨m,writes,image⟩ := ih
    obtain ⟨same,_,valid⟩ := FundedArena.retained ok past
    have index := ((partition valid).mp live).1
    obtain ⟨location,new⟩ := cell (by rw [same];exact block) image (updated valid live n height)
      rfl (List.getElem?_set_self index) (fun _ ne => List.getElem?_set_ne ne)
    rw [← same] at writes ⊢
    exact ⟨_,.put writes location _,new⟩
  | root past ih =>
    obtain ⟨m,writes,image⟩ := ih
    exact ⟨m,writes,image⟩

end Fastpq.Security.FundedMemory
