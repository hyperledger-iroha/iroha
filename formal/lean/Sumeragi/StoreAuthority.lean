import Sumeragi.CertifiedApply
import Sumeragi.ExecutorPrepare

/-! Authentication at Kura for a locally formed certificate. The historical
schedule, exact source identity, raw bitmap representation and cryptographic
verification are native observations. Formation supplies the ordered signer
indices and their exact count for the same committee. -/
namespace Sumeragi.StoreAuthority

open KuraAppend

variable {c : Committee} {h : History c} {d : VotePoolAgreement.Domain}

private theorem ordered (votes : List VotePool.Vote) :
    ((VotePool.sorted votes).map VotePool.Vote.signer).Pairwise (· ≤ ·) := by
  let cmp (a b : VotePool.Vote) := decide (a.signer ≤ b.signer)
  have sorted : (VotePool.sorted votes).Pairwise (fun a b => cmp a b = true) := by
    unfold VotePool.sorted
    split
    · assumption
    · apply List.pairwise_mergeSort (le := cmp)
      · intro a b c
        simp [cmp]
        omega
      · intro a b
        simp [cmp]
        omega
  simpa [List.pairwise_map, cmp] using sorted

/-- Reading the bitmap from index zero upwards returns precisely this list.
The permutation uses distinct, in-range indices. Its order is then unique. -/
private theorem enumerate (n : Nat) (xs : List Nat) (unique : xs.Nodup)
    (bounds : ∀ i ∈ xs, i < n) (order : xs.Pairwise (· ≤ ·)) :
    xs = (List.range n).filter xs.contains := by
  apply List.Perm.eq_of_pairwise (fun _ _ _ _ => Nat.le_antisymm) order
    (List.pairwise_le_range.filter xs.contains)
  apply List.perm_iff_count.mpr
  intro i
  have filtered : ((List.range n).filter xs.contains).Nodup :=
    List.nodup_range.filter xs.contains
  rw [unique.count, filtered.count]
  by_cases member : i ∈ xs
  · simp [member, bounds i member]
  · simp [member]

theorem signers (f : VoteAuthentication.Formation h d) :
    f.qc.signers = (List.range c.members.length).filter f.qc.signers.contains ∧
    f.qc.signers.length = VotePool.quorum c.members.length := by
  have yes : (ReceivedQuorum.step (f.nodes f.dest).core f.agg f.raiseStage f.pool f.sender f.vote).2 =
      some f.qc := by
    simpa only [VoteExchange.certificateAt, f.path.serviced, Option.bind_some, VoteIngress.Envelope]
      using f.formed
  obtain ⟨_,_,_,_,_,_,exactQC⟩ := ReceivedQuorum.formed
    (by simpa only [f.members] using f.held) (by simpa only [f.members] using f.reentry) yes
  rw [f.members] at exactQC
  obtain ⟨count,unique,indices,_,covered⟩ := exactQC
  refine ⟨enumerate _ _ unique ?_ (indices.symm ▸ ordered _), count⟩
  intro i member
  obtain ⟨_,_,_,_,_,bound,_⟩ := covered i member
  exact bound

structure Historical (env : Env) (body : Body) (qc : QC) (members : List Nat) : Prop where
  schedule : env.config body.header.height = .ok (some body.source.config)
  members : body.source.config.members = members
  epoch : body.header.epoch = body.source.config.epoch
  first : body.source.config.first ≤ body.header.height
  last : body.header.height ≤ body.source.config.last
  interval : body.source.config.first < body.source.config.last
  instanceId : body.header.instanceId = env.instanceId
  sourceInstance : body.source.instanceId = env.instanceId
  sourceHeight : body.source.height = body.header.height
  sourceHash : body.source.blockHash = body.header.hash
  bitmap : env.bitmapOk body.source.config qc = true
  aggregate : env.verifyAggregate body.source.config qc = true

theorem authenticated {env : Env} {body : Body} (f : VoteAuthentication.Formation h d)
    (historical : Historical env body f.qc c.members)
    (bound : ExecutorPrepare.binds body f.qc = true)
    (pools : body.availabilityPool = some env.pool ∧ body.payloadPool = some env.pool) :
    Authenticated env body f.qc := by
  simp only [ExecutorPrepare.binds, Bool.and_eq_true, beq_iff_eq] at bound
  obtain ⟨⟨⟨⟨kind,height⟩,instanceId⟩,epoch⟩,hash⟩ := bound
  obtain ⟨indices,count⟩ := signers f
  rw [← historical.members] at indices count
  have valid := (verifiedQC_iff env body.source.config body.header f.qc).mpr
    ⟨kind, historical.epoch, height.symm, hash.symm, instanceId.trans historical.instanceId,
      epoch.trans historical.epoch, historical.bitmap, indices, count, historical.aggregate⟩
  refine ⟨pools.1, pools.2, (source_iff ..).mpr
    ⟨rfl, historical.instanceId, height, body.source.config, historical.schedule, valid,
      historical.first, historical.last, historical.interval, ?_⟩⟩
  rw [← historical.sourceInstance, ← historical.sourceHeight, hash, ← historical.sourceHash]

end Sumeragi.StoreAuthority
