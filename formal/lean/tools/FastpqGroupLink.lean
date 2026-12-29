import FastpqGroupReloc
import FastpqImportLink

/-! Complete VerifyingKey::verify in the existing executable mapping.
The group body immediately follows the affine setup. Its last branch
skips four local subroutines. The return blocks end at the first word of
the independent padding routine. The 96 generator limbs follow the
SHA-512 constants in the read-only section. -/
namespace Fastpq.Security.GroupLink
open IteratorMapping (Completion Process readX readR fetch)
open ScalarLink (Valid base span)
open GroupText
open ContextLink (words read64)
set_option maxRecDepth 16384
set_option maxHeartbeats 3200000

def finish := entry+5546*4

def Captured (p : Nat) :=
  (entry ≤ p ∧ p < finish+31*4) ∨ (table ≤ p ∧ p < table+768)
  deriving Decidable

theorem inside {p : Nat} (ok : Captured p) : base ≤ p ∧ p < base+span := by
  unfold Captured finish entry table at ok
  unfold base span
  omega

theorem disjoint {p : Nat} (ok : Captured p) :
    ¬ ScalarLink.Captured p ∧ ¬ WideLink.Captured p ∧ ¬ AffineLink.Captured p ∧
    ¬ ChallengeLink.Captured p ∧ ¬ ContextLink.Captured p ∧ ¬ ImportLink.Captured p := by
  unfold Captured finish entry table at ok
  unfold ScalarLink.Captured WideLink.Captured AffineLink.Captured AffineLink.saveEntry
    ChallengeLink.Captured ContextLink.Captured ImportLink.Captured ScalarLink.entry ScalarLink.target
    WideLink.entry AffineLink.entry ChallengeLink.entry ChallengeLink.iv
    ContextUpdate.entry ContextPad.entry CompressCode.entry CompressCode.table
    ContextStubs.zeroPC ContextStubs.copyPC ContextStubs.helper ImportLink.zeroEntry ImportLink.copyEntry
  omega

def fixed (p : Nat) : UInt8 :=
  if p < finish then AffineLink.extract text (p-entry)
  else if p < table then AffineLink.extract exitCode (p-finish)
  else ((constants[(p-table)/8]?).getD 0 / 256^((p-table)%8)).toUInt8

def install (rest : Completion) : Completion := fun i =>
  if Captured (base+i) then fixed (base+i) else rest i

def load (rest : Completion) (prior : Process) (slide : Nat) : Process :=
  ImportLink.load (install rest) prior slide

def Mapped (m : Process) (slide : Nat) : Prop :=
  ImportLink.Mapped m slide ∧
    ∀ p, Captured p → m (slide+p) = some ⟨fixed p,5,some (p-base)⟩

variable {slide : Nat} {m : Process}

theorem mapped (rest : Completion) (prior : Process) (v : Valid slide) :
    Mapped (load rest prior slide) slide := by
  refine ⟨ImportLink.mapped _ _ v,fun p cap => ?_⟩
  have aligned := v.1
  have bounds := inside cap
  have idx : ((slide+p)/16384-(slide+base)/16384)*16384+(slide+p)%16384 = p-base := by
    unfold base at *; omega
  have pages : (slide+base)/16384 ≤ (slide+p)/16384 ∧
      (slide+p)/16384 < (slide+base)/16384 + span/16384 := by
    unfold base span at *; omega
  have size : p-base < span := by omega
  obtain ⟨hs,hw,ha,hc,hk,hi⟩ := disjoint cap
  simp only [load,ImportLink.load,ContextLink.load,ChallengeLink.load,AffineLink.load,WideLink.load,
    ScalarLink.load,ScalarLink.layout,idx,pages,and_self,size,↓reduceIte,Nat.zero_add,
    ScalarLink.disk,WideLink.install,AffineLink.install,ChallengeLink.install,ContextLink.install,
    ImportLink.install,install,Nat.add_sub_of_le bounds.1,hs,hw,ha,hc,hk,hi,cap]

