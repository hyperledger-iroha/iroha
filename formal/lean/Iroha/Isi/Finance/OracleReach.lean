import Iroha.Isi.Finance.OracleObservationVariants
import Iroha.Isi.Finance.OracleDisputes
import Iroha.Isi.Finance.OracleAttest
import Iroha.Isi.Finance.OracleBindings
import Iroha.Isi.Finance.OracleGovernance

/-! Across all eleven oracle ISIs, every reachable observation window is keyed by the actual
provider and admits at most one row per provider. No assumption about honest submissions,
vote order or monetary configuration enters the induction. -/
namespace Iroha.Isi.Finance.Oracle
open Money (Window WindowKey)

def SoundWindows (rows : Table WindowKey Window) : Prop :=
  ∀ k win, rows k = some win → (win.observations.map Prod.fst).Nodup ∧
    ∀ row ∈ win.observations, row.1 = row.2.provider

private def Stable (p : Prog Money.State α) : Prop :=
  ∀ {w w' u}, p.run w = .ok (u,w') → w'.fam.windows = w.fam.windows

private theorem numericFrame (p : Prog Iroha.Isi.Asset.Numeric.State α) : Stable (p.lift Money.numLens) := by
  intro w w' u h
  rw [Prog.run_lift] at h
  split at h <;> cases h
  rfl

private theorem administrativeFrame (p : Prog State α) : Stable (p.lift Money.oracleLens) := by
  intro w w' u h
  rw [Prog.run_lift] at h
  split at h <;> cases h
  rfl

private theorem exUnit (p : Unit → Prop) : (∃ u, p u) ↔ p () :=
  ⟨fun ⟨(),h⟩ => h, fun h => ⟨(),h⟩⟩

