import Sumeragi.NativeApply

/-! Agreement of published executions, including a successful retry on the
pending archive path. Calls on each retained owner are serialized. The two
owners may have different request histories, failures, views and signer sets. -/
namespace Sumeragi.ExecutorPublication

/-- The pending path checks the original decision and the shared event frame.
Entry to that phase already checked the execution against the original block and result. -/
private def PendingBound (o : Owner) (p : Phase) : Prop :=
  p = .pending → liveMatches o o.original = true

private theorem preserve (o : Owner) (p : Phase) (i : Inputs) (d : Decision)
    (bound : PendingBound o p) : PendingBound o (commit o p i d).phase := by
  intro pending
  cases p with
  | pending => exact bound rfl
  | prepared already =>
    cases matched : liveMatches o d with
    | false => simp [commit,matched] at pending <;> cases pending
    | true =>
      have same := matched
      simp [liveMatches] at same
      rw [same.2]
      exact matched
  | published =>
    cases matched : liveMatches o d <;> simp [commit,matched] at pending <;> cases pending
  | recovery | unprepared => cases pending

def afterCalls (o : Owner) (calls : List (Inputs × Decision)) : Phase :=
  calls.foldl (fun p call => (commit o p call.1 call.2).phase) (.prepared false)

private theorem pendingBound (o : Owner) (calls : List (Inputs × Decision)) :
    PendingBound o (afterCalls o calls) := by
  suffices ∀ p, PendingBound o p →
      PendingBound o (calls.foldl (fun p call => (commit o p call.1 call.2).phase) p) from
    this (.prepared false) (by intro impossible; cases impossible)
  induction calls with
  | nil => exact fun _ h => h
  | cons call rest ih => exact fun p h => ih _ (preserve o p call.1 call.2 h)

/-- Every successful reply identifies the exact original decision and the
live execution digests, including repeats and completion from pending. -/
theorem publishedMatches (o : Owner) (calls : List (Inputs × Decision)) (i : Inputs)
    (served : Bool) (body : KuraAppend.Body) (qc : VotePool.QC) (cfg : Nat)
    (success : publish o (afterCalls o calls) i served body qc = .ok cfg) :
    o.original = decision body qc ∧ o.blockHash = qc.fields.value.blockHash ∧
    o.result = qc.fields.value.result ∧ o.config = cfg := by
  unfold publish at success
  split at success
  · contradiction
  obtain ⟨original,config,accepted⟩ := (commit_iff ..).mp success
  have matched : liveMatches o (decision body qc) = true := by
    cases phase : afterCalls o calls <;> rw [phase] at accepted
    case pending => rw [← original]; exact pendingBound o calls phase
    case prepared => exact accepted.1
    case published => exact accepted
    all_goals contradiction
  simp [liveMatches,decision] at matched
  exact ⟨original,matched.1.1,matched.1.2,config⟩

variable {c : Committee} {h : History c} {d : VotePoolAgreement.Domain}

/-- Agreement needs no progress premise. Each worker may have encountered
arbitrary earlier requests on its original execution. The two CommitQCs
were formed in one authenticated domain under the honest signing rules. -/
theorem publicationAgreement (rules : HonestMemberRules h)
    (a b : VoteOrigin.Formation h d)
    (left : a.qc.fields.kind = .commit) (right : b.qc.fields.kind = .commit)
    {x y xs ys i j servedX servedY bodyX bodyY cfgX cfgY}
    (px : publish x (afterCalls x xs) i servedX bodyX a.qc = .ok cfgX)
    (py : publish y (afterCalls y ys) j servedY bodyY b.qc = .ok cfgY) :
    x.blockHash = y.blockHash ∧ x.result = y.result := by
  obtain ⟨_,bx,rx,_⟩ := publishedMatches _ _ _ _ _ _ _ px
  obtain ⟨_,by',ry,_⟩ := publishedMatches _ _ _ _ _ _ _ py
  rw [bx,rx,by',ry,VoteOrigin.commitAgreement rules a b left right]
  exact ⟨rfl,rfl⟩

/-- Specialization to the first publication in the forward driver proof. -/
theorem forwardAgreement (rules : HonestMemberRules h)
    {a b : VoteOrigin.Formation h d} {sa : CertifiedApply.Site a} {sb : CertifiedApply.Site b}
    (u : CertifiedApply.Available sa) (v : CertifiedApply.Available sb)
    {x y : NativeApply.Session}
    (px : NativeApply.Replies x (CertifiedApply.head u.item))
    (py : NativeApply.Replies y (CertifiedApply.head v.item)) :
    x.live.blockHash = y.live.blockHash ∧ x.live.result = y.live.result :=
  publicationAgreement rules a b sa.kind sb.kind
    (x := x.owner a.qc) (y := y.owner b.qc) (xs := []) (ys := [])
    (i := x.publication) (j := y.publication) (servedX := true) (servedY := true)
    (bodyX := x.bodyOf u.body.bodyId) (bodyY := y.bodyOf v.body.bodyId)
    (cfgX := x.config) (cfgY := y.config) px.published py.published

end Sumeragi.ExecutorPublication
