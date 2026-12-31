import FastpqDeployStrictOperand
import FastpqDeployValidatorReturn
import FastpqSignatureRoute

/-! Connect the deployed entry, the field operand and the two returns
to the same public key that authorized the transfer. The quantified
state at word 460 is an explicit interface to the intervening code. -/
namespace Fastpq.Security.DeployValidatorKey
open WideStack (Stack get)
open GuardSave (Bank CPU)
open StrictField (Fp)
open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
open DeployStrictOperand (Roots prepare)
open DeployValidatorFrames (Layout Cut frame enter)
open DeployValidatorReturn (finish Success)
open DeployPackSites (Mapped)
set_option maxHeartbeats 180000
set_option maxRecDepth 16384

/-- The caller supplies the compressed key above the frames or below
the entire scratch region. -/
structure Loaded (key : Bytes) (s : Stack) (sp : Nat) (r : Bank) : Prop where
  fits : (r 0).toNat+32 ≤ 2^64
  sep : (r 0).toNat+32 ≤ sp-736 ∨ sp+1216 ≤ (r 0).toNat
  keyAt : get s (r 0).toNat 32 = key

theorem kept {key : Bytes} {s : Stack} {sp : Nat} {r : Bank} {m : Stack}
    (h : Loaded key s sp r) (eq : ∀ i, i < sp-736 ∨ sp+1216 ≤ i → m i = s i) :
    get m (r 0).toNat 32 = key := by
  refine Eq.trans ?_ h.keyAt
  apply List.map_congr_left
  intro i hi
  have := List.mem_range.mp hi
  have := h.sep
  exact eq _ (by omega)

def Calls (key : Bytes) (s : Stack) (sp slide : Nat) (r : Bank) (roots : Roots) : Prop :=
  ∃ a x, enter s sp slide r = some a ∧ a.sp = sp ∧ a.pc = slide+DeployWords.strictEntry+32 ∧
    a.reg 0 = r 0 ∧ get a.mem (a.reg 0).toNat 32 = key ∧
    prepare slide roots key = some (some x) ∧
    (∃ t, Cut a t sp slide x) ∧
    ∀ t, Cut a t sp slide x →
      ∃ u, finish slide t = some u ∧ Success s sp r u ∧ get u.mem (r 0).toNat 32 = key

theorem accepted (key : Bytes) (s : Stack) (sp slide : Nat) (r : Bank) (roots : Roots)
    (l : Layout sp slide) (lit : Mapped slide s) (h : Loaded key s sp r)
    (ok : ∃ p, SignatureInput.decodePoint key = some p) : Calls key s sp slide r roots := by
  obtain ⟨x,got,yes⟩ := (DeployStrictOperand.accepted slide roots l.strict.code.1 key).mp ok
  refine ⟨frame s sp slide r,x,DeployValidatorFrames.entered ..,rfl,rfl,rfl,?_,got,
    ⟨_,DeployValidatorFrames.placed _ _ _ _⟩,?_⟩
  · exact kept (r := r) (sp := sp) (m := (frame s sp slide r).mem) h fun i hi =>
      DeployValidatorFrames.untouched s sp slide r i (by omega)
  · intro t c
    obtain ⟨u,ran,out⟩ := DeployValidatorReturn.success s sp slide r x t l lit c yes
    exact ⟨u,ran,out,kept h out.outside⟩

/-- A successful return on a supplied cut forces the same point decision,
using the diagnostic PC to rule out a false final test. -/
theorem point (key : Bytes) (s : Stack) (sp slide : Nat) (r : Bank) (roots : Roots)
    (l : Layout sp slide) (lit : Mapped slide s) (h : Loaded key s sp r) :
    Calls key s sp slide r roots ↔ ∃ p, SignatureInput.decodePoint key = some p := by
  refine ⟨?_,accepted key s sp slide r roots l lit h⟩
  rintro ⟨a,x,entered,_,_,_,_,got,⟨t,c⟩,all⟩
  rw [DeployValidatorFrames.entered,Option.some.injEq] at entered
  subst a
  obtain ⟨u,ran,_⟩ := all t c
  apply (DeployStrictOperand.accepted slide roots l.strict.code.1 key).mpr
  refine ⟨x,got,?_⟩
  cases b : DeployStrictOperand.test x with
  | true => rfl
  | false =>
    obtain ⟨_,_,_,_,no⟩ := DeployValidatorReturn.diagnostic s sp slide r x t l lit c b
    rw [no] at ran
    contradiction

def Verified (raw : Bytes) (d : Evidence) : Prop :=
  ∃ e, SignedWire.decode raw = some e ∧ d.tx.payloadBytes = e.payload ∧
    d.tx.signature = e.signature ∧ d.tx.witness = .ed25519 e.key ∧
    PaymentDigest.identity e.key = d.tx.payload.authority.toList ∧
    (∀ m b, SignatureRoute.verify m b e.key (SignatureRoute.message d) e.signature = true) ∧
    ∀ s sp slide r roots, Layout sp slide → Mapped slide s → Loaded e.key s sp r →
      Calls e.key s sp slide r roots

theorem verified {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) : Verified raw d := by
  obtain ⟨e,w,p,s,k,a,ok,_,q,got,_⟩ := h.signed
  exact ⟨e,w,p,s,k,a,by rw [← s];exact ok,fun m sp slide r roots l lit loaded =>
    (point e.key m sp slide r roots l lit loaded).mpr ⟨q,got⟩⟩

#print axioms kept
#print axioms accepted
#print axioms point
#print axioms verified
end Fastpq.Security.DeployValidatorKey
