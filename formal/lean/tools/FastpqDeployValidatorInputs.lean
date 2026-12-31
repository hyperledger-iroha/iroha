import FastpqDeployValidatorKey

/-! The key theorem's universal hypotheses have instances at every valid
stack and image slide. Constructing an input for a segment is independent
of proving that a particular caller reaches the segment. -/
namespace Fastpq.Security.DeployValidatorInputs
open GuardSave (Bank set)
open WideStack (Stack put)
open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
open DeployValidatorFrames (Layout)
open DeployPackSites (Mapped)
open DeployValidatorKey (Loaded Calls)
open DeployWords (unitEntry)
set_option maxHeartbeats 125000
set_option maxRecDepth 16384

/-- Pick one of two disjoint locations below the preferred text base.
The entire stack interval has length 1952, so it cannot meet both. -/
def address (sp : Nat) := if sp+1216 ≤ 0x20000 then 0x20000 else 0x10000

theorem separate (sp slide : Nat) :
    address sp+32 ≤ 2^64 ∧ address sp+32 ≤ slide+unitEntry ∧
    (address sp+32 ≤ sp-736 ∨ sp+1216 ≤ address sp) := by
  unfold address unitEntry
  split <;> omega

def install (s : Stack) (sp slide : Nat) (key : Bytes) :=
  put (put s (slide+unitEntry) DeployWords.unit) (address sp) key

def regs (r : Bank) (sp : Nat) := set r 0 (address sp).toUInt64

theorem loaded (s : Stack) (sp slide : Nat) (r : Bank) (key : Bytes) (h : key.length = 32) :
    Mapped slide (install s sp slide key) ∧
    Loaded key (install s sp slide key) sp (regs r sp) := by
  obtain ⟨fits,apart,outside⟩ := separate sp slide
  have ptr : (regs r sp 0).toNat = address sp := GuardPowerBytes.repr (by omega)
  constructor
  · unfold Mapped install
    rw [AffineFrame.apart _ _ _ _ _ (.inr (by rw [h];exact apart))]
    exact AffineFrame.read _ _ _ _ rfl
  · exact ⟨by rw [ptr];exact fits,by rw [ptr];exact outside,
      by rw [ptr];exact AffineFrame.read _ _ _ _ h⟩

def roots (s : Stack) (r : Bank) {sp slide : Nat} (l : Layout sp slide) :=
  DeployStrictOperand.place s (sp-224) r (by have := l.low;omega) (by have := l.room;omega)

theorem usable (s : Stack) (sp slide : Nat) (r : Bank) (key : Bytes)
    (h : key.length = 32) (l : Layout sp slide) :
    Calls key (install s sp slide key) sp slide (regs r sp) (roots s r l) ↔
      ∃ p, SignatureInput.decodePoint key = some p := by
  obtain ⟨a,b⟩ := loaded s sp slide r key h
  exact DeployValidatorKey.point _ _ _ _ _ _ l a b

theorem signed {raw : Bytes} {d : Evidence} (auth : SignatureRoute.Bound raw d)
    (s : Stack) (sp slide : Nat) (r : Bank) (l : Layout sp slide) :
    ∃ e, SignedWire.decode raw = some e ∧ d.tx.payloadBytes = e.payload ∧
      d.tx.signature = e.signature ∧ d.tx.witness = .ed25519 e.key ∧
      Calls e.key (install s sp slide e.key) sp slide (regs r sp) (roots s r l) := by
  obtain ⟨e,w,p,sig,k,_,_,_,q,got,_⟩ := auth.signed
  exact ⟨e,w,p,sig,k,(usable s sp slide r e.key (SignatureInput.strict got).1 l).mpr ⟨q,got⟩⟩

-- The smallest aligned stack origin and the last aligned frame below 2^64.
example : Layout 736 0 := by constructor <;> decide
example : Layout (2^64-1232) 0 := by constructor <;> decide
example : address 736 = 0x20000 := by decide
example : address (2^64-1232) = 0x10000 := by decide

#print axioms separate
#print axioms loaded
#print axioms usable
#print axioms signed
end Fastpq.Security.DeployValidatorInputs
