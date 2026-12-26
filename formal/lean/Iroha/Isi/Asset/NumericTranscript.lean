import Iroha.Isi.Asset.NumericTranscriptQuota
import Iroha.Isi.Asset.ControlsSettle

/-! Exact order of fee transcript flush, principal quota reservation, nested movement and final
staging. Physical allocator refusals and poisoned disposable overlays are represented by
failure without a successor. The speculative process-local execution witness is omitted from
World; it is overwritten from the finalized transcript map. -/
namespace Iroha.Isi.Asset.Transcript

structure Original where
  call : Nat
  lane : Option Nat
  space : DataSpaceId

structure Origin where
  network : Nat
  height : Nat
  lane : Option (Nat × Nat)
  space : DataSpaceId
  protocol : Bool
  deriving DecidableEq

structure Capture where
  origin : Origin
  fragment : Nat

inductive Accumulator where
  | healthy (sealed : Bool) (sources : Nat → Option Capture)
  | failed

structure State where
  codec : Codec
  call : Option Nat
  original : Option Original
  lane : Option Nat
  space : Option DataSpaceId
  laneIncarnation : Nat → Option Nat
  network : Nat
  height : Nat
  fragments : Nat
  quota : Quota
  committed : Nat → List Occurrence
  pending : List Occurrence
  sources : Accumulator

def capture (s : State) (call : Nat) : Except Err Capture := do
  let mut ds := s.space
  if let some original := s.original then
    check (s.call == some original.call)
    check (s.lane == original.lane)
    ds := some original.space
  check (s.call.all (· == call))
  let lane ← s.lane.mapM (fun id => do return (id,← lookup (s.laneIncarnation id) .policy))
  check (s.fragments < 2^64)
  return ⟨⟨s.network,s.height,lane,ds.getD ⟨0⟩,s.call.isNone⟩,s.fragments⟩

def recordSource (call : Nat) (c : Capture) : Accumulator → Accumulator
  | .failed => .failed
  | .healthy true _ => .failed
  | .healthy false sources =>
    match sources call with
    | none => .healthy false (replace sources call (some c))
    | some prev => if prev.origin == c.origin then
        .healthy false (replace sources call (some {c with fragment := min prev.fragment c.fragment}))
      else .failed

abbrev Prepared := Option (Occurrence × Capture)

def stage (s : State) : Prepared → State
  | none => s
  | some (t,c) =>
    {s with pending := s.pending ++ [t], sources := recordSource t.call c s.sources}

def reserveOccurrence (s : State) (c : Capture) (o : Occurrence) : Except Err State := do
  let bundle := s.committed o.call ++ s.pending.filter (·.call == o.call) ++ [o]
  let q ← reserve s.codec s.quota o.call c.origin.protocol bundle
  return {s with quota := q}

def prepare (s : State) (a : AccountId) (call : Nat) (ds : List Delta) : Except Err (State × Prepared) := do
  if ds.isEmpty then return (s,none)
  let t := mkOcc s.codec a call ds
  let c ← capture s call
  let s ← reserveOccurrence s c t
  return (s,some (t,c))

def maintenanceDelta (t : Maintenance.Transcript) : Delta :=
  let unit := Maintenance.minorUnit
  {src := t.source.account, dst := t.treasury, asset := t.source.definition,
   amount := t.amount*unit, srcBefore := t.sourceBefore*unit, srcAfter := (t.sourceBefore-t.amount)*unit,
   dstBefore := t.treasuryBefore*unit, dstAfter := (t.treasuryBefore+t.amount)*unit}

/-- Iroha's prehashed constructor sets the marker on the final byte. -/
def feeIdentity (s : State) (id : Nat) : Nat := s.call.getD (id ||| 1)

def flushState (s : State) (fees : List Maintenance.Transcript) : Except Err State :=
  fees.foldlM (init := s) fun s fee => do
    let (next,occ) ← prepare s fee.treasury (feeIdentity s fee.receiptId) [maintenanceDelta fee]
    return stage next occ

