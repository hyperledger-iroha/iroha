import FastpqImportFrames

/-! Map the four captured runs of platform instructions used by the
short, disjoint copy and clear paths. Bytes in each gap retain their
previous mapping. Each fetch rechecks alignment and execute permission. -/
namespace Fastpq.Security.PlatformLink

open IteratorMapping (Process Cell combine readX)
open ImportLoader (platform entry)
open ImportResolve (Symbol)
set_option maxRecDepth 16384
set_option maxHeartbeats 260000
noncomputable section

def copyHead : List Nat := [
  0xcb010003,0xeb02007f,0x54000e43,0xaa0003e3,0xf101005f,0x54000cc3]
def copyTail : List Nat := [
  0xf8408426,0xf8008466,0xf1002042,0x54ffffa2,0xb1002042,0x540000a0,
  0x38401426,0x38001466,0xf1000442,0x54ffffa1,0xd65f03c0]
def zeroHead : List Nat := [
  0xaa0103e2,0x6e201c00,0xca010021,0xaa0003e3,0xf101005f,0x54000803]
def zeroTail : List Nat := [
  0xf8008461,0xf1002042,0x54ffffc2,0xb1002042,0x54000080,0x38001461,
  0xf1000442,0x54ffffc1,0xd65f03c0]

def fetch (m : Process) (cache : Nat) (k : Symbol) (off : Nat) :=
  IteratorMapping.fetch m (entry cache k+off)

def byte (w j : Nat) := (w / 256^(j%4)).toUInt8
def cell (ws : List Nat) (j : Nat) : Cell :=
  ⟨byte (ws[j/4]?.getD 0) j,5,none⟩

def put (m : Process) (base : Nat) (ws : List Nat) : Process := fun p =>
  if base ≤ p ∧ p < base + 4*ws.length then some (cell ws (p-base)) else m p

def install (m : Process) (cache : Nat) : Process :=
  put (put (put (put m (entry cache .zero) zeroHead)
    (entry cache .zero+0x110) zeroTail)
    (entry cache .copy) copyHead)
    (entry cache .copy+0x1a4) copyTail

structure Block (m : Process) (base : Nat) (ws : List Nat) : Prop where
  align : base%4 = 0
  limit : base+4*ws.length ≤ 2^64
  cells : ∀ j, j < 4*ws.length → m (base+j) = some (cell ws j)

structure Mapped (m : Process) (cache : Nat) : Prop where
  cHead : Block m (entry cache .copy) copyHead
  cTail : Block m (entry cache .copy+0x1a4) copyTail
  zHead : Block m (entry cache .zero) zeroHead
  zTail : Block m (entry cache .zero+0x110) zeroTail

