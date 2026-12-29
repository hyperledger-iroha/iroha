import FastpqCaptureArchive

/-! A finite ledger can build a capture without externally supplied
ranks or reverse-index answers. Keep a superset of candidate balances
and read physical presence at the time of each query. Distinct keys
get distinct ranks. Only grouping and order within a key matter to the
projection theorem, not the relative order of unrelated keys.
The generator checks canonical encodings before exporting the snapshot.
TODO: connect the original inventory and callback actions to native State. -/
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture.rs::fn quantity_post_checks(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture.rs::fn quantity_pre_state_matches(
namespace Fastpq.Security.CaptureProducer
open CaptureLedger (World Mutation observe mutate)
open CaptureStamp (Saved start)
open CaptureBatch (Batch)
open CaptureArchive (Sound Snapshot drive)
open GrantLookup (Key)
open EffectContext (Context)
open WritePermits (WorldKey)
open TransferWire (Definition)
set_option maxHeartbeats 1800000
set_option maxRecDepth 8192

/-- A namespace tag and a lossless encoding suffice. The all-zero token
only distinguishes key classes internally. It never enters a tape. -/
def port : WorldKey → FundedKey.Port
  | .balance k => .balance (Vector.replicate 32 0) k
  | .supply d => .supply ⟨d,Vector.replicate 32 0⟩
  | .retire a => .lifecycle a

def rank (k : WorldKey) := StatementBinding.name (FundedKey.encode (port k))

theorem exact_rank : Function.Injective rank := by
  intro a b eq
  have h := FundedKey.encode_eq.mp (StatementBinding.name_eq eq)
  cases a <;> cases b <;> simp_all [port]

def Covers (ks : List Key) (w : World) :=
  ∀ k, k ∉ ks → w.balances k = none

def inventory (ks : List Key) (w : World) : World :=
  {w with balances := fun k => if k ∈ ks then w.balances k else none}

theorem covered (ks : List Key) (w : World) : Covers ks (inventory ks w) := by
  intro k h
  simp [inventory,h]

theorem complete {ks w} (h : Covers ks w) : inventory ks w = w := by
  have eq : (inventory ks w).balances = w.balances := by
    funext k
    by_cases mem : k ∈ ks
    · simp [inventory,mem]
    · simp [inventory,mem,h k mem]
  unfold inventory at eq ⊢
  change (fun k => if k ∈ ks then w.balances k else none) = w.balances at eq
  rw [eq]

def empty (ks : List Key) (w : World) (d : Definition) :=
  ks.all fun k => decide (k.definition ≠ d) || (w.balances k).isNone

theorem empty_iff {ks w d} (h : Covers ks w) :
    empty ks w d = true ↔ CaptureEffects.Empty w d := by
  rw [empty,List.all_eq_true]
  constructor
  · intro ok k defn
    by_cases mem : k ∈ ks
    · simpa [defn] using ok k mem
    · exact h k mem
  · intro all k _
    by_cases defn : k.definition = d
    · simp [all k defn]
    · simp [defn]

def includeKey (ks : List Key) : Mutation → List Key
  | .balance k _ => k::ks
  | _ => ks

def update (ks : List Key) (xs : List (Mutation × Bool)) :=
  xs.foldl (fun acc x => includeKey acc x.1) ks

theorem changed {ks w u m r} (h : Covers ks w) (one : mutate w m = some (r,u)) :
    Covers (includeKey ks m) u := by
  cases m with
  | balance a after =>
    cases one
    intro k absent
    simp only [includeKey,List.mem_cons,not_or] at absent
    simp [CaptureLedger.set,absent.1,h k absent.2]
  | supply d a =>
    simp only [mutate] at one
    split at one <;> cases one
    exact h
  | retire d =>
    simp only [mutate] at one
    split at one <;> cases one
    exact h

theorem maintained {ks w xs events v} (h : Covers ks w) (run : observe w xs = some (events,v)) :
    Covers (update ks xs) v := by
  induction xs generalizing ks w events with
  | nil => cases run; exact h
  | cons a xs ih =>
    obtain ⟨m,ack⟩ := a
    rw [observe] at run
    obtain ⟨⟨r,u⟩,one,rest⟩ := Option.bind_eq_some_iff.mp run
    obtain ⟨⟨tail,z⟩,more,last⟩ := Option.bind_eq_some_iff.mp rest
    cases last
    exact ih (changed h one) more

structure Input where
  source : CaptureStamp.Source
  actions : List (Mutation × Bool)
  removal : Option (Key × Nat)
  scope : CaptureScope.Input

def strip (b : Batch) : Input := ⟨b.source,b.actions,b.removal,b.scope⟩

def batch (ks : List Key) (w v : World) (i : Input) : Batch :=
  ⟨i.source,i.actions,i.removal,rank,i.scope,empty ks w,empty (update ks i.actions) v⟩

theorem indexed {ks w v events i} (h : Covers ks w)
    (run : observe w i.actions = some (events,v)) :
    CaptureBatch.Sound (batch ks w v i) w := by
  refine ⟨exact_rank,?_⟩
  intro xs u ok
  obtain ⟨rfl,rfl⟩ := Prod.mk.inj (Option.some.inj (run.symm.trans ok))
  exact fun _ test => (empty_iff (maintained h run)).mp test

def prepare (c : Context) (ks : List Key) (s : Saved) : List Input → Option (List Batch × Saved)
  | [] => some ([],s)
  | i::is => do
    let (_,v) ← observe s.ledger i.actions
    let b := batch ks s.ledger v i
    let m ← CaptureBatch.apply c s b
    let (bs,z) ← prepare c (update ks i.actions) m is
    return (b::bs,z)

theorem endpoint {c s b m} (ok : CaptureBatch.apply c s b = some m) :
    ∃ obs, observe s.ledger b.actions = some (obs,m.ledger) := by
  simp only [CaptureBatch.apply] at ok
  split at ok
  · contradiction
  obtain ⟨rs,_,h⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨⟨obs,v⟩,seen,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨next,nextOk,h⟩ := Option.bind_eq_some_iff.mp h
  split at h
  · cases h
    unfold CaptureStamp.extend at nextOk
    obtain ⟨j,_,eq⟩ := Option.bind_eq_some_iff.mp nextOk
    cases eq
    exact ⟨obs,seen⟩
  · contradiction

theorem generated {ks c s is bs z} (h : Covers ks s.ledger) (ok : prepare c ks s is = some (bs,z)) :
    bs.map strip = is ∧ drive c s bs = some z ∧ Sound c s bs := by
  induction is generalizing s ks bs with
  | nil => cases ok; exact ⟨rfl,rfl,trivial⟩
  | cons i is ih =>
    rw [prepare] at ok
    obtain ⟨⟨events,v⟩,run,rest⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨m,app,tail⟩ := Option.bind_eq_some_iff.mp rest
    obtain ⟨⟨ys,u⟩,more,last⟩ := Option.bind_eq_some_iff.mp tail
    cases last
    obtain ⟨_,endOk⟩ := endpoint app
    obtain ⟨eq,fin,good⟩ := ih (maintained h endOk) more
    refine ⟨?_,Option.bind_eq_some_iff.mpr ⟨m,app,fin⟩,indexed h run,?_⟩
    · rw [List.map_cons,eq]; rfl
    · intro m' other
      cases Option.some.inj (app.symm.trans other)
      exact good

/- Construct the input of the archive theorem from a complete opening
inventory and the recorded callback inputs alone. The output retains
the inputs, in order, even if two adjacent operations are identical. -/
variable {α : Type} {view : α → World}

structure Certified (view : α → World) (c : Context) (a : α) (seed : Bool)
    (xs : List Input) where
  packet : Snapshot α view
  context : packet.context = c
  opening : packet.initial = a
  explicitEmpty : packet.explicitEmpty = seed
  sequence : packet.batches.map strip = xs

def certify (c : Context) (a : α) (seed : Bool) (xs : List Input) {ks : List Key}
    (full : Covers ks (view a)) : Option (Certified view c a seed xs) :=
  match eq : prepare c ks (start c (view a) seed) xs with
  | none => none
  | some (bs,z) =>
    if typed : EffectTape.Valid ⟨c,z.effects⟩ then
      let made := generated full eq
      some ⟨⟨c,a,seed,bs,z,made.2.1,made.2.2,typed⟩,rfl,rfl,rfl,made.1⟩
    else none

theorem certify_iff {c a seed xs ks} (full : Covers ks (view a)) :
    (certify c a seed xs full).isSome = true ↔
      ∃ bs z, prepare c ks (start c (view a) seed) xs = some (bs,z) ∧
        EffectTape.Valid ⟨c,z.effects⟩ := by
  unfold certify
  split
  · rename_i failed
    simp [failed]
  · rename_i bs z ran
    split
    · rename_i valid
      exact ⟨fun _ => ⟨bs,z,ran,valid⟩,fun _ => rfl⟩
    · rename_i bad
      constructor
      · intro impossible; contradiction
      · rintro ⟨_,_,other,valid⟩
        cases Option.some.inj (ran.symm.trans other)
        exact (bad valid).elim

theorem committed {c a seed xs} (cert : Certified view c a seed xs) :
    CaptureArchive.Steps c (start c (view a) seed) cert.packet.batches cert.packet.finalState ∧
    CaptureStamp.aligned c cert.packet.finalState ∧
    CaptureTrace.History (view a) cert.packet.finalState.effects cert.packet.finalState.ledger := by
  have valid := CaptureArchive.checked (CaptureStamp.empty _ _ _) (.nil _)
    cert.packet.sound cert.packet.passed
  rw [cert.context,cert.opening,cert.explicitEmpty] at valid
  exact valid

end Fastpq.Security.CaptureProducer
