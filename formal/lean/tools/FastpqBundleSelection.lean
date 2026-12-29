import FastpqBundleCapture

/-! The execution-effect route takes its segment number from the enumerator.
Build the statement context with that number, independently of the ledger's
choice of leaf and effect. The typed batch and compact statement come from
preparation. The nested leaf uses SerializePayload, without a second header. -/
namespace Fastpq.Security.BundleSelection
open FieldRealization FixedAirInputs
open SourceAdmission (Leaf)
open NoritoProof (Bytes)
open BundleCall (Input invoke)
open EffectFrame (Batch select)
open Link.NativeLoading (placement)
open PaymentInput (Context)
open AuthenticatedExecution (Evidence)
open ManifestCodec (leaf leafSchema)
open StatementBinding (frame header)
set_option maxHeartbeats 1800000
set_option maxRecDepth 16384

def body (l : Leaf) := (leaf l).drop 40

theorem framed (l : Leaf) : frame leafSchema (body l) = leaf l := by
  have width (n v : Nat) : (DecoderRefinement.writeLE n v).length = n := by
    induction n generalizing v <;> simp [DecoderRefinement.writeLE, *]
  have inner (bs : Bytes) : (frame leafSchema bs).drop 40 = bs := by
    have len : (header leafSchema bs).length = 40 := by
      simp only [header,List.length_append,width]; rfl
    have drop := List.drop_left (l₁ := header leafSchema bs) (l₂ := bs)
    rw [len] at drop
    exact drop
  rw [body,leaf,inner]

theorem injective {l k : Leaf} (h : body l = body k) : l = k :=
  ManifestIdentity.leaf_injective ((framed l).symm.trans
    ((congrArg (frame leafSchema) h).trans (framed k)))

def canonical (c : Context) :=
  {c with selection := {c.selection with leafBytes := body}}

def batch (l : Leaf) (data : EffectFrame.Payload) (roots : List SourceAdmission.Hash) : Batch :=
  ⟨l.count,body l,data,roots⟩

/-- BoundSegmentContext takes the checked u32 conversion of the
usize register and is subject to VerifyLimits::default().max_batch_bytes. -/
def segment (b : Batch) (n : UInt64) : Option Bytes := do
  guard (n.toNat < 2^32)
  let bytes ← select b n.toNat.toUInt32
  guard (bytes.length ≤ 256*1024)
  return bytes

theorem segment_iff (b : Batch) (n : UInt64) (ctx : Bytes) :
    segment b n = some ctx ↔ n.toNat < 2^32 ∧
      select b n.toNat.toUInt32 = some ctx ∧ ctx.length ≤ 256*1024 := by
  simp only [segment,guard,bind,Option.bind_eq_some_iff,pure]
  split
  · simp_all
  · simp_all
    omega

/-- Use the ordinal passed to ExecutionEffectBatch::segment by the
file-backed effect caller. An exhausted iterator never supplies one. -/
def dispatch (slide : UInt64) (x : Input UInt64) (b : Batch) : Option Bytes := do
  let (args,_,_) ← invoke .effect slide x
  let .val i := args.ordinal | none
  segment b i

theorem ordinal (slide : UInt64) (hs : placement slide) (x : Input UInt64)
    (b : Batch) (ctx : Bytes) :
    dispatch slide x b = some ctx ↔ x.frame ≠ 0 ∧ segment b x.ordinal = some ctx := by
  by_cases h : x.frame = 0
  · rw [dispatch,BundleCall.exhausted _ _ _ h]
    simp [h]
  · rw [dispatch,BundleCall.invoke_entry _ _ hs _ h,and_iff_right h]; rfl

def context (x : Input UInt64) (b : Batch) :=
  if x.frame = 0 then none else segment b x.ordinal

theorem computed (slide : UInt64) (hs : placement slide) (x : Input UInt64) (b : Batch) :
    dispatch slide x b = context x b := by
  by_cases h : x.frame = 0
  · rw [dispatch,BundleCall.exhausted _ _ _ h]
    simp [context,h]
  · rw [dispatch,BundleCall.invoke_entry _ _ hs _ h]
    simp only [context,h,↓reduceIte]; rfl

def source (a : Implementation.Submission) (x : Input UInt64) (b : Batch) :=
  {a with source := {a.source with identity := EffectFrame.identity, caller := context x b}}

structure Bound (c : Context) (x : Input UInt64) (l : Leaf) (b : Batch) (d : Evidence) : Prop where
  live : x.frame ≠ 0
  sameLeaf : l = c.selection.leaf
  sameBatch : b = EffectSelection.batch (canonical c).selection
  number : x.ordinal.toNat = c.ordinal.toNat
  evidence : d.ordinal = c.ordinal
  range : x.ordinal.toNat < l.count.toNat
  row : c.selection.tape.effects[x.ordinal.toNat]? =
    some (EffectSelection.expected c.selection c.ordinal c.request)
  size : c.request.context.length ≤ 256*1024

