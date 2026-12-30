import FastpqDeployRootImage

/-! Place the three opening literals before installing the root constants
and compressed key. All use a single byte stack. Their ABI addresses
allow the stack to lie between the one literal and the other literals. -/
namespace Fastpq.Security.DeployOpeningImage
open WideStack (Stack get put)
open GuardSave (Bank CPU)
open NoritoProof (Bytes)
open DeployWords (oneEntry zeroEntry curveEntry negativeEntry unitEntry differenceEntry correctionEntry)
open DeployValidatorInputs (address regs)
open DeployValidatorFrames (frame enter)
set_option maxHeartbeats 210000
set_option maxRecDepth 16384

structure Layout (sp slide : Nat) : Prop extends toSegment : DeployRootSegment.Layout sp slide where
  sepOne : slide+oneEntry+16 ≤ sp-736 ∨ sp+1216 ≤ slide+oneEntry

structure Image (slide : Nat) (m : Stack) : Prop extends toSegment : DeployRootSegment.Image slide m where
  one : get m (slide+oneEntry) 16 = DeployWords.one
  zero : get m (slide+zeroEntry) 40 = DeployWords.zero
  curve : get m (slide+curveEntry) 40 = DeployWords.curve

theorem order :
    oneEntry+16 ≤ negativeEntry ∧ negativeEntry+32 ≤ zeroEntry ∧ zeroEntry+40 ≤ unitEntry ∧
    unitEntry+40 ≤ curveEntry ∧ curveEntry+40 ≤ differenceEntry ∧ differenceEntry+40 ≤ correctionEntry :=
  by decide

variable {sp slide : Nat} {m t : Stack}

theorem Layout.sepZero (l : Layout sp slide) :
    slide+zeroEntry+40 ≤ sp-736 ∨ sp+1216 ≤ slide+zeroEntry := by
  have := order
  have := l.apart
  omega

theorem Layout.sepCurve (l : Layout sp slide) :
    slide+curveEntry+40 ≤ sp-736 ∨ sp+1216 ≤ slide+curveEntry := by
  have := order
  have := l.apart
  omega

theorem Layout.safeOne (l : Layout sp slide) : slide+oneEntry+16 ≤ 2^64 := by
  have := order
  have := l.safe
  omega

theorem Layout.safeZero (l : Layout sp slide) : slide+zeroEntry+40 ≤ 2^64 := by
  have := order
  have := l.safe
  omega

theorem Layout.safeCurve (l : Layout sp slide) : slide+curveEntry+40 ≤ 2^64 := by
  have := order
  have := l.safe
  omega

def literals (m : Stack) (slide : Nat) :=
  put (put (put m (slide+oneEntry) DeployWords.one)
    (slide+zeroEntry) DeployWords.zero) (slide+curveEntry) DeployWords.curve

def install (m : Stack) (sp slide : Nat) (key : Bytes) :=
  DeployRootImage.install (literals m slide) sp slide key

structure Loaded (key : Bytes) (m : Stack) (sp slide : Nat) (r : Bank) : Prop where
  keyAt : DeployValidatorKey.Loaded key m sp r
  unit : DeployPackSites.Mapped slide m
  img : Image slide m

