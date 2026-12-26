import Iroha.Isi.Asset.NumericState

/-! The transaction-local fast slot, promotion map, and definition field used by mintable_for
and assert_can_mint_cached. An existing map entry survives a second-hit promotion. After a
finite cached decision the mutable definition supplies the actual value to consume. -/
namespace Iroha.Isi.Asset.Numeric.MintCache

def remember (s : State) (d : AssetDefId) (m : Mintability) : State :=
  {s with lastMint := some (d,m)}

def promote (s : State) (d : AssetDefId) (m : Mintability) : State :=
  match s.mintCache d with
  | some _ => s
  | none => {s with mintCache := replace s.mintCache d (some m)}

def fromMap (l : Ledger) (s : State) (d : AssetDefId) : Except Err (Mintability × State) :=
  match s.mintCache d with
  | some m => .ok (m,remember s d m)
  | none => do
    let _ ← lookup (l.spec d)
    let m := s.mintability d
    return (m,remember s d m)

def read (l : Ledger) (s : State) (d : AssetDefId) : Except Err (Mintability × State) :=
  match s.lastMint with
  | some (id,m) => if id = d then .ok (m,promote s d m) else fromMap l s d
  | none => fromMap l s d

def store (s : State) (d : AssetDefId) (m : Mintability) : State :=
  {s with
    mintability := replace s.mintability d m
    mintCache := replace s.mintCache d (some m)
    lastMint := some (d,m)}

/-- Cached lookup always leaves d in the fast slot, so the finite branch's conditional
refresh of that slot writes the new value. The boolean used only for emitting a mintability
event is omitted from the World. -/
def checkMint (l : Ledger) (s : State) (d : AssetDefId) : Except Err State := do
  let (cached,t) ← read l s d
  match cached with
  | .infinitely => return t
  | .never => throw .policy
  | .once | .limited _ =>
    let _ ← lookup (l.spec d)
    let next ← consume (t.mintability d)
    return store t d next

structure Coherent (s : State) : Prop where
  map : ∀ k m, s.mintCache k = some m → s.mintability k = m
  slot : ∀ k m, s.lastMint = some (k,m) → s.mintability k = m

theorem empty_coherent (s : State) (hm : ∀ k, s.mintCache k = none) (hl : s.lastMint = none) : Coherent s :=
  ⟨fun k _ h => by rw [hm k] at h; contradiction, fun _ _ h => by rw [hl] at h; contradiction⟩

theorem remember_coherent {s : State} (hc : Coherent s) (d m) (hm : s.mintability d = m) :
    Coherent (remember s d m) := by
  refine ⟨hc.map,?_⟩
  intro k x h
  cases h
  exact hm

theorem promote_coherent {s : State} (hc : Coherent s) (d m) (hm : s.mintability d = m) :
    Coherent (promote s d m) := by
  cases hentry : s.mintCache d with
  | some z => simpa [promote,hentry] using hc
  | none =>
    simp only [promote,hentry]
    refine ⟨?_,hc.slot⟩
    intro k x hx
    by_cases same : k = d
    · subst k
      simp [replace] at hx
      exact hm.trans hx
    · exact hc.map _ _ (by simpa [replace,same] using hx)

theorem store_coherent {s : State} (hc : Coherent s) (d m) : Coherent (store s d m) := by
  constructor
  · intro k x hx
    by_cases same : k = d
    · simpa [store,replace,same] using hx
    · simpa [store,replace,same] using hc.map k x (by simpa [store,replace,same] using hx)
  · intro k x hx
    cases hx
    simp [store,replace]

def ReadFacts (s : State) (d : AssetDefId) (m : Mintability) (t : State) : Prop :=
  t.mintability = s.mintability ∧ t.lastMint = some (d,m) ∧
    (Coherent s → s.mintability d = m ∧ Coherent t)