private theorem economicsFrame (c k a cls q) : Stable (Money.economicsLeg c k a cls q) := by
  intro w w' u h
  cases u
  by_cases z : q = 0
  · simp [Money.economicsLeg,z] at h; cases h; rfl
  · cases eq : cls == Money.Class.inlier <;>
      simp only [Money.economicsLeg, z, if_false, eq, Bool.false_eq_true, if_true, exUnit,
        bind_ok_iff, pure_ok_iff, view_ok_iff, require_ok_iff, modifyFam_ok_iff,
        exists_and_left, exists_eq_left,
        and_assoc, true_and, exists_const] at h <;>
      obtain ⟨_, _, m, hm, rfl⟩ := h <;>
      exact numericFrame _ (w' := m) hm

private theorem chargesFrame (c k s f os out) : Stable (Money.chargeAll c k s f os out) := by
  suffices seqFrame : ∀ ps : List (Prog Money.State Unit), (∀ p ∈ ps, Stable p) → Stable (seq ps) by
    apply seqFrame
    intro p hp
    obtain ⟨⟨a,cls⟩,_,rfl⟩ := List.mem_map.mp hp
    exact economicsFrame c k a cls (Money.price s.economics cls)
  intro ps
  induction ps with
  | nil => intro _ w w' u h; cases h; rfl
  | cons p ps ih =>
    intro hs w w' u h
    obtain ⟨a, m, hp, hrest⟩ := bind_ok_iff.mp (show (p >>= fun _ => seq ps).run w = _ from h)
    exact (ih (fun z hz => hs z (List.mem_cons_of_mem _ hz)) hrest).trans (hs p List.mem_cons_self hp)

private theorem escrowFrame (c d t q) : Stable (Money.escrow c d t q) := by
  intro w w' u h
  simp only [Money.escrow, bind_ok_iff, view_ok_iff, expect_ok_iff, require_ok_iff,
    exists_and_left, exists_eq_left, and_assoc, exists_const] at h
  obtain ⟨_,_,_,_,hm⟩ := h
  exact numericFrame _ hm

private theorem bindStable {p : Prog Money.State α} {f : α → Prog Money.State β} :
    Stable p → (∀ a, Stable (f a)) → Stable (p >>= f) := by
  intro hp hf w w' u h
  obtain ⟨a,m,h₁,h₂⟩ := bind_ok_iff.mp h
  exact (hf a h₂).trans (hp h₁)

private theorem resolutionFrame (c s f d r) : Stable (Money.resolveLegs c s f d r) := by
  cases r with
  | upheld =>
    exact bindStable (economicsFrame c ⟨d.feed,f.version,d.slot,d.request⟩ d.target .dispute s.economics.outlier) (fun _ => bindStable (escrowFrame c d (Money.key d.challenger s.economics.bondAsset) d.bond)
      (fun _ => escrowFrame c d (Money.key d.challenger s.economics.bondAsset) s.economics.disputeReward))
  | reduced => exact bindStable (economicsFrame c ⟨d.feed,f.version,d.slot,d.request⟩ d.target .dispute s.economics.error) (fun _ => escrowFrame c d (Money.key d.challenger s.economics.bondAsset) d.bond)
  | frivolous => exact escrowFrame c d (Money.key d.target s.economics.bondAsset) s.economics.frivolous


private theorem openFrame (c a x) : Stable (Money.Open.exec c a x) := by
  intro w w' u h
  cases u
  obtain ⟨_,_,_,_,_,m,hm,rfl⟩ := (Money.Open.ok_iff ..).1 h
  exact numericFrame _ (w' := m) hm

private theorem resolveFrame (r c a id) : Stable (Money.Resolve.exec r c a id) := by
  intro w w' u h
  cases u
  obtain ⟨_,d,_,_,f,_,m,hm,rfl⟩ := (Money.Resolve.ok_iff ..).1 h
  exact resolutionFrame c w.fam f d r (w' := m) hm

private theorem aggregatePreserves {mode c a x w w'} (h : (Money.Aggregate.exec mode c a x).run w = .ok ((),w'))
    (hw : SoundWindows w.fam.windows) : SoundWindows w'.fam.windows := by
  obtain ⟨f,_,_,_,win,_,out,_,m,hm,rfl⟩ := (Money.Aggregate.ok_iff ..).1 h
  change SoundWindows m.fam.windows
  rw [chargesFrame _ _ _ _ _ _ hm]
  intro key row hrow
  by_cases he : key = ⟨x.feed,f.version,x.slot,x.request⟩
  · simp [Money.removeWindow, put, he] at hrow
  · apply hw key row
    simpa [Money.removeWindow, put, he] using hrow

private theorem observePreserves {c sig fee a o w w'} (h : (Observe.exec c sig fee a o).run w = .ok ((),w'))
    (hw : SoundWindows w.fam.windows) : SoundWindows w'.fam.windows := by
  have unique := Observe.unique_provider h
  obtain ⟨_,_,_,_,_,_,_,_,_,ref,_,rfl⟩ := (Observe.ok_iff ..).1 h
  intro k row hk
  by_cases eq : k = observationKey o
  · subst k
    simp only [afterObservation, put_self, Option.some.injEq] at hk
    subst row
    let rows := (currentWindow w.fam o).observations
    have old : (rows.map Prod.fst).Nodup ∧ ∀ r ∈ rows, r.1 = r.2.provider := by
      cases he : w.fam.windows (observationKey o) with
      | none => simp [rows,currentWindow,he]
      | some prev => simpa [rows,currentWindow,he] using hw _ prev he
    have hn : o.provider ∉ rows.map Prod.fst := by
      intro mem
      obtain ⟨r,hr,eq⟩ := List.mem_map.mp mem
      exact unique r hr eq
    constructor
    · exact (List.Perm.map _ (List.mergeSort_perm _ _).symm).nodup
        (List.nodup_cons.mpr ⟨hn,old.1⟩)
    · intro r hr
      simp [pushed] at hr
      rcases hr with rfl | hm
      · rfl
      · exact old.2 r hm
  · exact hw k row (by simpa [afterObservation,put,eq] using hk)

/-- Each constructor dispatches one assigned wire ID, including every dispute outcome. -/
inductive Command where
  | register (a : AccountId) (f : Feed)
  | submit (a : AccountId) (o : Money.Observation)
  | aggregate (a : AccountId) (x : Money.Aggregate)
  | openDispute (a : AccountId) (x : Money.OpenArgs)
  | resolve (r : Money.ResultKind) (a : AccountId) (id : UInt64)
  | propose (a : AccountId) (x : Proposed)
  | vote (a : AccountId) (x : Vote)
  | rollback (a : AccountId) (id : Digest) (stage : Option Stage) (why : String)
  | attest (a : AccountId) (x : Attestation)
  | record (a : AccountId) (feed : String) (b : Binding)
  | revoke (a : AccountId) (d : Digest)

structure Environment where
  money : Money.Codec
  observation : ObservationCrypto
  fee : Fee.Codec
  attestation : AttestationCodec
  checkedOverflow : Bool

def lifted (p : Prog State Unit) : Prog FullState Unit := (p.lift Money.oracleLens).lift moneyLens

def Command.exec (e : Environment) : Command → Prog FullState Unit
  | .register a f => lifted (Register.exec a f)
  | .submit a o => Observe.exec e.money e.observation e.fee a o
  | .aggregate a x => (Money.Aggregate.exec e.checkedOverflow e.money a x).lift moneyLens
  | .openDispute a x => (Money.Open.exec e.money a x).lift moneyLens
  | .resolve r a id => (Money.Resolve.exec r e.money a id).lift moneyLens
  | .propose a p => lifted (Propose.exec a p)
  | .vote a x => lifted (Vote.exec a x)
  | .rollback a id stage why => lifted (Rollback.exec a id stage why)
  | .attest a x => lifted (Attest.exec e.attestation a x)
  | .record a f b => lifted (RecordBinding.exec a f b)
  | .revoke a d => lifted (RevokeBinding.exec a d)

private theorem liftPreserves {p : Prog Money.State Unit}
    (hp : ∀ {w w'}, p.run w = .ok ((),w') → SoundWindows w.fam.windows → SoundWindows w'.fam.windows)
    {w w'} (h : (p.lift moneyLens).run w = .ok ((),w')) :
    SoundWindows w.fam.windows → SoundWindows w'.fam.windows := by
  rw [Prog.run_lift] at h
  split at h
  · cases h
  · rename_i a m hm
    cases a; cases h
    exact hp hm

private theorem stablePreserves {p : Prog Money.State Unit} (hp : Stable p) {w w'}
    (h : p.run w = .ok ((),w')) (hs : SoundWindows w.fam.windows) : SoundWindows w'.fam.windows := by
  rw [hp h]; exact hs

theorem Command.preserves {e cmd w w'} (h : (Command.exec e cmd).run w = .ok ((),w')) :
    SoundWindows w.fam.windows → SoundWindows w'.fam.windows := by
  cases cmd with
  | submit a o => exact observePreserves h
  | aggregate a x => exact liftPreserves (fun h => aggregatePreserves h) h
  | openDispute a x => exact liftPreserves (stablePreserves (openFrame e.money a x)) h
  | resolve r a id => exact liftPreserves (stablePreserves (resolveFrame r e.money a id)) h
  | _ => exact liftPreserves (stablePreserves (administrativeFrame _)) h

inductive Step (e : Environment) (w : World FullState) : World FullState → Prop
  | apply (cmd : Command) {w'} : (Command.exec e cmd).run w = .ok ((),w') → Step e w w'

inductive Reach (e : Environment) (start : World FullState) : World FullState → Prop
  | initial : Reach e start start
  | next {w w'} : Reach e start w → Step e w w' → Reach e start w'

theorem reachable_windows_sound {e start w} (h : Reach e start w) (initial : SoundWindows start.fam.windows) :
    SoundWindows w.fam.windows := by
  induction h with
  | initial => exact initial
  | next _ step ih =>
    cases step with
    | apply cmd run => exact Command.preserves run ih

end Iroha.Isi.Finance.Oracle
