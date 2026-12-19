import Iroha.Isi.Finance.OracleAggregate
import Iroha.Isi.Finance.OracleFeeRegistry

/-! Observation admission and validation-fee reference capture. The signed body, excluding
the signature itself, forms the verifier's input. An invalid signature always rejects the
overlay, including any attempted bad-signature penalty. The fee lookup accepts structurally
restored Parliament attempts as described by OracleFeeRegistry. -/
namespace Iroha.Isi.Finance.Oracle
open Iroha.Isi.Asset
open Money (Observation Window WindowKey)

structure FullState extends toMoney : Money.State where
  fees : Fee.State

def moneyLens : Lens FullState Money.State where
  get := FullState.toMoney
  put s m := {s with toMoney := m}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

structure ObservationCrypto where
  singleKey : AccountId → Option (List UInt8)
  /-- Signed observation with the signature field cleared to encode only the observation body. -/
  verify : List UInt8 → List UInt8 → Observation → Bool

def observationKey (o : Observation) : WindowKey := ⟨o.feed,o.version,o.slot,o.request⟩

def currentWindow (s : FullState) (o : Observation) : Window :=
  (s.windows (observationKey o)).getD ⟨o.version,o.request,o.slot,[]⟩

def pushable (f : Feed) (w : Window) (o : Observation) : Bool :=
  Money.matchesMeta f o && o.slot == w.slot && o.request == w.request && o.version == w.version &&
  w.observations.length < f.maxObservers.toNat &&
  !(w.observations.any fun row => row.1 == o.provider)

def pushed (w : Window) (o : Observation) : Window :=
  {w with observations := ((o.provider,o) :: w.observations).mergeSort (fun l r => l.1.id ≤ r.1.id)}

def retainedReference (c : Fee.Codec) (w : World FullState) (o : Observation) :
    Except Err (Option (String × List UInt8)) := do
  let some b ← Fee.active c w.fam.fees w.ledger w.fam.numeric.routing.restricted w.fam.height | return none
  if o.feed != b.feed || o.version != b.version || !b.providers.contains o.provider then return none
  let some t := o.timestamp | return none
  if t > w.fam.now || w.fam.now.toNat - t.toNat > b.maxAge.toNat then return none
  let bytes ← lookup (c.recordBytes o w.fam.height w.fam.now) .malformed
  check (bytes.length ≤ 16384) .malformed
  let k ← lookup (c.rewardKey b.custody o.provider) .malformed
  -- The Oracle/ leaf is outside the six prefixes retained in the retirement journal.
  return some (k,bytes)

def afterObservation (s : FullState) (win : Window) (o : Observation) (ref : Option (String × List UInt8)) : FullState :=
  let fees := match ref with
    | none => s.fees
    | some (k,bs) => {s.fees with smartContracts := put s.fees.smartContracts k (some bs)}
  {s with fees, windows := put s.windows (observationKey o) (some (pushed win o))}

/-- Run the successful trial on the overlay; a failed trial also returns the signature error.
Both paths discard the entire overlay. The trace projection omits a rejected trial's prefix. -/
def abortTrial (p : Prog FullState Unit) : Prog FullState Unit := do
  let w ← view
  match p.run w with
  | .ok _ => p; fail .verification
  | .error _ => fail .verification

theorem abortTrial_refuses (p : Prog FullState Unit) (w : World FullState) :
    (abortTrial p).run w = .error .verification := by
  unfold abortTrial
  simp only [run_bind, run_view]
  cases h : p.run w with
  | error e => rfl
  | ok m => obtain ⟨u,v⟩ := m; simp [h]

theorem abortTrial_within (p : Prog FullState Unit) (hp : p.Within c) : (abortTrial p).Within c := by
  unfold abortTrial; effects [hp]