theorem fromMap_facts {l s d m t} (ok : fromMap l s d = .ok (m,t)) : ReadFacts s d m t := by
  cases hv : s.mintCache d with
  | some v =>
    simp [fromMap,hv] at ok
    obtain ⟨rfl,rfl⟩ := ok
    exact ⟨rfl,rfl,fun hc => ⟨hc.map _ _ hv,remember_coherent hc d _ (hc.map _ _ hv)⟩⟩
  | none =>
    cases hd : l.spec d with
    | none => simp [fromMap,hv,hd,lookup,Bind.bind,Except.bind] at ok
    | some sp =>
      simp [fromMap,hv,hd,lookup,Bind.bind,Except.bind,Pure.pure,Except.pure] at ok
      obtain ⟨rfl,rfl⟩ := ok
      exact ⟨rfl,rfl,fun hc => ⟨rfl,remember_coherent hc d _ rfl⟩⟩

theorem read_facts {l s d m t} (ok : read l s d = .ok (m,t)) : ReadFacts s d m t := by
  cases hs : s.lastMint with
  | none => exact fromMap_facts (by simpa [read,hs] using ok)
  | some slot =>
    rcases slot with ⟨id,x⟩
    by_cases same : id = d
    · subst id
      simp [read,hs] at ok
      obtain ⟨rfl,rfl⟩ := ok
      have hl : (promote s d x).lastMint = some (d,x) := by
        cases h : s.mintCache d <;> simpa [promote,h] using hs
      have hd : (promote s d x).mintability = s.mintability := by cases h : s.mintCache d <;> simp [promote,h]
      exact ⟨hd,hl,fun hc => ⟨hc.slot _ _ hs,promote_coherent hc d _ (hc.slot _ _ hs)⟩⟩
    · exact fromMap_facts (by simpa [read,hs,same] using ok)

/-- Coherent input makes the cache decision agree with the actual definition. A finite
successful use decrements the token count and simultaneously refreshes both cache entries. -/
theorem checked {l s d t} (ok : checkMint l s d = .ok t) (hc : Coherent s) :
    Coherent t ∧ ∀ j, remaining (s.mintability d) = some j →
      ∃ i, remaining (t.mintability d) = some i ∧ j = i+1 := by
  cases hr : read l s d with
  | error e => simp [checkMint,hr,Bind.bind,Except.bind] at ok
  | ok p =>
    rcases p with ⟨cached,u⟩
    obtain ⟨world,_,agree⟩ := read_facts hr
    obtain ⟨he,hu⟩ := agree hc
    cases cached with
    | infinitely =>
      simp [checkMint,hr,Bind.bind,Except.bind,Pure.pure,Except.pure] at ok
      subst t
      exact ⟨hu,by simp [he,remaining]⟩
    | never => simp [checkMint,hr,Bind.bind,Except.bind,throw] at ok
    | once | limited _ =>
      cases hd : l.spec d with
      | none => simp [checkMint,hr,hd,lookup,Bind.bind,Except.bind] at ok
      | some sp =>
        cases hx : consume (u.mintability d) with
        | error e => simp [checkMint,hr,hd,lookup,hx,Bind.bind,Except.bind] at ok
        | ok next =>
          simp [checkMint,hr,hd,lookup,hx,Bind.bind,Except.bind,Pure.pure,Except.pure] at ok
          subst t
          refine ⟨store_coherent hu d next,fun j hj => ?_⟩
          simpa [store,replace] using mintability_consumed hx (show remaining (u.mintability d) = some j by rw [world]; exact hj)

inductive History (l : Ledger) : State → Prop where
  | empty (s) (hm : ∀ k, s.mintCache k = none) (hl : s.lastMint = none) : History l s
  | lookup (history : History l s) (h : read l s d = .ok (m,t)) : History l t
  | mint (history : History l s) (h : checkMint l s d = .ok t) : History l t

theorem reachable_coherent {l s} (h : History l s) : Coherent s := by
  induction h with
  | empty s hm hl => exact empty_coherent s hm hl
  | lookup _ hr ih => exact ((read_facts hr).2.2 ih).2
  | mint _ hm ih => exact (checked hm ih).1

end Iroha.Isi.Asset.Numeric.MintCache
