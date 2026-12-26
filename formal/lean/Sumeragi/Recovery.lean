import Sumeragi.Committee

/-!
# Recovery after a lost signing record (§7.4 R2, §7.5 Lemma 0)

Time indexes completed events in their actual order. Heights and committee
membership may change independently of time. A fresh probe starts after the loss.
The echo gate applies to every locally installed key, including retired keys.
-/
namespace Sumeragi.Recovery

/-- A completed R2 attempt, identified by its key and fresh probe incarnation. -/
structure Anchor where
  key : Nat
  started : Nat
  completed : Nat
  tip : Nat

/-- Each member of the bitmap supplied an authenticated echo for this probe.
The production exclude-own-keys filter can only narrow the possible bitmaps. -/
structure Responders (c : Committee) (owner : Nat) where
  bitmap : Nat → Bool
  other : bitmap owner = false
  enough : 2 * c.f + 1 ≤ c.members.countP bitmap

structure History where
  genesis : Nat
  committee : Nat → Committee
  /-- An honest signer produced an externally visible safety-relevant signature.
  Byzantine signatures carry no premise about how their signer entered the round. -/
  signedHonestly (key height time : Nat) : Prop
  /-- Any authenticated externally visible Commit vote, including Byzantine votes. -/
  committedVote (key height time : Nat) : Prop
  /-- The member signed its reported height for the nonce of this probe. -/
  echoed (probe : Anchor) (member reported time : Nat) : Prop
  /-- The recovery process completed the verified R2 anchoring procedure. -/
  anchored (probe : Anchor) : Prop

/-- The local record history for a Commit signer subsequently answering a probe.
O2 covers the signed height before external visibility. With a retained record,
round monotonicity and R3–R6 preserve its floor across restarts. When the record
was lost, the echo gate requires an intervening completed anchor and a round past
its abstention window. This second case makes an inductive call necessary. -/
inductive EchoContinuity (H : History) (member height voted reported echoedAt : Nat) : Prop where
  | retained (floor : Nat) (covered : height ≤ floor) (eligible : floor ≤ reported)
  | reanchored (previous : Anchor) (sameKey : previous.key = member)
      (completed : H.anchored previous) (lostAfterVote : voted < previous.started)
      (beforeEcho : previous.completed < echoedAt) (pastAbstention : previous.tip + 2 < reported)

/-- Interfaces to authenticated finality, nonce freshness and the local persistence/echo gates.
`committee h` is shared by the CommitQC and echo check at height `h`. Its honest
keys obey the local rules through the relevant echo. Time and height arithmetic is
interpreted before machine-counter exhaustion. -/
structure Rules (H : History) : Prop where
  tipAfterGenesis : ∀ a, H.anchored a → H.genesis ≤ a.tip
  honestCommitSigned : ∀ p h t, p ∈ (H.committee h).members → (H.committee h).Honest p →
    H.committedVote p h t → H.signedHonestly p h t
  /-- Entering a round above h requires the preceding chain, including a verified
  CommitQC at h, with externally visible signatures by the entry time. -/
  committedPrefix : ∀ p height t, H.signedHonestly p height t → ∀ h, H.genesis < h → h < height →
    ∃ q : Quorum (H.committee h),
      ∀ member ∈ q, ∃ voted, voted ≤ t ∧ H.committedVote member h voted
  /-- Signatures on a fresh nonce place the low echo heights after probe start.
  R2 counts distinct keys from precisely the committee of tip+2. -/
  freshReplies : ∀ a, H.anchored a →
    ∃ responders : Responders (H.committee (a.tip + 2)) a.key,
      ∀ p ∈ (H.committee (a.tip + 2)).members, responders.bitmap p = true →
        ∃ reported whenEchoed, H.echoed a p reported whenEchoed ∧
          a.started ≤ whenEchoed ∧ whenEchoed ≤ a.completed ∧ reported ≤ a.tip + 1
  echoContinuity : ∀ a p h voteTime reported echoTime, (H.committee h).Honest p →
    H.committedVote p h voteTime → H.echoed a p reported echoTime → voteTime < echoTime →
    EchoContinuity H p h voteTime reported echoTime

/-- §7.5 Lemma 0 holds for every completed anchor and every earlier honest signature
of its key, including when a responder itself lost its record and recovered. -/
theorem priorSigningBound {H : History} (rules : Rules H) (a : Anchor)
    (anchored : H.anchored a) {height signedAt : Nat} (signed : H.signedHonestly a.key height signedAt)
    (prior : signedAt < a.started) : height ≤ a.tip + 2 := by
  suffices aux : ∀ finish (attempt : Anchor), attempt.completed = finish →
      H.anchored attempt → ∀ h t, H.signedHonestly attempt.key h t → t < attempt.started →
        h ≤ attempt.tip + 2 from
    aux a.completed a rfl anchored height signedAt signed prior
  intro finish
  induction finish using Nat.strongRecOn with
  | ind finish ih =>
    intro attempt endAt anchored h t signed beforeStart
    by_cases high : attempt.tip + 2 < h
    · have afterGenesis := rules.tipAfterGenesis attempt anchored
      obtain ⟨q, votes⟩ := rules.committedPrefix _ _ _ signed (attempt.tip + 2) (by omega) high
      obtain ⟨responders, replies⟩ := rules.freshReplies attempt anchored
      obtain ⟨p, member, inEcho, honest⟩ := q.honestOverlap responders.bitmap responders.enough
      obtain ⟨voted, byTime, commit⟩ := votes p member
      obtain ⟨report, echoTime, echo, fresh, byEnd, low⟩ := replies p member.1 inEcho
      cases rules.echoContinuity attempt p _ voted report echoTime honest commit echo (by omega) with
      | retained floor covered eligible => omega
      | reanchored prev sameKey prevAnchor lost beforeEcho past =>
        have prevVote : H.signedHonestly prev.key (attempt.tip + 2) voted := by
          rw [sameKey]
          exact rules.honestCommitSigned _ _ _ member.1 honest commit
        have earlierBound := ih prev.completed (by omega) prev rfl prevAnchor _ _ prevVote lost
        omega
    · omega

/-- R2 resumes signing at tip+3 or higher, strictly above every height the key
could have signed before this record loss. -/
theorem noRepeatAfterAnchor {H : History} (rules : Rules H) (a : Anchor)
    (anchored : H.anchored a) {oldHeight oldTime newHeight : Nat}
    (signed : H.signedHonestly a.key oldHeight oldTime) (prior : oldTime < a.started)
    (eligible : a.tip + 3 ≤ newHeight) : oldHeight < newHeight := by
  have := priorSigningBound rules a anchored signed prior
  omega

end Sumeragi.Recovery
