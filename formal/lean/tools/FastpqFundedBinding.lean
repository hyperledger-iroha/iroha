import FastpqFundedOrigin
import FastpqFundedDecimal
import FastpqScaleAssets
import FastpqPaymentExecution

/-! The signed request and the selected effect use the same position,
authority and purpose, including the amount at the tape's common scale.
The functions assigning authority and purpose digests belong to the
source context. The admission check remains an explicit premise. -/
namespace Fastpq.Security.FundedBinding
open FundedTape (Tape Limits Effect)
open FundedOrigin (Choice)
open IteratorExecution (Request)
open AuthenticatedExecution (Evidence)
set_option maxHeartbeats 2200000
set_option maxRecDepth 8192
set_option exponentiation.threshold 608

def small (e : Effect) :=
  let v := e.op.values
  decide (v.amount.magnitude < 2^511 ∧ v.before₀.magnitude < 2^511 ∧
    v.after₀.magnitude < 2^511 ∧ v.before₁.magnitude < 2^511 ∧ v.after₁.magnitude < 2^511)

/-- A fractional quantity has no trailing decimal zero. In particular
a zero quantity has scale zero. -/
def canonical (q : FundedTape.Quantity) := decide (q.scale.val = 0 ∨ q.magnitude % 10 ≠ 0)

/-- Exclude both raw encodings of the empty logical payload and require
the low bit of the last byte, as in AxtAssetIncarnationV1::try_from_bytes. -/
def live (i : SourceAdmission.Hash) :=
  decide (i[31].toNat % 2 = 1) &&
    ((i.toList.take 31 |>.any fun x => x != 0) || decide (i[31].toNat ≥ 2))

def valid (e : Effect) :=
  let v := e.op.values
  small e && live e.asset.token && canonical v.amount && canonical v.before₀ &&
    canonical v.after₀ && canonical v.before₁ && canonical v.after₁

theorem valid_iff (e : Effect) : valid e = true ↔
    let i := e.asset.token
    let v := e.op.values
    FundedDecimal.Small v ∧ (i[31].toNat % 2 = 1 ∧
      ((∃ a ∈ i.toList.take 31, a ≠ 0) ∨ i[31].toNat ≥ 2)) ∧
    ∀ q ∈ [v.amount,v.before₀,v.after₀,v.before₁,v.after₁],
      q.scale.val = 0 ∨ q.magnitude % 10 ≠ 0 := by
  simp only [valid,live,small,canonical,FundedDecimal.Small,Bool.and_eq_true,Bool.or_eq_true,
    decide_eq_true_eq,List.any_eq_true,bne_iff_ne,List.forall_mem_cons,List.not_mem_nil,
    false_implies,implies_true,and_true,and_assoc]

def choose (q : Request) (t : Tape) (lim : Limits) :=
  if t.all valid then FundedOrigin.select q t lim else none

structure Checked (q : Request) (t : Tape) (lim : Limits) (b : Choice) : Prop extends
    FundedOrigin.Verified q t lim b where
  inputs : ∀ e ∈ t, valid e = true
  digits : FundedDecimal.prepare t lim = some b.tape
  lookup : ∃ states, ScaleCursor.run ((ScaleAssets.arrange t).map Effect.item) = some states ∧
    ∀ e ∈ t, ∃ i, ScaleSearch.run ScaleAssets.compareName states (FundedKey.name e.asset) =
      some (.ok i) ∧ states[i]? = some (FundedKey.name e.asset,FundedTape.common t e.asset)

theorem checked {q t lim b} (pass : choose q t lim = some b) : Checked q t lim b := by
  unfold choose at pass
  split at pass
  · rename_i good
    have ready := FundedOrigin.verified pass
    refine ⟨ready,List.all_eq_true.mp good,?_,ScaleAssets.lookup t⟩
    have bound : ∀ e ∈ t, FundedDecimal.Bounded e := by
      intro e hit
      have h := ((valid_iff e).mp (List.all_eq_true.mp good e hit)).1
      unfold FundedDecimal.Bounded
      split <;> first | exact h | trivial
    rw [FundedDecimal.prepare_eq lim bound]
    exact ready.full
  · contradiction

def install (q : Request) (t : Tape) (lim : Limits) (b : Choice) :=
  FundedStatement.install q (b.census q t lim) b.input b.output

def Signed (q : Request) (t : Tape) (lim : Limits) (b : Choice) (d : Evidence) :=
  let actor := TransactionAuth.actorId d.tx.payload.authority
  PaymentInput.Authenticated (install q t lim b).ctx q.signedBytes d ∧
  b.effect.ordinal = d.ordinal ∧ d.ordinal.toNat = q.position ∧
  b.effect.authority = q.ctx.selection.authority actor ∧
  b.effect.purpose = q.ctx.selection.purpose actor b.input.left.project b.input.right.project
    b.entry.amount

theorem signed {σ : Type} {f : VerifierReport.Event → σ} {v p h raw i calls a u d s q t lim b}
    (prepared : Checked q t lim b)
    (payment : PaymentExecution.Bound v p h raw f i calls a u d s)
    (eq : i.request = install q t lim b) : Signed q t lim b d := by
  have auth : PaymentInput.Authenticated a.input.ctx i.request.signedBytes d :=
    payment.payment.authenticated.signed
  have ord : d.ordinal = a.input.ctx.ordinal := payment.verified.batch.bound.selection.evidence
  have pos := payment.ordinal
  rw [payment.verified.ctx,eq] at auth ord
  rw [eq] at pos
  have original := auth
  obtain ⟨_,_,_,_,_,_,_,_,_,actor,row⟩ := auth
  change q.ctx.selection.tape.effects[q.ctx.ordinal.toNat]? =
    some (EffectSelection.expected q.ctx.selection q.ctx.ordinal (install q t lim b).ctx.request) at row
  obtain ⟨_,m,_,matchRow,ordinal,authority,purpose,_⟩ :=
    prepared.aligned.2 _ _ prepared.effect
  rw [row] at matchRow
  cases matchRow
  exact ⟨original,ordinal.symm.trans ord.symm,pos,by rw [actor];exact authority.symm,
    by rw [actor];exact purpose.symm⟩

end Fastpq.Security.FundedBinding