variable (a : Implementation.Submission) (slide : UInt64) (x : Input UInt64)
  (c : Context) (signed : Bytes) (l : Leaf) (data : EffectFrame.Payload)
  (roots : List SourceAdmission.Hash)

theorem from_payment {s : StatementBinding.Source} {d : Evidence}
    (ok : PaymentInput.admit c signed s = some d) :
    s.caller = some c.request.context ∧ d.ordinal = c.ordinal ∧
    select (EffectSelection.batch c.selection) c.ordinal = some c.request.context ∧
    c.selection.tape.effects[c.ordinal.toNat]? =
      some (EffectSelection.expected c.selection c.ordinal c.request) := by
  obtain ⟨wire,gate⟩ := (PaymentInput.exact_gate ..).mp ok
  have g := (Bool.and_eq_true ..).mp gate.2.2.1.1.2
  have matchCtx := ((TransferAdmission.gate_iff ..).mp g.2).2.1.2.1
  have bound := (EffectSelection.binding_iff ..).mp ((Bool.and_eq_true ..).mp g.1).2
  obtain ⟨tx,_,next⟩ := Option.bind_eq_some_iff.mp wire
  obtain ⟨act,_,eq⟩ := Option.bind_eq_some_iff.mp next
  cases eq
  exact ⟨matchCtx,rfl,bound.2.2.2.2.2.1,bound.2.2.2.2.1⟩

theorem selected (hs : placement slide) {d : Evidence}
    (ok : PaymentInput.admit (ManifestEvidence.install (canonical c)) signed
      (source a x (batch l data roots)).source = some d) :
    Bound c x l (batch l data roots) d := by
  obtain ⟨got,ev,right,row⟩ := from_payment (ManifestEvidence.install (canonical c)) signed
    (s := (source a x (batch l data roots)).source) ok
  dsimp only [ManifestEvidence.install,canonical] at got ev right row
  have received : context x (batch l data roots) = some c.request.context := got
  rw [← computed slide hs] at received
  obtain ⟨live,step⟩ := (ordinal slide hs x (batch l data roots) c.request.context).mp received
  obtain ⟨small,left,limit⟩ := (segment_iff ..).mp step
  obtain ⟨same,num,inRange,_⟩ := EffectFrame.selected left right
  have eq := congrArg Batch.leaf same
  dsimp only [batch,EffectSelection.batch] at eq
  have sameLeaf := injective eq
  have number : x.ordinal.toNat = c.ordinal.toNat := by
    rw [← num,Nat.toUInt32,UInt32.toNat_ofNat',Nat.mod_eq_of_lt small]
  refine ⟨live,sameLeaf,same,number,ev,?_,?_,limit⟩
  · have inRange := UInt32.lt_iff_toNat_lt.mp inRange
    rw [Nat.toUInt32,UInt32.toNat_ofNat',Nat.mod_eq_of_lt small] at inRange
    exact inRange
  · rw [number]
    dsimp only [EffectSelection.expected] at row ⊢
    exact row

noncomputable section

variable {σ : Type} (v : Verifier.Profile Base Extension) (p : Bytes)
  (h : StatementVerifier.Program) (log : Oracle.Table)
  (raw : RustLib.Failure → Fin 13 → Nat) (f : VerifierReport.Event → σ)
  (m : ReturnBytes.Memory)

theorem witness (hs : placement slide) {d cols} (sheet : ConcreteAir.Sheet)
    (ok : BundleAdmission.admit v p h (source a x (batch l data roots)) log
      raw f .effect slide x m (canonical c) signed = some d)
    (w : LedgerRows.Witness v h.code sheet
      (source a x (batch l data roots)).source.fixed.statement cols) :
    Bound c x l (batch l data roots) d ∧
    ManifestEvidence.Bound (canonical c) signed d ∧
    BlockReader.Corresponds (canonical c).origin (canonical c).text signed d
      (canonical c).request v h.code sheet
      (source a x (batch l data roots)).source cols := by
  have check := ((BundleAdmission.exact_gate v p h (source a x (batch l data roots)) log
    raw f .effect slide x m
    (canonical c) signed hs d).mp ok).1
  exact ⟨selected a slide x c signed l data roots hs check,
    BundleAdmission.witness v p h (source a x (batch l data roots)) log raw f .effect
      slide x m (canonical c) signed hs sheet ok w⟩

end
end Fastpq.Security.BundleSelection
