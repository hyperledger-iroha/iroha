import FastpqBundleAdmission

/-! Converse of the slice and policy reconstruction. In the caller's
separated memory layout, a successful read certifies all original bytes.
No proof slice, decoded segment or initialization certificate is supplied
to the admission procedure. -/
namespace Fastpq.Security.BundleCapture
open BundleVerify (interpret limits Supplied enter receive)
open ReturnBytes (Has load Memory)
open DecoderRefinement (words bytesOf)
open BundleCall (Input path moves)
open Link.NativeLoading (placement)
open NoritoProof (Bytes)
open Native.Abi (Relation)
set_option maxHeartbeats 1200000
set_option maxRecDepth 8192

theorem loaded {m : Memory} {p n bs} (ok : load m p n = some bs) :
    bs.length = n ∧ Has m p bs := by
  have len : bs.length = n := by
    induction n generalizing p bs with
    | zero => cases ok; rfl
    | succ n ih =>
      simp only [load,bind,Option.bind_eq_some_iff] at ok
      obtain ⟨_,_,tail⟩ := ok
      obtain ⟨xs,read,eq⟩ := tail
      cases eq
      rw [List.length_cons,ih read]
  exact ⟨len,(ReturnBytes.load_has ..).mp (by rw [len];exact ok)⟩

theorem fits {n : Nat} {ws : List Nat} (h : ws ∈ Sampling.rawTapes n) :
    ∀ x ∈ ws, x < 2^64 := by
  induction n generalizing ws with
  | zero =>
    simp [Sampling.rawTapes,Sampling.tapes] at h
    subst ws
    exact fun _ m => nomatch m
  | succ n ih =>
    obtain ⟨x,hx,rest⟩ := List.mem_flatMap.mp h
    obtain ⟨xs,tail,rfl⟩ := List.mem_map.mp rest
    intro a ha
    rcases List.mem_cons.mp ha with rfl | member
    · exact List.mem_range.mp hx
    · exact ih tail a member

theorem original {a : UInt64} {bs : Bytes} {s} (size : bs.length = 72)
    (ok : interpret a bs = some s) :
    a.toNat = s.allocation ∧ bytesOf (limits s) = bs ∧ ∀ x ∈ limits s, x < 2^64 := by
  obtain ⟨range,bytes⟩ := DecoderRefinement.from_bytes (n := 9) size
  have shape : words bs = limits s ∧ a.toNat = s.allocation := by
    unfold interpret at ok
    split at ok
    · cases ok; exact ⟨by assumption,rfl⟩
    · cases ok
  rw [shape.1] at range bytes
  exact ⟨shape.2,bytes,fits range⟩

theorem captured (r : Relation) (slide : UInt64) (hs : placement slide)
    {x : Input UInt64} (above : 0x12008 ≤ x.bytes.toNat) {m bs l}
    (ok : enter r slide x m = some (bs,l)) : Supplied x m bs l := by
  have live : x.frame ≠ 0 := by
    intro dead
    rw [BundleVerify.exhausted r slide x m dead] at ok
    cases ok
  simp only [enter,BundleCall.invoke_entry r slide hs x live,bind,Option.bind_some] at ok
  have reads : (do
      let bytes ← load (DecodeMoves.execute (moves r) m) x.bytes.toNat x.length.toNat
      let records ← load (DecodeMoves.execute (moves r) m) (path r).limits 72
      let seg ← interpret x.verifier records
      return (bytes,seg)) = some (bs,l) := by cases r <;> exact ok
  rw [BundleVerify.slice _ _ _ _ above,
    DecodeMoves.load_eq _ _ _ _ _ (BundleCall.limits r m)] at reads
  obtain ⟨payload,slice,rem⟩ := Option.bind_eq_some_iff.mp reads
  obtain ⟨data,table,rem⟩ := Option.bind_eq_some_iff.mp rem
  obtain ⟨seg,decode,res⟩ := Option.bind_eq_some_iff.mp rem
  have final : (payload,seg) = (bs,l) := Option.some.inj res
  obtain ⟨rfl,rfl⟩ := Prod.mk.inj final
  obtain ⟨len,init⟩ := loaded slice
  obtain ⟨width,stored⟩ := loaded table
  obtain ⟨allocation,bytes,bound⟩ := original width decode
  rw [← bytes] at stored
  exact ⟨live,above,len.symm,init,stored,allocation,bound⟩

theorem read_iff (r : Relation) (slide : UInt64) (hs : placement slide)
    {x : Input UInt64} (above : 0x12008 ≤ x.bytes.toNat) (m bs l) :
    enter r slide x m = some (bs,l) ↔ Supplied x m bs l :=
  ⟨captured r slide hs above,BundleVerify.read r slide hs⟩

theorem unique (r : Relation) (slide : UInt64) (hs : placement slide)
    {x m bs l raw k} (left : Supplied x m bs l) (right : Supplied x m raw k) :
    bs = raw ∧ l = k := by
  exact Prod.mk.inj (Option.some.inj ((BundleVerify.read r slide hs left).symm.trans
    (BundleVerify.read r slide hs right)))

open FieldRealization FixedAirInputs
noncomputable section
variable {σ : Type} (v : Verifier.Profile Base Extension) (p : Bytes)
  (h : StatementVerifier.Program) (a : Implementation.Submission) (log : Oracle.Table)
  (raw : RustLib.Failure → Fin 13 → Nat) (f : VerifierReport.Event → σ)
  (r : Relation) (slide : UInt64) (x : Input UInt64) (m : Memory)
  (c : PaymentInput.Context) (signed : Bytes)

theorem source (hs : placement slide) (above : 0x12008 ≤ x.bytes.toNat)
    (d : AuthenticatedExecution.Evidence) :
    BundleAdmission.admit v p h a log raw f r slide x m c signed = some d ↔
      PaymentInput.admit (ManifestEvidence.install c) signed a.source = some d ∧
      ∃ bs l receipt, Supplied x m bs l ∧
        Implementation.decision v p h (BundleAdmission.submission a bs l) log = some receipt := by
  rw [BundleAdmission.exact_gate v p h a log raw f r slide x m c signed hs]
  simp only [read_iff r slide hs above]

end
end Fastpq.Security.BundleCapture
