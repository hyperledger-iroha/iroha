import Sumeragi.CompiledSignerKeysProgram
import Sumeragi.CompiledInstall

/-! On normal collection and cloning, the compiled selector preserves committee
order. The native committee bound (1024) ensures that all byte offsets and
u32-to-usize lookups are exact on supported targets. Public keys are projected
by their value identities. Quorum size is checked by certificate verification. -/
namespace Sumeragi.CompiledSignerKeys
open CertificateBitmap (Bytes)
open CommitInstall (Env)
open VotePool (QC)

theorem widthOK_eq (n : Nat) (bs : Bytes) : widthOK n bs = CertificateBitmap.wellFormed n bs := by
  by_cases len : bs.length = (n+7)/8 <;> cases last : bs.getLast? <;>
    by_cases lane : n % 8 = 0 <;> simp [widthOK, CertificateBitmap.wellFormed, *, beq_iff_eq]

theorem selectedBit_eq (b : UInt8) (i : Nat) : selectedBit b i = b.toNat.testBit i := by
  apply Bool.eq_iff_iff.mpr
  simp [selectedBit, Nat.and_one_is_mod, Nat.testBit_eq_decide_div_mod_eq, Nat.shiftRight_eq_div_pow]

theorem positions_eq (bs : Bytes) : positions bs = CertificateBitmap.ones bs := by
  have bit (b : UInt8) : selectedBit b = b.toNat.testBit := funext (selectedBit_eq b)
  simp only [positions, CertificateBitmap.ones, bit]
  rfl

/-- Valid width and padding enumerate the selected committee positions in
increasing order, without duplication or spare bits. -/
theorem positions_ordered {n bs} (bound : n ≤ 1024) (good : widthOK n bs = true) :
    positions bs = (List.range n).filter (CertificateBitmap.get bs) := by
  rw [positions_eq]
  exact CertificateBitmap.indices bound ((widthOK_eq n bs) ▸ good)

/-- No certificate index is read unless the slot is ready and the native
bitmap width and padding are valid. The model only needs the decoded signer
list to agree on that path. -/
theorem refinesWhenRead (window : Window) (env : Env) (qc : QC) (bs : Bytes)
    (height : env.committee qc.fields.height = readyAt window qc.fields.height)
    (bitmap : ∀ ks, readyAt window qc.fields.height = some ks →
      env.bitmapOk ks.length qc = CertificateBitmap.wellFormed ks.length bs)
    (signers : ∀ ks, readyAt window qc.fields.height = some ks →
      CertificateBitmap.wellFormed ks.length bs = true → qc.signers = CertificateBitmap.ones bs) :
    run window qc.fields.height bs = CommitInstall.signerKeys env qc := by
  cases atHeight : readyAt window qc.fields.height with
  | none => simp [run, CommitInstall.signerKeys, height, atHeight]
  | some ks =>
    cases wf : CertificateBitmap.wellFormed ks.length bs with
    | false =>
      simp [run, keysOf, CommitInstall.signerKeys, height, atHeight,
            widthOK_eq, bitmap ks atHeight, wf, guard]
      rfl
    | true =>
      simp [run, keysOf, CommitInstall.signerKeys, height, atHeight, signers ks atHeight wf,
            positions_eq, widthOK_eq, bitmap ks atHeight, wf, guard]

/-- For the raw QC representation, its signer list is exactly the native
bitmap's set-bit iterator. -/
theorem refines (window : Window) (env : Env) (qc : QC) (bs : Bytes)
    (height : env.committee qc.fields.height = readyAt window qc.fields.height)
    (signers : qc.signers = CertificateBitmap.ones bs)
    (bitmap : ∀ ks, readyAt window qc.fields.height = some ks →
      env.bitmapOk ks.length qc = CertificateBitmap.wellFormed ks.length bs) :
    run window qc.fields.height bs = CommitInstall.signerKeys env qc :=
  refinesWhenRead window env qc bs height bitmap (fun _ _ _ => signers)

/-- A missing body at installation requests the exact public keys recovered
from the certificate bitmap under the committee at the certified height. -/
theorem missingBodySources (window : Window) (env : Env) (s : CommitInstall.State)
    (qc : QC) (bs : Bytes) (missing : s.blocks qc.fields.value.blockHash = none)
    (height : env.committee qc.fields.height = readyAt window qc.fields.height)
    (signers : qc.signers = CertificateBitmap.ones bs)
    (bitmap : ∀ ks, readyAt window qc.fields.height = some ks →
      env.bitmapOk ks.length qc = CertificateBitmap.wellFormed ks.length bs) :
    (CompiledInstall.run env s qc).want =
      some ⟨qc.fields.value.blockHash, qc.fields.height, run window qc.fields.height bs⟩ := by
  rw [CompiledInstall.run_eq_install, CommitInstall.missingWant missing,
      refines window env qc bs height signers bitmap]

/-- A verified QC has exactly the verifier's ordered keys and quorum size. -/
theorem certified (c : Committee) (window : Window) (bound : c.members.length ≤ 1024)
    (d agg fields bs sig digest) (known : readyAt window fields.height = some c.members)
    (accepted : CertificateBitmap.verify c d agg fields bs sig = true) :
    run window fields.height bs = RouteCertificate.keys c (CertificateBitmap.packet c fields bs sig digest) ∧
    (run window fields.height bs).length = c.q := by
  have wf := (CertificateBitmap.verifiedCount bound accepted).1
  have lookup := CertificateBitmap.lookup_eq c bound fields bs sig digest
  simp only [wf, if_true] at lookup
  have same : keysOf c.members bs = CertificateBitmap.lookup c bs := by
    simp [keysOf, CertificateBitmap.lookup, positions_eq, widthOK_eq]
  simp [run, known, same, lookup]
  have quorum := (Bool.and_eq_true_iff.mp accepted).2
  simp [lookup] at quorum
  exact quorum.1

/-- Source selection alone can return a single key from a four-member committee. -/
example : run (fun _ => some (.ready [7,11,13,19])) 42 [0x04] = [13] := by decide +kernel

end Sumeragi.CompiledSignerKeys