def Observe.exec (c : Money.Codec) (crypto : ObservationCrypto) (fees : Fee.Codec)
    (a : AccountId) (o : Observation) : Prog FullState Unit := do
  require (o.provider == a) .unauthorized
  let w ← view
  let f ← expect (w.fam.feeds o.feed) .notFound
  require (f.providers.contains o.provider) .unauthorized
  require (Money.freshWindow w.fam.toState f o.slot o.request) .policy
  let key ← expect (crypto.singleKey o.provider) .unauthorized
  if crypto.verify key o.signature {o with signature := []} then
    let win := currentWindow w.fam o
    require (pushable f win o) .policy
    let ref ← readResult (retainedReference fees w o)
    setFam (afterObservation w.fam win o ref)
  else
    abortTrial ((Money.economicsLeg c ⟨o.feed,f.version,o.slot,o.request⟩ o.provider
      .badSignature w.fam.economics.error).lift moneyLens)

private theorem branch_ok {b : Bool} {p trial : Prog FullState Unit} {w w'} :
    (if b then p else abortTrial trial).run w = .ok ((),w') ↔ b ∧ p.run w = .ok ((),w') := by
  cases b <;> simp [abortTrial_refuses]

theorem Observe.ok_iff (c crypto fees a o w w') :
    (Observe.exec c crypto fees a o).run w = .ok ((),w') ↔
    o.provider = a ∧ ∃ f, w.fam.feeds o.feed = some f ∧ f.providers.contains o.provider ∧
      Money.freshWindow w.fam.toState f o.slot o.request ∧
      ∃ key, crypto.singleKey o.provider = some key ∧ crypto.verify key o.signature {o with signature := []} ∧
        pushable f (currentWindow w.fam o) o ∧ ∃ ref, retainedReference fees w o = .ok ref ∧
          w' = {w with fam := afterObservation w.fam (currentWindow w.fam o) o ref} := by
  isi_ok [Observe.exec, branch_ok, readResult_ok]

theorem Observe.within (c crypto fees a o) : (Observe.exec c crypto fees a o).Within Effects.transfers := by
  unfold Observe.exec
  effects [readResult_within, abortTrial_within, Prog.Within.lift moneyLens, Money.economicsLeg_within]

theorem Observe.authority {c crypto fees a o w w'} (h : (Observe.exec c crypto fees a o).run w = .ok ((),w')) :
    o.provider = a ∧ ∃ f key, w.fam.feeds o.feed = some f ∧ a ∈ f.providers ∧
      crypto.singleKey a = some key ∧ crypto.verify key o.signature {o with signature := []} := by
  obtain ⟨rfl,f,hf,ha,_,key,hk,hv,_⟩ := (ok_iff ..).1 h
  exact ⟨rfl,f,key,hf,by simpa using ha,hk,hv⟩

theorem Observe.conservation {c crypto fees a o w w'} (h : (Observe.exec c crypto fees a o).run w = .ok ((),w')) :
    w'.ledger = w.ledger := by
  obtain ⟨_,_,_,_,_,_,_,_,_,_,_,rfl⟩ := (ok_iff ..).1 h
  rfl

theorem Observe.unique_provider {c crypto fees a o w w'} (h : (Observe.exec c crypto fees a o).run w = .ok ((),w')) :
    ∀ old ∈ (currentWindow w.fam o).observations, old.1 ≠ o.provider := by
  obtain ⟨_,_,_,_,_,_,_,_,hp,_⟩ := (ok_iff ..).1 h
  simp [pushable, Bool.and_eq_true] at hp
  rintro ⟨a, b⟩ hm
  exact hp.2 a b hm

theorem Observe.no_replay {c crypto fees a o w w'} (h : (Observe.exec c crypto fees a o).run w = .ok ((),w'))
    (a' w'') : (Observe.exec c crypto fees a' o).run w' ≠ .ok ((),w'') := by
  obtain ⟨_,_,_,_,_,_,_,_,_,ref,_,rfl⟩ := (ok_iff ..).1 h
  intro h'
  have hn := unique_provider h' (o.provider,o)
  apply hn _ rfl
  simp [currentWindow, afterObservation, pushed]

end Iroha.Isi.Finance.Oracle