theorem loaded (m : Stack) (sp slide : Nat) (r : Bank) (key : Bytes) (h : key.length = 32) :
    Loaded key (install m sp slide key) sp slide (regs r sp) := by
  obtain ⟨keyAt,unit,img⟩ := DeployRootImage.loaded (literals m slide) sp slide r key h
  have early : address sp+32 ≤ slide+oneEntry := by
    unfold address oneEntry
    split <;> omega
  have := order
  have unchanged (p n : Nat) (lo : oneEntry ≤ p)
      (a : p+n ≤ negativeEntry ∨ negativeEntry+32 ≤ p)
      (b : p+n ≤ unitEntry ∨ unitEntry+40 ≤ p) (hi : p+n ≤ differenceEntry) :
      get (install m sp slide key) (slide+p) n = get (literals m slide) (slide+p) n := by
    have u : DeployWords.unit.length = 40 := rfl
    have c : DeployWords.correction.length = 40 := rfl
    have d : DeployWords.difference.length = 40 := rfl
    have z : DeployWords.negative.length = 32 := rfl
    unfold install DeployRootImage.install DeployValidatorInputs.install DeployRootSegment.install
    rw [AffineFrame.apart _ _ _ _ _ (.inr (by omega)),AffineFrame.apart _ _ _ _ _ (by omega),
      AffineFrame.apart _ _ _ _ _ (.inl (by omega)),AffineFrame.apart _ _ _ _ _ (.inl (by omega)),
      AffineFrame.apart _ _ _ _ _ (by omega)]
  have z : DeployWords.zero.length = 40 := rfl
  have c : DeployWords.curve.length = 40 := rfl
  refine ⟨keyAt,unit,⟨img,?_,?_,?_⟩⟩
  · rw [unchanged oneEntry 16 (by omega) (by omega) (by omega) (by omega),literals,
      AffineFrame.apart _ _ _ _ _ (.inl (by omega)),AffineFrame.apart _ _ _ _ _ (.inl (by omega))]
    exact AffineFrame.read _ _ _ _ rfl
  · rw [unchanged zeroEntry 40 (by omega) (by omega) (by omega) (by omega),literals,
      AffineFrame.apart _ _ _ _ _ (.inl (by omega))]
    exact AffineFrame.read _ _ _ _ z
  · rw [unchanged curveEntry 40 (by omega) (by omega) (by omega) (by omega),literals]
    exact AffineFrame.read _ _ _ _ c

private theorem same (eq : ∀ i, i < sp-736 ∨ sp+1216 ≤ i → t i = m i)
    (p n : Nat) (sep : p+n ≤ sp-736 ∨ sp+1216 ≤ p) : get t p n = get m p n := by
  apply List.map_congr_left
  intro j hj
  have := List.mem_range.mp hj
  exact eq _ (by omega)

private theorem carry (img : Image slide m) (l : Layout sp slide) (root : DeployRootSegment.Image slide t)
    (eq : ∀ i, i < sp-736 ∨ sp+1216 ≤ i → t i = m i) : Image slide t :=
  ⟨root,(same eq _ 16 l.sepOne).trans img.one,(same eq _ 40 l.sepZero).trans img.zero,
    (same eq _ 40 l.sepCurve).trans img.curve⟩

theorem Image.shift (img : Image slide m) (l : Layout sp slide)
    (eq : ∀ i, i < sp-736 ∨ sp+1216 ≤ i → t i = m i) : Image slide t := by
  have := order
  have := l.apart
  exact carry img l ⟨⟨(same eq (slide+correctionEntry) 40 (by omega)).trans img.correction,
    (same eq (slide+negativeEntry) 32 (by omega)).trans img.negative⟩,
    (same eq (slide+differenceEntry) 40 (by omega)).trans img.difference⟩ eq

private theorem untouched {r : Bank} {a : CPU} (run : enter m sp slide r = some a) :
    ∀ i, i < sp-736 ∨ sp+1216 ≤ i → a.mem i = m i := by
  rw [DeployValidatorFrames.entered,Option.some.injEq] at run
  subst a
  intro i hi
  exact DeployValidatorFrames.untouched _ _ _ _ _ (by omega)

theorem entered {m r sp slide a} (l : Layout sp slide) (img : Image slide m)
    (run : enter m sp slide r = some a) : Image slide a.mem :=
  carry img l (DeployRootImage.entered l.toSegment img.toSegment run) (untouched run)

/-- The original compressed public key, the unit and all six literals
survive the two prologues. X0 still identifies the same key buffer. -/
theorem Loaded.entered {key r a} (h : Loaded key m sp slide r) (l : Layout sp slide)
    (run : enter m sp slide r = some a) : Loaded key a.mem sp slide a.reg := by
  have eq := untouched run
  have reg : a.reg 0 = r 0 := by
    rw [DeployValidatorFrames.entered,Option.some.injEq] at run
    subst a
    rfl
  refine ⟨?_,(same eq _ 40 l.sep).trans h.unit,DeployOpeningImage.entered l h.img run⟩
  constructor
  · rw [reg];exact h.keyAt.fits
  · rw [reg];exact h.keyAt.sep
  · rw [reg];exact DeployValidatorKey.kept h.keyAt eq

#print axioms order
#print axioms Layout.sepZero
#print axioms Layout.sepCurve
#print axioms Layout.safeOne
#print axioms Layout.safeZero
#print axioms Layout.safeCurve
#print axioms loaded
#print axioms Image.shift
#print axioms entered
#print axioms Loaded.entered
end Fastpq.Security.DeployOpeningImage
