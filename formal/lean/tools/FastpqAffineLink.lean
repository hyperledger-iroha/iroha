import FastpqWideLink

/-! Graviola 0.4.5, release arm64 VerifyingKey::verify.
The two-word S copy follows the canonical scalar check. A second range
starts at the wide reduction exit, includes bignum_neg_p25519.rs and
ends just before the double-scalar kernel. Both are relocation-free in
this image. Each install fills only unclaimed bytes of the same file. -/

namespace Fastpq.Security.AffineLink
open IteratorMapping (Completion Process readX fetch)
open ScalarLink (Valid base span)
set_option maxRecDepth 16384
set_option maxHeartbeats 2400000

def saveSource := 0x5a10

def saveEntry := ScalarLink.entry + 208

def saved : List Nat := [0xad4303e1,0xad0003e1]

def source := 0x5c84

def entry := 0x100e94540

def object : List Nat := [
  0xad4987e0,0xad0107e0,0xad0313e4,0x910183e0,0xaa1403e1,0xa9400c22,
  0x92800247,0xaa030046,0xeb0200e2,0x92800007,0xfa0300e3,0xa9411424,
  0xaa0400c6,0xfa0400e4,0x92f00007,0xaa0500c6,0xda0500e5,0xeb1f00df,
  0x9a9f1042,0x9a9f1063,0x9a9f1084,0x9a9f10a5,0xa9000c02,0xa9011404,
  0xad4303e1,0xad1003e1,0xad410e82,0xad0983e1,0xad0a8fe2,0xad1113e2,
  0xad1093e4,0x3d8083e4,0x910083e1,0x910003e3,0x910803e0,0x9104c3e2]

def text : List Nat := [
  0xad4987e0,0xad0107e0,0xad0313e4,0x910183e0,0xaa1403e1,0xa9400c22,
  0x92800247,0xaa030046,0xeb0200e2,0x92800007,0xfa0300e3,0xa9411424,
  0xaa0400c6,0xfa0400e4,0x92f00007,0xaa0500c6,0xda0500e5,0xeb1f00df,
  0x9a9f1042,0x9a9f1063,0x9a9f1084,0x9a9f10a5,0xa9000c02,0xa9011404,
  0xad4303e1,0xad1003e1,0xad410e82,0xad0983e1,0xad0a8fe2,0xad1113e2,
  0xad1093e4,0x3d8083e4,0x910083e1,0x910003e3,0x910803e0,0x9104c3e2]

theorem adjacent :
    saveSource = ScalarLink.source + 4*ScalarLink.object.length ∧
    saveEntry = ScalarLink.entry + 4*ScalarLink.linked.length ∧
    source = WideLink.source + 4*WideLink.object.length ∧
    entry = WideLink.entry + 4*WideLink.text.length ∧
    source + 5*4 = 0x5c98 ∧ source + 24*4 = 0x5ce4 ∧ source + 36*4 = 0x5d14 := by decide

theorem unchanged : object = text ∧ text.length = 36 ∧ saved.length = 2 ∧
    (∀ w ∈ saved ++ text, w < 2^32) := by decide +kernel

def Captured (p : Nat) :=
  (saveEntry ≤ p ∧ p < saveEntry+8) ∨ (entry ≤ p ∧ p < entry+144)
  deriving Decidable

theorem disjoint {p : Nat} (ok : Captured p) :
    ¬ ScalarLink.Captured p ∧ ¬ WideLink.Captured p := by
  unfold Captured saveEntry entry ScalarLink.entry at ok
  unfold ScalarLink.Captured ScalarLink.entry ScalarLink.target WideLink.Captured WideLink.entry
  omega

def extract (ws : List Nat) (off : Nat) : UInt8 :=
  ((ws[off/4]?).getD 0 / 256^(off%4)).toUInt8

def fixed (p : Nat) : UInt8 :=
  if p < entry then extract saved (p-saveEntry) else extract text (p-entry)

def install (rest : Completion) : Completion := fun i =>
  if Captured (base+i) then fixed (base+i) else rest i

def load (rest : Completion) (prior : Process) (slide : Nat) : Process :=
  WideLink.load (install rest) prior slide

def Mapped (m : Process) (slide : Nat) : Prop :=
  WideLink.Mapped m slide ∧
    ∀ p, Captured p → m (slide+p) = some ⟨fixed p,5,some (p-base)⟩

variable {slide : Nat} {m : Process}

theorem wide (h : Mapped m slide) : WideLink.Mapped m slide := h.1

theorem mapped (rest : Completion) (prior : Process) (v : Valid slide) :
    Mapped (load rest prior slide) slide := by
  refine ⟨WideLink.mapped _ _ v,fun p cap => ?_⟩
  have aligned := v.1
  have bounds : base ≤ p ∧ p < base+span := by
    unfold Captured saveEntry entry ScalarLink.entry at cap
    unfold base span
    omega
  have idx : ((slide+p)/16384-(slide+base)/16384)*16384+(slide+p)%16384 = p-base := by
    unfold base at *; omega
  have pages : (slide+base)/16384 ≤ (slide+p)/16384 ∧
      (slide+p)/16384 < (slide+base)/16384 + span/16384 := by
    unfold base span at *; omega
  have size : p-base < span := by omega
  simp only [load,WideLink.load,ScalarLink.load,ScalarLink.layout,idx,pages,and_self,size,↓reduceIte,
    Nat.zero_add,ScalarLink.disk,WideLink.install,install,Nat.add_sub_of_le bounds.1,
    (disjoint cap).1,(disjoint cap).2,cap]