def flush (T : Lens σ State) (M : Lens σ Maintenance.State) : Prog σ Unit := do
  let w ← view
  let m := M.get w.fam
  let s ← readResult (flushState (T.get w.fam) m.transcripts)
  setFam (T.put (M.put w.fam {m with transcripts := []}) s)

theorem flush_ok (T : Lens σ State) (M : Lens σ Maintenance.State) (w w' : World σ) {u : Unit} :
    (flush T M).run w = .ok (u,w') ↔ ∃ s,
    flushState (T.get w.fam) (M.get w.fam).transcripts = .ok s ∧
    w' = {w with fam := T.put (M.put w.fam {(M.get w.fam) with transcripts := []}) s} := by
  isi_ok [flush,readResult_ok]

def prepareState (T : Lens σ State) (a : AccountId) (call : Nat) (ds : List Delta) : Prog σ Prepared := do
  let w ← view
  let (s,t) ← readResult (prepare (T.get w.fam) a call ds)
  setFam (T.put w.fam s)
  return t

def wrap (T : Lens σ State) (M : Lens σ Maintenance.State) (a : AccountId) (call : Nat)
    (ds : List Delta) (body : Prog σ α) : Prog σ α := do
  flush T M
  let occ ← prepareState T a call ds
  let x ← body
  modifyFam (fun f => T.put f (stage (T.get f) occ))
  return x

/-- Order and exact successor for any concrete principal callback, including an FI receipt write. -/
def Wrapped (T : Lens σ State) (M : Lens σ Maintenance.State) (a : AccountId) (call : Nat)
    (ds : List Delta) (body : Prog σ α) (w : World σ) (x : α) (w' : World σ) : Prop :=
  ∃ flushed reserved occ m,
    flushState (T.get w.fam) (M.get w.fam).transcripts = .ok flushed ∧
    let f := T.put (M.put w.fam {(M.get w.fam) with transcripts := []}) flushed
    prepare (T.get f) a call ds = .ok (reserved,occ) ∧
    body.run {w with fam := T.put f reserved} = .ok (x,m) ∧
    w' = {m with fam := T.put m.fam (stage (T.get m.fam) occ)}

theorem prepareState_ok (T : Lens σ State) (a call ds) (w w' : World σ) (o : Prepared) :
    (prepareState T a call ds).run w = .ok (o,w') ↔
    ∃ s, prepare (T.get w.fam) a call ds = .ok (s,o) ∧ w' = {w with fam := T.put w.fam s} := by
  unfold prepareState
  simp only [run_bind,run_view]
  cases hp : prepare (T.get w.fam) a call ds with
  | error e => simp [readResult]
  | ok pair => rcases pair with ⟨s,x⟩; simp [readResult,eq_comm]; grind

theorem wrap_ok (T : Lens σ State) (M : Lens σ Maintenance.State) (a call ds) (body : Prog σ α)
    (w w' : World σ) (x : α) :
    (wrap T M a call ds body).run w = .ok (x,w') ↔ Wrapped T M a call ds body w x w' := by
  isi_ok [wrap,flush_ok,prepareState_ok,Wrapped]
  grind

theorem flush_within (T : Lens σ State) (M : Lens σ Maintenance.State)
    (c : Effects) (hf : c.fam = true) : (flush T M).Within c := by
  unfold flush
  effects [readResult_within,Prog.Within.setFam hf]

theorem wrap_within (T : Lens σ State) (M : Lens σ Maintenance.State) (a call ds) (body : Prog σ α)
    (c : Effects) (hf : c.fam = true) (hb : body.Within c) : (wrap T M a call ds body).Within c := by
  unfold wrap prepareState
  effects [flush_within T M c hf,readResult_within,Prog.Within.setFam hf,Prog.Within.modifyFam hf,hb]

end Iroha.Isi.Asset.Transcript
