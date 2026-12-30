import Iroha.Isi.Custody.SocialAssetHandlers
import Iroha.Isi.Custody.SocialInvariant

/-! Gross debit and credit of a selected reserve bucket from the actual full-model
execution trace. Principal and maintenance events both contribute. -/
namespace Iroha.Isi.Custody.Social.Full

private theorem budgets_preserve_escrows (ctx s q) : (budgetAfter ctx s q).escrows = s.escrows := by
  unfold budgetAfter
  split <;> rfl

/-- In the absence of a pending escrow for the binding, the entire escrow map survives
the two budget writes, the counter updates, the numeric payment, and the release check. -/
theorem claim_escrows_frame {enc ctx a k w v} (h : (claim enc ctx a k).run w = .ok ((),v))
    (empty : w.fam.localTables.escrows k.digest = none) :
    v.fam.localTables.escrows = w.fam.localTables.escrows := by
  obtain ⟨_,_,_,_,_,_,_,_,_,_,_,n,hp,hr⟩ := (claim_ok ..).mp h
  have frame : n.fam.localTables.escrows = w.fam.localTables.escrows := by
    simp only [payment_social_frame hp,update,budgets_preserve_escrows,updatedCounters]
  unfold ReleaseResult at hr
  rw [frame,empty] at hr
  exact hr ▸ frame

theorem claim_obligations_eq {enc ctx a k w v} (h : (claim enc ctx a k).run w = .ok ((),v))
    (empty : w.fam.localTables.escrows k.digest = none) (digests : List Nat) :
    obligations v.fam.localTables digests = obligations w.fam.localTables digests := by
  simp only [obligations,claim_escrows_frame h empty]

structure Flow where
  debit : Nat := 0
  credit : Nat := 0
  deriving Inhabited

def posting (k s t : AssetKey) (q : Nat) : Flow :=
  ⟨if k = s then q else 0, if k = t then q else 0⟩

def eventFlow (k : AssetKey) (l : Ledger) : LedgerEvent → Flow
  | .move s t q => posting k s t q
  | .relocate s t => posting k s t (l.amount s)
  | _ => {}

/-- Replay supplies a relocation's pre-event balance. A successful full claim's trace
consists of conserving movement events and never takes the error branch. -/
def postings (k : AssetKey) : List LedgerEvent → Ledger → Flow
  | [], _ => {}
  | e :: es, l =>
    match e.apply l with
    | .error _ => {}
    | .ok next =>
      let x := eventFlow k l e
      let xs := postings k es next
      ⟨x.debit + xs.debit,x.credit + xs.credit⟩

private theorem posting_eq {e : LedgerEvent} {l m : Ledger}
    (allowed : Effects.transfers.allows e = true) (h : e.apply l = .ok m) (k : AssetKey) :
    m.amount k + (eventFlow k l e).debit = l.amount k + (eventFlow k l e).credit := by
  cases e with
  | move s t q =>
    obtain ⟨_,hle,_,_,_,_,_,_,ha⟩ := Ledger.move_ok h
    rw [ha]
    by_cases same : s = t
    · simp [eventFlow,posting,same]
    · by_cases hs : k = s
      · subst k
        simp [eventFlow,posting,same,Nat.sub_add_cancel hle]
      · by_cases ht : k = t <;> simp [eventFlow,posting,same,Ne.symm same,hs,ht]
  | relocate s t =>
    obtain ⟨_,hn,absent,_,_,_,ha⟩ := Ledger.relocate_ok h
    rw [ha]
    by_cases hs : k = s
    · simp [eventFlow,posting,hs,hn]
    · by_cases ht : k = t
      · subst k
        simp [eventFlow,posting,hs,Ledger.amount,absent]
      · simp [eventFlow,posting,hs,ht]
  | mint | burn | account | define | retire => cases allowed

theorem replay_postings {events : List LedgerEvent} {l v : Ledger} (k : AssetKey)
    (allowed : ∀ e ∈ events, Effects.transfers.allows e = true) (ok : replay events l = .ok v) :
    v.amount k + (postings k events l).debit = l.amount k + (postings k events l).credit := by
  induction events generalizing l with
  | nil => cases ok; rfl
  | cons e es ih =>
    obtain ⟨m,hm,rest⟩ := replay_cons_ok ok
    have a := posting_eq (allowed e List.mem_cons_self) hm k
    have b := ih (l := m) (fun x hx => allowed x (List.mem_cons_of_mem _ hx)) rest
    simp only [postings,hm]
    omega

def claimFlow (enc : AssetMovement.Encoding) (ctx : Context) (a : AccountId) (k : Key)
    (w : World Tables) (reserve : AssetKey) :=
  postings reserve ((claim enc ctx a k).trace w) w.ledger

/-- Exact reserve movements over every successful full claim. Does not require a fee-free
account or assume that a requested face-value payout was the only balance change. -/
theorem claim_reserve_flow {enc ctx a k w v} (h : (claim enc ctx a k).run w = .ok ((),v)) (reserve : AssetKey) :
    v.ledger.amount reserve + (claimFlow enc ctx a k w reserve).debit =
    w.ledger.amount reserve + (claimFlow enc ctx a k w reserve).credit :=
  replay_postings reserve ((claim_within ..).trace_allows w) (run_replay h)

/-- For an exactly backed bucket the reserve deficit equals the excess of actual traced
debits over actual traced credits. Every escrow record and each selected obligation survives. -/
theorem claim_reserve_deficit {enc ctx a k w v} (h : (claim enc ctx a k).run w = .ok ((),v))
    (empty : w.fam.localTables.escrows k.digest = none) (digests : List Nat) (reserve : AssetKey)
    (backed : w.ledger.amount reserve = obligations w.fam.localTables digests) :
    obligations v.fam.localTables digests - v.ledger.amount reserve =
      (claimFlow enc ctx a k w reserve).debit - (claimFlow enc ctx a k w reserve).credit := by
  have flow := claim_reserve_flow h reserve
  rw [claim_obligations_eq h empty digests,←backed]
  omega

theorem claim_reserve_coverage_iff {enc ctx a k w v} (h : (claim enc ctx a k).run w = .ok ((),v))
    (empty : w.fam.localTables.escrows k.digest = none) (digests : List Nat) (scope : Scope)
    (backed : w.ledger.amount ⟨ctx.cfg.escrow,ctx.cfg.asset,scope⟩ = obligations w.fam.localTables digests) :
    let reserve : AssetKey := ⟨ctx.cfg.escrow,ctx.cfg.asset,scope⟩
    let flow := claimFlow enc ctx a k w reserve
    obligations v.fam.localTables digests ≤ v.ledger.amount reserve ↔ flow.debit ≤ flow.credit := by
  dsimp only
  have eqn := claim_reserve_deficit h empty digests _ backed
  omega

end Iroha.Isi.Custody.Social.Full
