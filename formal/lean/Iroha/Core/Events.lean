import Iroha.Core.Ledger

/-!
# Ledger events

Every write a handler makes to the shared ledger is one `LedgerEvent`. A program's whole effect on
numeric value is therefore the replay of a finite list of events, and the theorems of this file
hold for every instruction without looking at the instruction.
-/

namespace Iroha

/-- One primitive write to the shared ledger. -/
inductive LedgerEvent where
  /-- Exact movement between two balances of one definition. -/
  | move (src dst : AssetKey) (q : Nat)
  /-- Issue new units. -/
  | mint (dst : AssetKey) (q : Nat)
  /-- Destroy held units. -/
  | burn (src : AssetKey) (q : Nat)
  /-- Carry one complete balance entry to an unoccupied key. -/
  | relocate (src dst : AssetKey)
  /-- Create or remove an account. Balances are untouched. -/
  | account (a : AccountId) (present : Bool)
  /-- Register an asset definition. -/
  | define (d : AssetDefId) (s : NumericSpec)
  /-- Remove an asset definition together with every balance of it. -/
  | retire (d : AssetDefId)
  deriving DecidableEq, Repr

namespace LedgerEvent

/-- Effect of one event. -/
def apply (l : Ledger) : LedgerEvent → Except Err Ledger
  | .move s t q => l.move s t q
  | .mint t q => l.mint t q
  | .burn s q => l.burn s q
  | .relocate s t => l.relocate s t
  | .account a p => .ok { l with account := fun a' => if a' = a then p else l.account a' }
  | .define d s =>
    if (l.spec d).isSome then .error .alreadyExists
    else .ok { l with spec := fun d' => if d' = d then some s else l.spec d' }
  | .retire d =>
    if (l.spec d).isNone then .error .notFound
    else .ok { l with
      spec := fun d' => if d' = d then none else l.spec d'
      bal := fun k => if k.definition = d then none else l.bal k
      supply := fun d' => if d' = d then 0 else l.supply d' }

/-- Keys whose balance the event can change (a retirement changes every key of its definition). -/
def touched : LedgerEvent → List AssetKey
  | .move s t _ => [s, t]
  | .mint t _ => [t]
  | .burn s _ => [s]
  | .relocate s t => [s, t]
  | _ => []

/-- Units of `d` issued by the event. -/
def minted (d : AssetDefId) : LedgerEvent → Nat
  | .mint t q => if d = t.definition then q else 0
  | _ => 0

/-- Units of `d` destroyed by the event. -/
def burned (d : AssetDefId) : LedgerEvent → Nat
  | .burn s q => if d = s.definition then q else 0
  | _ => 0

/-- The event removes definition `d`. -/
def retires (d : AssetDefId) : LedgerEvent → Bool
  | .retire d' => d = d'
  | _ => false

/-- The event cannot change any definition total. -/
def conserving : LedgerEvent → Bool
  | .mint .. | .burn .. | .retire .. => false
  | _ => true

/-- The event cannot change any balance. -/
def inert : LedgerEvent → Bool
  | .account .. | .define .. => true
  | _ => false

end LedgerEvent

/-- Apply a list of events in order, stopping at the first refusal. -/
def replay : List LedgerEvent → Ledger → Except Err Ledger
  | [], l => .ok l
  | e :: es, l =>
    match e.apply l with
    | .error x => .error x
    | .ok l' => replay es l'

theorem replay_cons_ok {e : LedgerEvent} {es : List LedgerEvent} {l l' : Ledger}
    (h : replay (e :: es) l = .ok l') : ∃ m, e.apply l = .ok m ∧ replay es m = .ok l' := by
  simp only [replay] at h
  cases he : e.apply l with
  | error x => rw [he] at h; cases h
  | ok m => rw [he] at h; exact ⟨m, rfl, h⟩

theorem replay_append {es fs : List LedgerEvent} {l : Ledger} :
    replay (es ++ fs) l = (match replay es l with | .error x => .error x | .ok m => replay fs m) := by
  induction es generalizing l with
  | nil => rfl
  | cons e es ih =>
    simp only [List.cons_append, replay]
    cases e.apply l with
    | error x => rfl
    | ok m => exact ih

/-- Every listed key that a list of events can change. -/
def touchedKeys (es : List LedgerEvent) : List AssetKey := es.flatMap LedgerEvent.touched

/-- Units of `d` issued by a list of events. -/
def mintedBy (d : AssetDefId) (es : List LedgerEvent) : Nat := (es.map (·.minted d)).sum

/-- Units of `d` destroyed by a list of events. -/
def burnedBy (d : AssetDefId) (es : List LedgerEvent) : Nat := (es.map (·.burned d)).sum

/-! ## Supply accounting -/

/-- Definition totals change only by the issued and destroyed units. -/
theorem apply_supply {e : LedgerEvent} {l l' : Ledger} (h : e.apply l = .ok l') (d : AssetDefId)
    (hr : e.retires d = false) : l'.supply d + e.burned d = l.supply d + e.minted d := by
  cases e with
  | move s t q =>
    obtain ⟨_, _, _, _, _, hs, _⟩ := Ledger.move_ok h
    simp [LedgerEvent.burned, LedgerEvent.minted, hs]
  | mint t q =>
    obtain ⟨_, _, _, _, hs, _⟩ := Ledger.mint_ok h
    have := hs d
    by_cases hd : d = t.definition <;> simp_all [LedgerEvent.burned, LedgerEvent.minted]
  | burn s q =>
    obtain ⟨_, hle, _, _, _, _, hs, _⟩ := Ledger.burn_ok h
    have := hs d
    by_cases hd : d = s.definition
    · subst hd; simp_all [LedgerEvent.burned, LedgerEvent.minted]
    · simp_all [LedgerEvent.burned, LedgerEvent.minted]
  | relocate s t =>
    obtain ⟨_, _, _, hs, _⟩ := Ledger.relocate_ok h
    simp [LedgerEvent.burned, LedgerEvent.minted, hs]
  | account a p =>
    simp only [LedgerEvent.apply, Except.ok.injEq] at h
    subst h; rfl
  | define d' s =>
    simp only [LedgerEvent.apply] at h
    split at h
    · cases h
    · cases h; rfl
  | retire d' =>
    simp only [LedgerEvent.apply] at h
    split at h
    · cases h
    · cases h
      have : ¬ d = d' := by simpa [LedgerEvent.retires] using hr
      simp [LedgerEvent.burned, LedgerEvent.minted, this]

/-- Supply change of a whole program: issued minus destroyed, nothing else. -/
theorem replay_supply {es : List LedgerEvent} {l l' : Ledger} (h : replay es l = .ok l')
    (d : AssetDefId) (hr : ∀ e ∈ es, e.retires d = false) :
    l'.supply d + burnedBy d es = l.supply d + mintedBy d es := by
  induction es generalizing l with
  | nil => cases h; rfl
  | cons e es ih =>
    obtain ⟨m, he, hes⟩ := replay_cons_ok h
    have h₁ := apply_supply he d (hr e List.mem_cons_self)
    have h₂ := ih hes (fun e' he' => hr e' (List.mem_cons_of_mem _ he'))
    simp only [burnedBy, mintedBy, List.map_cons, List.sum_cons] at *
    omega

/-! ## Backing: totals equal the sum of balances -/

/-- Over the complete key set `ks`, every definition's recorded total is the sum of its balances,
and an unregistered definition has neither. This is the invariant the network's solvency rests on. -/
structure Ledger.Backed (l : Ledger) (ks : List AssetKey) : Prop where
  total_eq : ∀ d, l.total d ks = l.supply d
  absent : ∀ d, l.spec d = none → ∀ k, k.definition = d → l.bal k = none

private theorem total_none {l : Ledger} {d : AssetDefId} :
    ∀ {ks : List AssetKey}, (∀ k, k.definition = d → l.amount k = 0) → l.total d ks = 0
  | [], _ => rfl
  | k :: ks, h => by
    simp only [Ledger.total, total_none (ks := ks) h]
    by_cases hd : k.definition = d <;> simp [hd, h k]

private theorem bal_of_not_touched_move {l l' : Ledger} {s t k : AssetKey} {q : Nat}
    (h : l.move s t q = .ok l') (hs : k ≠ s) (ht : k ≠ t) : l'.bal k = l.bal k := by
  unfold Ledger.move at h
  split at h; · cases h
  split at h; · cases h
  split at h; · cases h
  split at h; · cases h
  split at h; · cases h
  split at h; · cases h
  split at h; · cases h
  by_cases heq : s = t
  · simp only [if_pos heq] at h
    split at h; · cases h
    split at h; · cases h
    cases h; simp [Ledger.setBal, ht]
  · simp only [if_neg heq] at h
    split at h; · cases h
    split at h; · cases h
    cases h; simp [Ledger.setBal, Ledger.setDebited, hs, ht]

/-- Every primitive event preserves backing, provided the key set covers what it touches. -/
theorem apply_backed {e : LedgerEvent} {l l' : Ledger} (h : e.apply l = .ok l')
    {ks : List AssetKey} (hn : ks.Nodup) (hk : ∀ k ∈ e.touched, k ∈ ks) (hb : l.Backed ks) :
    l'.Backed ks := by
  cases e with
  | move s t q =>
    have h' : l.move s t q = .ok l' := h
    obtain ⟨hdef, _, _, _, ⟨sp, hsp, _⟩, hs, hspec, _, _⟩ := Ledger.move_ok h'
    refine ⟨fun d => ?_, fun d hd k hkd => ?_⟩
    · rw [Ledger.move_total h' d hn (hk s (by simp [LedgerEvent.touched]))
        (hk t (by simp [LedgerEvent.touched])), hb.total_eq d, hs]
    · rw [hspec] at hd
      have h₁ : k ≠ s := fun e => by rw [e] at hkd; rw [← hkd, hsp] at hd; cases hd
      have h₂ : k ≠ t := fun e => by rw [e, ← hdef] at hkd; rw [← hkd, hsp] at hd; cases hd
      rw [bal_of_not_touched_move h' h₁ h₂]
      exact hb.absent d hd k hkd
  | mint t q =>
    have h' : l.mint t q = .ok l' := h
    obtain ⟨_, ⟨sp, hsp, _⟩, hspec, _, hs, _⟩ := Ledger.mint_ok h'
    refine ⟨fun d => ?_, fun d hd k hkd => ?_⟩
    · rw [Ledger.mint_total h' d hn (hk t (by simp [LedgerEvent.touched])), hb.total_eq d, hs d]
      by_cases hd : d = t.definition <;> simp [hd]
    · rw [hspec] at hd
      have hne : k ≠ t := fun e => by rw [e] at hkd; rw [← hkd, hsp] at hd; cases hd
      have : l'.bal k = l.bal k := by
        unfold Ledger.mint at h'
        split at h'; · cases h'
        split at h'; · cases h'
        split at h'; · cases h'
        split at h'; · cases h'
        split at h'; · cases h'
        split at h'; · cases h'
        split at h'; · cases h'
        cases h'; simp [Ledger.setSupply, Ledger.setBal, hne]
      rw [this]; exact hb.absent d hd k hkd
  | burn s q =>
    have h' : l.burn s q = .ok l' := h
    obtain ⟨_, hle, _, ⟨sp, hsp, _⟩, hspec, _, hs, _⟩ := Ledger.burn_ok h'
    refine ⟨fun d => ?_, fun d hd k hkd => ?_⟩
    · have := Ledger.burn_total h' d hn (hk s (by simp [LedgerEvent.touched]))
      rw [hb.total_eq d] at this
      rw [hs d]
      by_cases hd : d = s.definition <;> simp_all <;> omega
    · rw [hspec] at hd
      have hne : k ≠ s := fun e => by rw [e] at hkd; rw [← hkd, hsp] at hd; cases hd
      have : l'.bal k = l.bal k := by
        unfold Ledger.burn at h'
        split at h'; · cases h'
        split at h'; · cases h'
        split at h'; · cases h'
        split at h'; · cases h'
        split at h'; · cases h'
        split at h'; · cases h'
        split at h'; · cases h'
        cases h'; simp [Ledger.setSupply, Ledger.setDebited, Ledger.setBal, hne]
      rw [this]; exact hb.absent d hd k hkd
  | relocate s t =>
    have h' : l.relocate s t = .ok l' := h
    obtain ⟨hdef, hne, hnone, hs, hspec, _, _⟩ := Ledger.relocate_ok h'
    refine ⟨fun d => ?_, fun d hd k hkd => ?_⟩
    · rw [Ledger.relocate_total h' d hn (hk s (by simp [LedgerEvent.touched]))
        (hk t (by simp [LedgerEvent.touched])), hb.total_eq d, hs]
    · rw [hspec] at hd
      unfold Ledger.relocate at h'
      rw [if_neg (fun c => c hdef), if_neg hne, if_neg (fun c => c hnone)] at h'
      split at h'
      · cases h'
      · rename_i q hq
        cases h'
        have h₁ : k ≠ s := fun e => by
          rw [e] at hkd; have := hb.absent d hd s hkd; rw [this] at hq; cases hq
        have h₂ : k ≠ t := fun e => by
          rw [e, ← hdef] at hkd; have := hb.absent d hd s hkd; rw [this] at hq; cases hq
        simp [Ledger.setBal, h₁, h₂, hb.absent d hd k hkd]
  | account a p =>
    simp only [LedgerEvent.apply, Except.ok.injEq] at h
    subst h
    refine ⟨fun d => ?_, fun d hd k hkd => hb.absent d hd k hkd⟩
    rw [← hb.total_eq d]
    exact Ledger.total_congr (fun _ _ _ => rfl)
  | define d' s =>
    simp only [LedgerEvent.apply] at h
    split at h
    · cases h
    · cases h
      refine ⟨fun d => ?_, fun d hd k hkd => ?_⟩
      · rw [← hb.total_eq d]
        exact Ledger.total_congr (fun _ _ _ => rfl)
      · by_cases hdd : d = d'
        · simp [hdd] at hd
        · simp [hdd] at hd
          exact hb.absent d hd k hkd
  | retire d' =>
    simp only [LedgerEvent.apply] at h
    split at h
    · cases h
    · cases h
      refine ⟨fun d => ?_, fun d hd k hkd => ?_⟩
      · by_cases hdd : d = d'
        · subst hdd
          simp only [if_pos]
          exact total_none (fun k hkd => by simp [Ledger.amount, hkd])
        · simp only [if_neg hdd]
          rw [← hb.total_eq d]
          refine Ledger.total_congr (fun k _ hkd => ?_)
          have : ¬ k.definition = d' := fun e => hdd (hkd ▸ e)
          simp [Ledger.amount, this]
      · by_cases hdd : d = d'
        · simp [hkd, hdd]
        · simp only [if_neg hdd] at hd
          simp only [hkd, if_neg hdd]
          exact hb.absent d hd k hkd

/-- Every program preserves backing: no instruction can make totals and balances disagree. -/
theorem replay_backed {es : List LedgerEvent} {l l' : Ledger} (h : replay es l = .ok l')
    {ks : List AssetKey} (hn : ks.Nodup) (hk : ∀ k ∈ touchedKeys es, k ∈ ks) (hb : l.Backed ks) :
    l'.Backed ks := by
  induction es generalizing l with
  | nil => cases h; exact hb
  | cons e es ih =>
    obtain ⟨m, he, hes⟩ := replay_cons_ok h
    refine ih hes (fun k hk' => hk k ?_) (apply_backed he hn (fun k hk' => hk k ?_) hb)
    · simp only [touchedKeys, List.flatMap_cons, List.mem_append]; exact Or.inr hk'
    · simp only [touchedKeys, List.flatMap_cons, List.mem_append]; exact Or.inl hk'

/-! ## Frame: untouched balances do not change -/

theorem apply_frame {e : LedgerEvent} {l l' : Ledger} (h : e.apply l = .ok l') {k : AssetKey}
    (hk : k ∉ e.touched) (hr : e.retires k.definition = false) : l'.amount k = l.amount k := by
  cases e with
  | move s t q =>
    obtain ⟨_, _, _, _, _, _, _, _, ham⟩ := Ledger.move_ok h
    simp only [LedgerEvent.touched, List.mem_cons, List.not_mem_nil, or_false, not_or] at hk
    simp [ham k, hk.1, hk.2]
  | mint t q =>
    obtain ⟨_, _, _, _, _, ham⟩ := Ledger.mint_ok h
    simp only [LedgerEvent.touched, List.mem_singleton] at hk
    simp [ham k, hk]
  | burn s q =>
    obtain ⟨_, _, _, _, _, _, _, ham⟩ := Ledger.burn_ok h
    simp only [LedgerEvent.touched, List.mem_singleton] at hk
    simp [ham k, hk]
  | relocate s t =>
    obtain ⟨_, _, _, _, _, _, ham⟩ := Ledger.relocate_ok h
    simp only [LedgerEvent.touched, List.mem_cons, List.not_mem_nil, or_false, not_or] at hk
    simp [ham k, hk.1, hk.2]
  | account a p =>
    simp only [LedgerEvent.apply, Except.ok.injEq] at h
    subst h; rfl
  | define d s =>
    simp only [LedgerEvent.apply] at h
    split at h
    · cases h
    · cases h; rfl
  | retire d =>
    simp only [LedgerEvent.apply] at h
    split at h
    · cases h
    · cases h
      have : ¬ k.definition = d := by simpa [LedgerEvent.retires] using hr
      simp [Ledger.amount, this]

/-- A balance that no event names is unchanged by the whole program. -/
theorem replay_frame {es : List LedgerEvent} {l l' : Ledger} (h : replay es l = .ok l')
    {k : AssetKey} (hk : k ∉ touchedKeys es) (hr : ∀ e ∈ es, e.retires k.definition = false) :
    l'.amount k = l.amount k := by
  induction es generalizing l with
  | nil => cases h; rfl
  | cons e es ih =>
    obtain ⟨m, he, hes⟩ := replay_cons_ok h
    simp only [touchedKeys, List.flatMap_cons, List.mem_append, not_or] at hk
    rw [ih hes hk.2 (fun e' he' => hr e' (List.mem_cons_of_mem _ he')),
      apply_frame he hk.1 (hr e List.mem_cons_self)]

/-! ## Corollaries for programs that only move value -/

/-- A list of conserving events leaves every definition total unchanged. -/
theorem replay_conserves_supply {es : List LedgerEvent} {l l' : Ledger}
    (h : replay es l = .ok l') (hc : ∀ e ∈ es, e.conserving = true) : l'.supply = l.supply := by
  funext d
  have hr : ∀ e ∈ es, e.retires d = false := fun e he => by
    have := hc e he; cases e <;> simp_all [LedgerEvent.conserving, LedgerEvent.retires]
  have hm : mintedBy d es = 0 := by
    unfold mintedBy
    induction es generalizing l with
    | nil => rfl
    | cons e es ih =>
      have h0 : e.minted d = 0 := by
        have := hc e List.mem_cons_self
        cases e <;> simp_all [LedgerEvent.conserving, LedgerEvent.minted]
      obtain ⟨m, _, hes⟩ := replay_cons_ok h
      simp only [List.map_cons, List.sum_cons, h0, Nat.zero_add]
      exact ih hes (fun e' he' => hc e' (List.mem_cons_of_mem _ he'))
        (fun e' he' => hr e' (List.mem_cons_of_mem _ he'))
  have hb : burnedBy d es = 0 := by
    unfold burnedBy
    clear hm
    induction es generalizing l with
    | nil => rfl
    | cons e es ih =>
      have h0 : e.burned d = 0 := by
        have := hc e List.mem_cons_self
        cases e <;> simp_all [LedgerEvent.conserving, LedgerEvent.burned]
      obtain ⟨m, _, hes⟩ := replay_cons_ok h
      simp only [List.map_cons, List.sum_cons, h0, Nat.zero_add]
      exact ih hes (fun e' he' => hc e' (List.mem_cons_of_mem _ he'))
        (fun e' he' => hr e' (List.mem_cons_of_mem _ he'))
  have := replay_supply h d hr
  omega

/-- A list of inert events leaves every balance and every definition total unchanged. -/
theorem replay_inert {es : List LedgerEvent} {l l' : Ledger} (h : replay es l = .ok l')
    (hc : ∀ e ∈ es, e.inert = true) : l'.bal = l.bal ∧ l'.supply = l.supply := by
  induction es generalizing l with
  | nil => cases h; exact ⟨rfl, rfl⟩
  | cons e es ih =>
    obtain ⟨m, he, hes⟩ := replay_cons_ok h
    obtain ⟨h₁, h₂⟩ := ih hes (fun e' he' => hc e' (List.mem_cons_of_mem _ he'))
    have hi := hc e List.mem_cons_self
    cases e with
    | account a p =>
      simp only [LedgerEvent.apply, Except.ok.injEq] at he
      subst he; exact ⟨h₁, h₂⟩
    | define d s =>
      simp only [LedgerEvent.apply] at he
      split at he
      · cases he
      · cases he; exact ⟨h₁, h₂⟩
    | _ => simp [LedgerEvent.inert] at hi

end Iroha
