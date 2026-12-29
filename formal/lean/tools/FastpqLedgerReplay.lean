import FastpqLedgerHistory
import FastpqManifestEvidence

/-! Replay both committed-height vectors before publishing each block.
We project covered inputs supplied in prepared order.
The old tip can hide a predecessor only if the two blocks shared a key.
A successful publication history rules that out by induction, including
when a replacement removes the old tip. -/

-- Rust: crates/iroha_core/src/block.rs::fn committed_transaction_heights<'b>(
-- Rust: crates/iroha_core/src/block.rs::fn validate_static_with_snapshot(
-- Rust: crates/iroha_core/src/state/storage_transactions.rs::fn admit_publication(
-- Rust: crates/iroha_core/src/state/storage_transactions.rs::fn membership_at_cut<
namespace Fastpq.Security.LedgerReplay
open SourceAdmission (Hash)
open NoritoProof (Bytes)
open LedgerHistory
open PaymentOrigin (Index membership earlier)
open PaymentInput (Context)
open AuthenticatedExecution (Evidence)
set_option maxRecDepth 8192
set_option maxHeartbeats 450000

def clear (i : Index) (n : UInt64) (b : Block) :=
  let hs := BlockReader.vectors (membership i false) (b.entries.map row)
  BlockReader.clean n hs.2 && BlockReader.clean n hs.1

theorem clear_iff (i : Index) (n : UInt64) (b : Block) : clear i n b = true ↔
    (∀ x ∈ b.entries, earlier i n (BlockReader.key (row x)) = false) ∧
    (∀ x ∈ b.entries, ∀ k, BlockReader.intent (row x) = some k → earlier i n k = false) := by
  have computed := BlockReader.exact_consumption (membership i false) (b.entries.map row) []
  rw [List.append_nil] at computed
  simp only [clear,BlockReader.vectors,computed]
  simp only [BlockReader.cache,BlockReader.clean,
    Bool.and_eq_true,Bool.not_eq_true',List.any_eq_false,Bool.not_eq_true,List.forall_mem_map,earlier]
  apply and_congr_right
  intro _
  constructor
  · intro all x mem k found
    exact all k (List.mem_filterMap.mpr ⟨row x,List.mem_map.mpr ⟨x,mem,rfl⟩,found⟩)
  · intro all k mem
    obtain ⟨r,h,found⟩ := List.mem_filterMap.mp mem
    obtain ⟨x,yes,rfl⟩ := List.mem_map.mp h
    exact all x yes k found

theorem included {i n b k} (check : clear i n b = true) (key : k ∈ keys b) :
    earlier i n k = false := by
  obtain ⟨x,mem,hit⟩ := (staged b k).mp key
  obtain ⟨carriers,aliases⟩ := (clear_iff ..).mp check
  rcases visited ((visit_iff x k).mpr hit) with eq|eq
  · rw [← eq]; exact carriers x mem
  · exact aliases x mem k eq

/-- Across distinct heights no identity can be shadowed. Within a
single block a repeated committed key has just one membership row. -/
def Separated (bs : List Block) :=
  bs.Pairwise (fun a b => ∀ k ∈ keys b, k ∉ keys a)

theorem separate_last {bs : List Block} {b : Block} (h : Separated (bs ++ [b])) :
    ∀ k ∈ keys b, Fresh bs k := by
  intro k hit a mem
  exact (List.pairwise_append.mp h).2.2 a mem b (by simp) k hit

theorem separate_earlier {bs : List Block} (sep : Separated bs)
    {replace : Bool} {n : UInt64} (height : n.toNat = expected bs replace) (k : Hash) :
    earlier (index bs) n k = false ↔ Fresh (LedgerHistory.retained bs replace) k := by
  cases replace with
  | false => exact append_fresh bs n height k
  | true =>
    rcases splitLast bs with rfl|⟨old,b,rfl⟩
    · simp [index,cut,earlier,membership,Fresh,LedgerHistory.retained]
    · have length : n.toNat = old.length + 1 := by
        simpa only [expected,↓reduceIte,List.length_append,List.length_singleton] using height
      simp only [LedgerHistory.retained,↓reduceIte,List.dropLast_concat,replace_fresh old b n length]
      exact ⟨fun h => h.elim (separate_last sep k) id,Or.inr⟩

theorem retained_separated {bs} (h : Separated bs) (replace : Bool) :
    Separated (LedgerHistory.retained bs replace) := by
  cases replace with
  | false => exact h
  | true => exact List.Pairwise.sublist (List.dropLast_sublist bs) h

theorem successor {bs replace b n} (sep : Separated bs)
    (height : n.toNat = expected bs replace) (check : clear (index bs) n b = true) :
    Separated (LedgerHistory.retained bs replace ++ [b]) := by
  refine List.pairwise_append.mpr ⟨retained_separated sep replace,
    List.pairwise_singleton _ _,?_⟩
  intro a ha c hc k hk
  obtain rfl := List.mem_singleton.mp hc
  exact (separate_earlier sep height k).mp (included check hk) a ha

/-- The replay projection of ordinary successful publications. Each
height and both lookup vectors are checked from the prior blocks. -/
inductive Published : List Block → Prop
  | empty : Published []
  | next {bs replace n b} (before : Published bs) (nz : 0 < UInt64.toNat n)
      (height : n.toNat = expected bs replace) (check : clear (index bs) n b = true) :
      Published (LedgerHistory.retained bs replace ++ [b])

theorem separated {bs} (history : Published bs) : Separated bs := by
  induction history with
  | empty => exact List.Pairwise.nil
  | next _ _ h ok ih => exact successor ih h ok

structure Action where
  replace : Bool
  height : UInt64
  «block» : Block

abbrev State := List Block × Index

def step (s : State) (a : Action) : Option State := do
  guard (0 < a.height.toNat)
  guard (a.height.toNat = expected s.1 a.replace)
  guard (clear s.2 a.height a.block)
  let i ← publish s.2 a.replace ⟨a.height,keys a.block⟩
  return (LedgerHistory.retained s.1 a.replace ++ [a.block],i)

def Invariant (s : State) := Published s.1 ∧ s.2 = index s.1

theorem one_step {s a r} (prior : Invariant s) (ok : step s a = some r) :
    Invariant r := by
  obtain ⟨history,eq⟩ := prior
  unfold step at ok
  rewrite [eq] at ok
  obtain ⟨_,nz,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨_,ht,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨_,checked,ok⟩ := Option.bind_eq_some_iff.mp ok
  simp [guard] at nz ht checked
  have positive : 0 < a.height.toNat := Nat.pos_of_ne_zero nz
  rw [publish_step s.1 a.replace a.block a.height positive ht] at ok
  cases ok
  exact ⟨.next history positive ht checked,rfl⟩

def replay (actions : List Action) := actions.foldlM step ([],index [])

theorem replay_from (actions : List Action) {s r} (prior : Invariant s)
    (done : actions.foldlM step s = some r) : Invariant r := by
  induction actions generalizing s with
  | nil => cases done; exact prior
  | cons a actions ih =>
    rw [List.foldlM_cons] at done
    obtain ⟨s',first,rest⟩ := Option.bind_eq_some_iff.mp done
    exact ih (one_step prior first) rest

theorem replayed {actions bs i} (ok : replay actions = some (bs,i)) :
    Published bs ∧ i = index bs ∧ Separated bs := by
  have inv := replay_from actions (s := ([],index [])) ⟨.empty,rfl⟩ ok
  exact ⟨inv.1,inv.2,separated inv.1⟩

/-- Neither incoming replay field is used. All other State observations
and the candidate's own block stay unchanged. -/
def install (bs : List Block) (c : Context) : Context :=
  { c with origin := { c.origin with origin :=
    { c.origin.origin with journal := journal bs, index := index bs } } }

theorem independent (bs : List Block) (c : Context) (foreign : Index) (hashes : List Hash) :
    install bs {c with origin := {c.origin with origin :=
      {c.origin.origin with index := foreign,journal := hashes}}} = install bs c := rfl

theorem manifest (bs : List Block) (c : Context) :
    ManifestEvidence.install (install bs c) = install bs (ManifestEvidence.install c) := rfl

theorem observed {bs c raw s d} (ok : PaymentInput.admit (install bs c) raw s = some d) :
    c.origin.origin.funded.fees.height.toNat = expected bs c.origin.origin.replacing ∧
    c.origin.origin.funded.fees.height.toNat > 1 ∧
    (journal bs).head? = some c.origin.origin.funded.fees.network ∧
    earlier (index bs) c.origin.origin.funded.fees.height (signed d.tx.payloadBytes) = false := by
  obtain ⟨recovered,g⟩ := (PaymentInput.exact_gate ..).mp ok
  obtain ⟨gt,ht,genesis,_⟩ := (PaymentOrigin.check_iff ..).mp g.2.1
  have lookup := (PaymentOrigin.signed_row g.2).2
  obtain ⟨tx,_,more⟩ := Option.bind_eq_some_iff.mp recovered
  obtain ⟨a,_,fin⟩ := Option.bind_eq_some_iff.mp more
  cases fin
  refine ⟨?_,gt,genesis,lookup⟩
  simpa only [PaymentOrigin.candidate,BlockReader.specialize,install,expected,journal,
    List.length_map] using ht

theorem append_no_repeat {bs c raw s d} (normal : c.origin.origin.replacing = false)
    (ok : PaymentInput.admit (install bs c) raw s = some d) :
    Fresh bs (signed d.tx.payloadBytes) := by
  obtain ⟨height,_,_,miss⟩ := observed ok
  rw [normal] at height
  exact (append_fresh bs _ height _).mp miss

theorem fresh {bs c raw s d} (history : Published bs)
    (ok : PaymentInput.admit (install bs c) raw s = some d) :
    Fresh (LedgerHistory.retained bs c.origin.origin.replacing) (signed d.tx.payloadBytes) := by
  obtain ⟨height,_,_,miss⟩ := observed ok
  exact (separate_earlier (separated history) height _).mp miss

theorem authenticated {bs c raw s d} (history : Published bs)
    (ok : PaymentInput.admit (install bs c) raw s = some d) :
    ∃ e, SignedWire.decode raw = some e ∧ d.tx.payloadBytes = e.payload ∧
      signed e.payload = c.selection.tape.entry.hash ∧
      Fresh (LedgerHistory.retained bs c.origin.origin.replacing) (signed e.payload) := by
  obtain ⟨e,wire,payload,_,_,_,_,key,_⟩ := PaymentInput.authenticated ok
  have clean := fresh history ok
  rw [payload] at clean
  exact ⟨e,wire,payload,key,clean⟩

theorem reject {bs c raw s e} (history : Published bs) (wire : SignedWire.decode raw = some e)
    (used : ∃ b ∈ LedgerHistory.retained bs c.origin.origin.replacing, signed e.payload ∈ keys b) :
    PaymentInput.admit (install bs c) raw s = none := by
  cases h : PaymentInput.admit (install bs c) raw s with
  | none => rfl
  | some d =>
    obtain ⟨other,decoded,_,_,clean⟩ := authenticated history h
    obtain rfl := Option.some.inj (wire.symm.trans decoded)
    obtain ⟨b,mem,hit⟩ := used
    exact (clean b mem hit).elim

/-- A successful replay constructs the complete chronological premise.
There is no prior hypothesis about either replay index or key freshness. -/
theorem replay_fresh {actions bs i c raw s d}
    (prior : replay actions = some (bs,i))
    (ok : PaymentInput.admit (install bs c) raw s = some d) :
    i = index bs ∧ Fresh (LedgerHistory.retained bs c.origin.origin.replacing)
      (signed d.tx.payloadBytes) :=
  ⟨(replayed prior).2.1,fresh (replayed prior).1 ok⟩

end Fastpq.Security.LedgerReplay