variable {m m' : Process} {cache slide : Nat}

private theorem combineWord (w : Nat) (lt : w < 2^32) :
    combine (some (byte w 0).toNat) (some (byte w 1).toNat)
      (some (byte w 2).toNat) (some (byte w 3).toNat) = some w := by
  simp only [combine,Option.bind_eq_bind,Option.bind_some,Option.pure_def,byte,
    Nat.toUInt8,UInt8.toNat_ofNat',Nat.div_one,Nat.reduceMod,Nat.reducePow]
  congr 1
  omega

private theorem indexed {base : Nat} {ws : List Nat} (h : Block m base ws)
    {i w : Nat} (hit : ws[i]? = some w) {k : Nat} (hk : k < 4) :
    readX m (base+4*i+k) = some (byte w k).toNat := by
  have inBounds := (List.getElem?_eq_some_iff.mp hit).choose
  rw [Nat.add_assoc,readX,h.cells _ (by omega)]
  have shift : (4*i+k)/4 = i := by omega
  simp only [cell,shift,hit,Option.getD_some,byte,show (4*i+k)%4 = k%4 by omega,
    Option.bind_eq_bind,Option.bind_some,show IteratorMapping.executable 5 = true by decide,↓reduceIte]

private theorem get {base : Nat} {ws : List Nat} (h : Block m base ws)
    (small : ∀ w ∈ ws, w < 2^32) {i w : Nat} (hit : ws[i]? = some w) :
    IteratorMapping.fetch m (base+4*i) = some w := by
  obtain ⟨lt,eq⟩ := List.getElem?_eq_some_iff.mp hit
  have lim := h.limit
  have align := h.align
  have head : readX m (base+4*i) = some (byte w 0).toNat := indexed h hit (by decide : 0 < 4)
  have ok : (base+4*i)%4 = 0 ∧ base+4*i+4 ≤ 2^64 := by omega
  simp only [IteratorMapping.fetch,ok]
  rw [head,indexed h hit (by decide : 1 < 4),
    indexed h hit (by decide : 2 < 4),indexed h hit (by decide : 3 < 4)]
  exact combineWord w (small _ (List.mem_of_getElem? hit))

theorem copyHeadAt (h : Mapped m cache) {i w : Nat} (hit : copyHead[i]? = some w) :
    fetch m cache .copy (4*i) = some w := get h.cHead (by decide) hit

theorem copyTailAt (h : Mapped m cache) {i w : Nat} (hit : copyTail[i]? = some w) :
    fetch m cache .copy (0x1a4+4*i) = some w := by
  rw [fetch,← Nat.add_assoc]
  exact get h.cTail (by decide) hit

theorem zeroHeadAt (h : Mapped m cache) {i w : Nat} (hit : zeroHead[i]? = some w) :
    fetch m cache .zero (4*i) = some w := get h.zHead (by decide) hit

theorem zeroTailAt (h : Mapped m cache) {i w : Nat} (hit : zeroTail[i]? = some w) :
    fetch m cache .zero (0x110+4*i) = some w := by
  rw [fetch,← Nat.add_assoc]
  exact get h.zTail (by decide) hit

private theorem lengths :
    copyHead.length = 6 ∧ copyTail.length = 11 ∧ zeroHead.length = 6 ∧ zeroTail.length = 9 :=
  ⟨rfl,rfl,rfl,rfl⟩

/-- The loader changes just these four intervals. -/
theorem gap (m : Process) (cache p : Nat)
    (z : p < entry cache .zero ∨ entry cache .zero+24 ≤ p)
    (zt : p < entry cache .zero+0x110 ∨ entry cache .zero+0x134 ≤ p)
    (c : p < entry cache .copy ∨ entry cache .copy+24 ≤ p)
    (ct : p < entry cache .copy+0x1a4 ∨ entry cache .copy+0x1d0 ≤ p) :
    install m cache p = m p := by
  simp only [install,put,lengths.1,lengths.2.1,lengths.2.2.1,lengths.2.2.2]
  repeat' first | rfl | omega | split

theorem outside (m : Process) (cache p : Nat)
    (away : p < platform cache ∨ platform cache+0x9554 ≤ p) :
    install m cache p = m p := by
  apply gap <;> simp only [entry] <;> omega

theorem within (cache : Nat) :
    let img := ImportProviderData.platform
    ImportProvider.executable img = true ∧
      platform cache + ImportProvider.codeStart img ≤ entry cache .zero ∧
      entry cache .zero+0x134 ≤ entry cache .copy ∧
      entry cache .copy+0x1d0 ≤ platform cache + ImportProvider.codeEnd img ∧
      ImportProvider.codeEnd img ≤ ImportProvider.extent img := by
  obtain ⟨exec,lo,hi,span,_⟩ := ImportProvider.extents
  exact ⟨exec,by rw [lo,entry]; omega,by simp only [entry]; omega,
    by rw [hi,entry]; omega,by rw [hi,span]; decide⟩

theorem mapped (m : Process) {slide cache : Nat} (v : ImportLoader.Valid slide cache) :
    Mapped (install m cache) cache := by
  have bounds : ImportProvider.Valid (platform cache) (ImportLoader.dyld cache) :=
    (ImportProvider.shared cache v.pages v.room).2.1
  obtain ⟨align,_,limit,_⟩ := bounds
  refine ⟨⟨?_,?_,?_⟩,⟨?_,?_,?_⟩,⟨?_,?_,?_⟩,⟨?_,?_,?_⟩⟩ <;>
    simp only [install,put,entry,lengths.1,lengths.2.1,lengths.2.2.1,lengths.2.2.2,
      Nat.add_sub_cancel_left] <;> first | omega | intro j hj
  all_goals repeat' first | rfl | omega | split

/-- It suffices to preserve the captured bytes, all of which are read-only. -/
theorem retained (h : Mapped m cache)
    (same : ∀ p c, platform cache ≤ p → p < platform cache+0x9554 →
      m p = some c → IteratorMapping.writable c.perm = false → m' p = m p) :
    Mapped m' cache := by
  have keep (base : Nat) (ws : List Nat) (b : Block m base ws)
      (lo : platform cache ≤ base) (hi : base+4*ws.length ≤ platform cache+0x9554) :
      Block m' base ws := by
    refine ⟨b.align,b.limit,?_⟩
    intro j hj
    rw [same _ _ (by omega) (by omega) (b.cells j hj) (by simp [cell,IteratorMapping.writable]),
      b.cells j hj]
  refine ⟨keep _ _ h.cHead ?_ ?_,keep _ _ h.cTail ?_ ?_,
    keep _ _ h.zHead ?_ ?_,keep _ _ h.zTail ?_ ?_⟩ <;>
    simp only [entry,lengths.1,lengths.2.1,lengths.2.2.1,lengths.2.2.2] <;> omega

theorem preserved (h : Mapped m cache)
    (same : ∀ p, platform cache ≤ p → p < platform cache+0x9554 → m' p = m p) :
    Mapped m' cache := retained h (fun p _ lo hi _ _ => same p lo hi)

end
end Fastpq.Security.PlatformLink
