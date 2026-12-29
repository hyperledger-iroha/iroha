import FastpqIteratorBatch
import FastpqIteratorLayout
import FastpqIteratorSource
import FastpqLedgerReveal

/-! Specialize a successful modeled loop to the source iterator and the
earlier sealed-reveal rule. Each successful release of a signed replay
alias from a retained record rules out a second admission. -/
namespace Fastpq.Security.IteratorOrigin
open FieldRealization FixedAirInputs
open IteratorAdmission (prepare memory)
open LedgerHistory (Carrier Block signed)
open SourceAdmission (Hash)
open NoritoProof (Bytes)
set_option maxRecDepth 16384
set_option maxHeartbeats 700000

theorem source {u t} (pre : prepare u = some t) :
    IteratorSource.registers (memory u t.wire) u.layout.outer u.position = some t.args := by
  have storage := IteratorAdmission.stored pre
  rw [← IteratorSource.registers_eq storage.array storage.valid]
  exact ((IteratorAdmission.prepared ..).mp pre).2.2

theorem available {r policy limits count bytes w}
    (ok : IteratorWire.preflight r policy limits count bytes = some w)
    (fits : IteratorLayout.Fits limits) (m : ReturnBytes.Memory) (i : Nat) :
    let a := IteratorLayout.arena w.frames
    let heap := IteratorMemory.install m a w.frames limits
    (IteratorSource.registers heap a.outer i).isSome = true ↔ i < count := by
  have st := IteratorLayout.recovered m ok fits
  obtain ⟨_,_,_,_,_,_,_,_,size,_⟩ := (IteratorWire.admitted ..).mp ok
  constructor
  · intro live
    obtain ⟨x,h⟩ := Option.isSome_iff_exists.mp live
    rw [← size]
    exact (IteratorSource.position st h).1
  · intro lt
    have inside : i < w.frames.length := by rw [size];exact lt
    obtain ⟨x,get,_⟩ := IteratorFrames.supplied_at st (List.getElem?_eq_getElem inside)
    rw [IteratorSource.registers_eq st.array st.valid] at get
    exact Option.isSome_iff_exists.mpr ⟨x,get⟩

/-- The history constructor consumes canonical signed wires and checks
the reveal against the record for that publication height. A refused
decode or an interrupted record lookup stops construction. -/
inductive Entry where
  | external (wire : Bytes)
  | commitment (outer : Hash)
  | reveal (x : LedgerReveal.Input) (read : LedgerReveal.Lookup)
  | ballot (outer : Hash)

def read (height : UInt64) : Entry → Option Carrier
  | .external wire => (SignedWire.decode wire).map fun e => .external e.payload
  | .commitment h => some (.commitment h)
  | .reveal x rec => LedgerReveal.project x height rec
  | .ballot h => some (.ballot h)

structure Publication where
  height : UInt64
  replace : Bool
  hash : Hash
  entries : List Entry

def translate (a : Publication) : Option LedgerReplay.Action := do
  let entries ← a.entries.mapM (read a.height)
  return ⟨a.replace,a.height,⟨a.hash,entries⟩⟩

def run (actions : List Publication) := (actions.mapM translate).bind LedgerSource.replay

private theorem mapped {α β : Type} {xs : List α} {f : α → Option β} {ys : List β}
    (ok : xs.mapM f = some ys) {x} (mem : x ∈ xs) : ∃ y ∈ ys, f x = some y := by
  induction xs generalizing ys with
  | nil => cases mem
  | cons z zs ih =>
    rw [List.mapM_cons] at ok
    obtain ⟨a,step,more⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨bs,tail,eq⟩ := Option.bind_eq_some_iff.mp more
    cases eq
    rcases List.mem_cons.mp mem with rfl|m
    · exact ⟨a,.head _,step⟩
    · obtain ⟨b,hb,t⟩ := ih tail m
      exact ⟨b,.tail _ hb,t⟩

theorem alias {a act x rec} (ok : translate a = some act)
    (mem : Entry.reveal x rec ∈ a.entries)
    {e p r} (wire : SignedWire.decode x.wire = some e) (payload : PayloadWire.parse e.payload = some p)
    (record : rec = .found r .ready) (eligible : LedgerReveal.eligible a.height r p)
    (computed : LedgerReveal.compute r.network x.wire x.salt r.deadline = r.commitment)
    (same : r.commitment = x.commitment) : signed e.payload ∈ LedgerHistory.keys act.block := by
  obtain ⟨ys,readAll,eq⟩ := Option.bind_eq_some_iff.mp ok
  cases eq
  obtain ⟨y,hy,stage⟩ := mapped readAll mem
  have hit := (LedgerReveal.alias_iff x a.height rec (signed e.payload)).mpr
    ⟨e,p,r,wire,payload,record,eligible,computed,same,rfl⟩
  change LedgerReveal.project x a.height rec = some y at stage
  rw [stage,Option.bind_some] at hit
  exact (LedgerHistory.staged ..).mpr ⟨y,hy,.inr hit⟩

theorem external {a act wire e} (ok : translate a = some act)
    (mem : Entry.external wire ∈ a.entries) (valid : SignedWire.decode wire = some e) :
    signed e.payload ∈ LedgerHistory.keys act.block := by
  obtain ⟨ys,readAll,eq⟩ := Option.bind_eq_some_iff.mp ok
  cases eq
  obtain ⟨y,hy,stage⟩ := mapped readAll mem
  rw [read,valid,Option.map_some] at stage
  cases stage
  exact (LedgerHistory.staged ..).mpr ⟨_,hy,.inl rfl⟩

theorem history {actions : List Publication} {u : IteratorAdmission.Input} {t d}
    (ok : actions.mapM translate = some u.actions)
    (b : IteratorAdmission.Bound u t d) :
    run actions = some (t.blocks,t.lookup) ∧
    ∀ a act, translate a = some act →
      act.block ∈ LedgerHistory.retained t.blocks u.ctx.origin.origin.replacing →
      signed d.tx.payloadBytes ∉ LedgerHistory.keys act.block := by
  exact ⟨by rw [run,ok,Option.bind_some,b.replay],fun _ _ _ prior => b.unused _ prior⟩

end Fastpq.Security.IteratorOrigin
