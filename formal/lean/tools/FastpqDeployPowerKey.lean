import FastpqDeployPower
import FastpqGuardPowerMember
import FastpqSignatureRoute

/-! Substitute the two deployed call segments in the strict key predicate.
A placement chooses the incoming bytes and registers for each operand.
The theorem is independent of all private scratch. Establishing the actual
placements along a whole validator invocation is a separate obligation. -/
namespace Fastpq.Security.DeployPowerKey
open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
open StrictField (Fp)
open GuardPowerCaller (Site frame output)
open GuardPowerCopy (source Ready)
open DeployWords (productEntry)
set_option maxHeartbeats 160000
set_option maxRecDepth 16384

structure Input (k : Site) (x : Fp) where
  mem : WideStack.Stack
  sp : Nat
  reg : GuardSave.Bank
  low : 512 ≤ sp
  room : sp+frame k < 2^64
  ready : Ready k sp reg
  operand : GuardPre.read mem (source k sp reg) = some x

abbrev Placement := (k : Site) → (x : Fp) → Input k x

/-- Construct placements even at the lower limit for SP. Neither the
registers outside the calling convention nor the other bytes are fixed. -/
def place (s : WideStack.Stack) (r : GuardSave.Bank) (sp : Nat)
    (low : 512 ≤ sp) (room : sp+816 < 2^64) : Placement := fun k x =>
  let b := GuardSave.set (GuardSave.set (GuardSave.set r 1 (sp+224).toUInt64)
    20 (sp+288).toUInt64) 29 (sp+800).toUInt64
  { mem := GuardPre.write s (source k sp b) x
    sp := sp
    reg := b
    low := low
    room := by cases k <;> simp only [frame] <;> omega
    ready := by
      cases k with
      | strict => exact ⟨rfl,rfl⟩
      | root =>
        have arg : (b 1).toNat = sp+224 := GuardPowerBytes.repr (by omega)
        simp only [Ready,arg]
        omega
    operand := GuardPre.stored .. }

def power (slide : Nat) (f : Placement) (k : Site) (x : Fp) : Option Fp := do
  let a := f k x
  let t ← DeployPower.run k a.mem a.sp slide a.reg
  GuardPre.read t.mem (a.sp+output k)

def check (slide : Nat) (f : Placement) (key : Bytes) :=
  GuardPowerMember.run (power slide f .root) (power slide f .strict) key

theorem result (slide : Nat) (f : Placement) (valid : slide+productEntry+520 < 2^64)
    (k : Site) (x : Fp) : power slide f k x = some (GuardPower.run x) := by
  let a := f k x
  obtain ⟨t,h,out⟩ := DeployPower.resumed k a.mem a.sp slide a.reg x
    a.low a.room valid a.ready a.operand
  apply Option.bind_eq_some_iff.mpr
  exact ⟨t,h,by rw [GuardPre.read,out.bytes,GuardPre.roundtrip,GuardPower.correct]⟩

theorem exact_check (slide : Nat) (f : Placement) (valid : slide+productEntry+520 < 2^64)
    (key : Bytes) : check slide f key = some (GuardDecision.strict key) :=
  GuardPowerMember.correct (result slide f valid .root) (result slide f valid .strict) key

theorem point (slide : Nat) (f : Placement) (valid : slide+productEntry+520 < 2^64)
    (key : Bytes) : check slide f key = some true ↔ ∃ p, SignatureInput.decodePoint key = some p := by
  rw [exact_check slide f valid,Option.some.injEq,GuardDecision.point]

def Verified (raw : Bytes) (d : Evidence) : Prop :=
  ∃ e, SignedWire.decode raw = some e ∧ d.tx.payloadBytes = e.payload ∧
    d.tx.signature = e.signature ∧ d.tx.witness = .ed25519 e.key ∧
    PaymentDigest.identity e.key = d.tx.payload.authority.toList ∧
    (∀ m b, SignatureRoute.verify m b e.key (SignatureRoute.message d) e.signature = true) ∧
    ∀ slide, slide+productEntry+520 < 2^64 → ∀ f, check slide f e.key = some true

theorem verified {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) : Verified raw d := by
  obtain ⟨e,w,p,s,k,a,ok,_,q,got,_⟩ := h.signed
  exact ⟨e,w,p,s,k,a,by rw [← s];exact ok,
    fun slide valid f => (point slide f valid _).mpr ⟨q,got⟩⟩

#print axioms result
#print axioms exact_check
#print axioms point
#print axioms verified
end Fastpq.Security.DeployPowerKey