theorem preserved (h : Mapped m slide) {m' : Process}
    (writes : ∀ p c, m p = some c → IteratorMapping.writable c.perm = false → m' p = m p) :
    Mapped m' slide := by
  refine ⟨WideLink.preserved h.1 writes,fun p hp => ?_⟩
  rw [writes _ _ (h.2 p hp) (by simp [IteratorMapping.writable]),h.2 p hp]

theorem byte (h : Mapped m slide) (p : Nat) (ok : Captured p) :
    readX m (slide+p) = some (fixed p).toNat := by
  rw [readX,h.2 p ok]
  simp [IteratorMapping.executable]

def instruction (pc i : Nat) :=
  let p := pc + 4*i
  (fixed p).toNat + 256*((fixed (p+1)).toNat +
    256*((fixed (p+2)).toNat + 256*(fixed (p+3)).toNat))

private theorem slice (h : Mapped m slide) (v : Valid slide) (pc n : Nat)
    (start : pc%4 = 0) (stop : pc+4*n ≤ base+span)
    (inside : ∀ p, pc ≤ p → p < pc+4*n → Captured p) :
    (List.range n).mapM (fun i => fetch m (slide+pc+4*i)) =
      some ((List.range n).map (instruction pc)) := by
  have read (i : Nat) (idx : i < n) :
      fetch m (slide+pc+4*i) = some (instruction pc i) := by
    have aligned : (slide+pc+4*i)%4 = 0 ∧ slide+pc+4*i+4 ≤ 2^64 := by
      unfold ScalarLink.Valid at v; omega
    simp only [fetch,aligned,and_self,↓reduceIte]
    simp only [Nat.add_assoc]
    have rd (j : Nat) (k : j < 4) := byte h (pc+(4*i+j)) (inside _ (by omega) (by omega))
    rw [rd 1 (by decide),rd 2 (by decide),rd 3 (by decide),
      byte h (pc+4*i) (inside _ (by omega) (by omega))]
    rfl
  suffices ∀ ids : List Nat, (∀ i ∈ ids, i < n) →
      ids.mapM (fun i => fetch m (slide+pc+4*i)) = some (ids.map (instruction pc)) from
    this _ fun _ mem => List.mem_range.mp mem
  intro ids
  induction ids with
  | nil => exact fun _ => rfl
  | cons i ids ih =>
    intro bound
    rw [List.mapM_cons,read i (bound i (.head _)),ih (fun j hj => bound j (.tail _ hj))]
    rfl

theorem saveCode (h : Mapped m slide) (v : Valid slide) :
    (List.range 2).mapM (fun i => fetch m (slide+saveEntry+4*i)) = some saved := by
  rw [slice h v saveEntry 2 (by decide) (by decide) (fun _ l u => .inl ⟨l,u⟩)]
  rfl

theorem code (h : Mapped m slide) (v : Valid slide) :
    (List.range 36).mapM (fun i => fetch m (slide+entry+4*i)) = some text := by
  rw [slice h v entry 36 (by decide) (by decide) (fun _ l u => .inr ⟨l,u⟩)]
  rfl

private theorem join (pc n k : Nat) {xs ys : List Nat}
    (left : (List.range n).mapM (fun i => fetch m (pc+4*i)) = some xs)
    (right : (List.range k).mapM (fun i => fetch m (pc+4*n+4*i)) = some ys) :
    (List.range (n+k)).mapM (fun i => fetch m (pc+4*i)) = some (xs ++ ys) := by
  have next : ((fun i => fetch m (pc+4*i)) ∘ fun i => n+i) =
      fun i => fetch m (pc+4*n+4*i) := by
    funext i
    simp only [Function.comp_apply,Nat.mul_add,Nat.add_assoc]
  rw [List.range_add,List.mapM_append,List.mapM_map,next,left,right]
  rfl

/-- Fetch both contiguous ranges from one image. The gap between the
two ranges remains available to the surrounding verifier. -/
theorem together (h : Mapped m slide) (v : Valid slide) :
    (List.range 54).mapM (fun i => fetch m (slide+ScalarLink.entry+4*i)) =
      some (ScalarLink.linked ++ saved) ∧
    ScalarLink.readOrder m (slide+ScalarLink.target) = some ScalarLink.constantBytes ∧
    (List.range 125).mapM (fun i => fetch m (slide+WideLink.entry+4*i)) =
      some (WideLink.text ++ text) := by
  refine ⟨join _ 52 2 (ScalarLink.code h.1.1 v) ?_,ScalarLink.data h.1.1,
    join _ 89 36 (WideLink.code h.1 v) ?_⟩
  · rw [Nat.add_assoc slide ScalarLink.entry]
    exact saveCode h v
  · rw [Nat.add_assoc slide WideLink.entry]
    exact code h v

end Fastpq.Security.AffineLink