theorem preserved (h : Mapped m slide) {m' : Process}
    (writes : ∀ p c, m p = some c → IteratorMapping.writable c.perm = false → m' p = m p) :
    Mapped m' slide := by
  refine ⟨ImportLink.preserved h.1 writes,fun p hp => ?_⟩
  rw [writes _ _ (h.2 p hp) (by simp [IteratorMapping.writable]),h.2 p hp]

theorem boundImports (rest : Completion) (h : Mapped m slide) (t : ImportLink.Targets) :
    Mapped (ImportLink.overlay rest m slide t) slide :=
  ⟨ImportLink.uninterrupted rest h.1 t,
    fun p hp => (ImportLink.text rest m slide t (inside hp)).trans (h.2 p hp)⟩

theorem byte (h : Mapped m slide) (p : Nat) (ok : Captured p) :
    readX m (slide+p) = some (fixed p).toNat ∧ readR m (slide+p) = some (fixed p).toNat := by
  rw [readX,readR,h.2 p ok]
  simp [IteratorMapping.readable,IteratorMapping.executable]

private theorem scan {f : Nat → Option Nat} {g : Nat → Nat} (ids : List Nat)
    (same : ∀ i ∈ ids, f i = some (g i)) : ids.mapM f = some (ids.map g) := by
  induction ids with
  | nil => rfl
  | cons i ids ih =>
    rw [List.mapM_cons,same i (.head _),ih (fun j hj => same j (.tail _ hj))]
    rfl

private theorem packed (ws : List Nat) (i : Nat) (hi : i < ws.length)
    (width : ∀ w ∈ ws, w < 2^32) :
    let b := fun j => (AffineLink.extract ws (4*i+j)).toNat
    b 0 + 256*(b 1+256*(b 2+256*b 3)) = ws[i] := by
  have hw := width _ (List.getElem_mem hi)
  have atByte (j : Nat) (small : j < 4) :
      (AffineLink.extract ws (4*i+j)).toNat = (ws[i]/256^j)%256 := by
    rw [AffineLink.extract,show (4*i+j)/4=i by omega,show (4*i+j)%4=j by omega,
      List.getElem?_eq_getElem hi]
    rfl
  dsimp only
  rw [atByte 0 (by decide), atByte 1 (by decide), atByte 2 (by decide), atByte 3 (by decide)]
  omega

private theorem slice (h : Mapped m slide) (v : Valid slide) (pc : Nat) (ws : List Nat)
    (start : pc%4 = 0) (stop : pc+4*ws.length ≤ base+span)
    (width : ∀ w ∈ ws, w < 2^32)
    (same : ∀ j, j < 4*ws.length → Captured (pc+j) ∧ fixed (pc+j) = AffineLink.extract ws j) :
    words m (slide+pc) ws.length = some ws := by
  have ext : (List.range ws.length).map (fun i => ws[i]?.getD 0) = ws := by
    apply List.ext_getElem
    · simp
    · intro i _ hi
      simp [List.getElem?_eq_getElem hi]
  refine (scan (f := fun i => fetch m (slide+pc+4*i)) _ ?_).trans (congrArg some ext)
  intro i hi
  have idx := List.mem_range.mp hi
  have aligned : (slide+pc+4*i)%4 = 0 ∧ slide+pc+4*i+4 ≤ 2^64 := by
    unfold ScalarLink.Valid at v; omega
  have rd (j : Nat) (k : j < 4) :
      readX m (slide+pc+4*i+j) = some (AffineLink.extract ws (4*i+j)).toNat := by
    obtain ⟨hit,val⟩ := same (4*i+j) (by omega)
    rw [Nat.add_assoc slide pc, Nat.add_assoc slide, Nat.add_assoc pc, (byte h _ hit).1,val]
  have z := rd 0 (by decide)
  rw [Nat.add_zero] at z
  simp only [fetch,aligned,and_self,↓reduceIte,z,rd 1 (by decide),rd 2 (by decide),
    rd 3 (by decide),List.getElem?_eq_getElem idx]
  exact congrArg some (packed ws i idx width)

theorem group (h : Mapped m slide) (v : Valid slide) :
    words m (slide+entry) 5546 = some text := by
  have len := GroupReloc.sizes.1
  rw [← len]
  refine slice h v entry text (by decide) (by rw [len]; decide) GroupReloc.widths.1 ?_
  intro j hj
  have cut : entry+j < finish := by unfold finish; omega
  exact ⟨Or.inl (by omega),by simp only [fixed,cut,↓reduceIte,Nat.add_sub_cancel_left]⟩

theorem returned (h : Mapped m slide) (v : Valid slide) :
    words m (slide+finish) 31 = some exitCode := by
  have len := GroupReloc.sizes.2.1
  rw [← len]
  refine slice h v finish exitCode (by decide) (by rw [len]; decide) GroupReloc.widths.2.1 ?_
  intro j hj
  have cut : finish+j < table := by unfold finish entry table; omega
  exact ⟨Or.inl (by unfold finish; omega),
    by simp only [fixed,show ¬ finish+j < finish by omega,cut,↓reduceIte,Nat.add_sub_cancel_left]⟩

def limbs (m : Process) (p : Nat) := (List.range 96).mapM fun i => read64 m (p+8*i)

def constant (i : Nat) :=
  DecoderRefinement.little ((List.range 8).map fun j => fixed (table+8*i+j))

theorem generator (h : Mapped m slide) : limbs m (slide+table) = some constants := by
  have same : (List.range 96).map constant = constants := by rfl
  rw [limbs,← same]
  apply scan
  intro i hi
  have idx := List.mem_range.mp hi
  have bs : (List.range 8).mapM (fun j => readR m (slide+table+8*i+j)) =
      some ((List.range 8).map (fun j => (fixed (table+8*i+j)).toNat)) := by
    apply scan
    intro j hj
    have small := List.mem_range.mp hj
    rw [Nat.add_assoc slide,Nat.add_assoc slide]
    exact (byte h _ (.inr (by omega))).2
  rw [read64,bs]
  simp [constant,List.map_map,Function.comp_def]

def body := ScalarLink.linked ++ AffineLink.saved ++ ChallengeLink.text ++
    WideLink.text ++ AffineLink.text ++ text ++ exitCode

private theorem join (pc n k : Nat) {xs ys : List Nat}
    (left : words m pc n = some xs) (right : words m (pc+4*n) k = some ys) :
    words m pc (n+k) = some (xs ++ ys) := by
  have next : ((fun i => fetch m (pc+4*i)) ∘ fun i => n+i) =
      fun i => fetch m (pc+4*n+4*i) := by
    funext i
    simp only [Function.comp_apply,Nat.mul_add,Nat.add_assoc]
  unfold words at *
  rw [List.range_add,List.mapM_append,List.mapM_map,next,left,right]
  rfl

theorem complete (h : Mapped m slide) (v : Valid slide) :
    words m (slide+ScalarLink.entry) 5822 = some body := by
  refine join _ (245+5546) 31 (join _ 245 5546 (ChallengeLink.together h.1.1.1 v) ?_) ?_
  · rw [Nat.add_assoc]; exact group h v
  · rw [Nat.add_assoc]; exact returned h v

end Fastpq.Security.GroupLink
