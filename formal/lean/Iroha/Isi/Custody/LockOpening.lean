import Iroha.Isi.Custody.LockMutation

/-! Lock opening through the ordinary and authenticated contract corridors. Custody account
creation, capability binding, record/index/anchor publication and the contract control row are
explicit. Numeric movement here uses the common custody balance projection. -/
namespace Iroha.Isi.Custody.Locks

structure OpenArgs where
  id : Escrow.Id
  definition : AssetDefId
  destination : AccountId
  amount : Nat
  releaseAuthority : Option AccountId
  expires : Option Nat
  evidence : List Nat

structure ControlledOpen where
  source : AccountId
  terms : Terms
  key : List UInt8

def checkControllerOpen (w : World State) (a : AccountId) (i : OpenArgs) (o : ControlledOpen) :
    Option Nat := do
  let _ ← authenticate w.fam.contract w.ledger a o.terms
  guard (!o.key.isEmpty && o.key.length ≤ 4096)
  guard (i.id == w.fam.contract.deriveId o.terms.controller o.key)
  guard (i.releaseAuthority == some (w.fam.contract.subject o.terms.controller))
  guard (← readControl w.fam i.id).isNone
  guard (canDebit w.ledger w.authz a o.source i.definition)
  w.fam.contract.encodeControl o.terms

theorem open_grant {w a i o encoded} (h : checkControllerOpen w a i o = some encoded) :
    (∃ f, authenticate w.fam.contract w.ledger a o.terms = some f ∧ f.subject = a) ∧
      canDebit w.ledger w.authz a o.source i.definition = true := by
  unfold checkControllerOpen at h
  cases he : authenticate w.fam.contract w.ledger a o.terms with
  | none => simp [he] at h
  | some f =>
    refine ⟨⟨f,rfl,(authenticate_subject he).2.2.1⟩,?_⟩
    by_cases hd : canDebit w.ledger w.authz a o.source i.definition
    · exact hd
    · simp [he,hd,guard] at h
      repeat first | split at h | simp_all [Option.bind,failure]

def opening (s : State) (src : AccountId) (i : OpenArgs) : Escrow.Row :=
  { id := i.id, seller := src, buyer := some i.destination, definition := i.definition,
    amount := i.amount, custody := s.escrow.context.custodyFor i.id i.definition,
    status := .locked, kind := .lock, remaining := i.amount,
    releaseAuthority := i.releaseAuthority, expires := i.expires, evidence := i.evidence,
    created := s.escrow.context.now }

structure OpeningPlan where
  control : Option Nat
  row : Escrow.Row
  capture : Option Capture.Retained

def source (a : AccountId) (o : Option ControlledOpen) := (o.map (·.source)).getD a

private def controlBytes (w : World State) (a : AccountId) (i : OpenArgs) :
    Option ControlledOpen → Option (Option Nat)
  | none => some none
  | some x => (checkControllerOpen w a i x).map some

def prepareOpen (w : World State) (a : AccountId) (i : OpenArgs) (o : Option ControlledOpen) :
    Option OpeningPlan := do
  let encoded ← controlBytes w a i o
  guard (!Escrow.orderbookId i.id)
  guard (Escrow.controlledId i.id == o.isSome)
  guard (w.fam.escrow.tables.rows i.id).isNone
  guard (i.amount != 0)
  let spec ← w.ledger.spec i.definition
  guard (spec.admits i.amount)
  let src := source a o
  guard (w.ledger.account src)
  guard (w.ledger.account i.destination)
  guard (i.releaseAuthority.all w.ledger.account)
  guard (w.ledger.spec i.definition).isSome
  let row := opening w.fam src i
  let cap ← Escrow.prepareCapture w.fam.escrow row (if o.isSome then .controlled else .lock)
  return ⟨encoded,row,cap⟩

theorem prepareOpen_shape {w a i o p} (h : prepareOpen w a i o = some p) :
    w.fam.escrow.tables.rows i.id = none ∧ p.row = opening w.fam (source a o) i ∧
    ∀ x, o = some x → ∃ v, checkControllerOpen w a i x = some v := by
  simp only [prepareOpen,Option.bind_eq_bind,Option.bind_eq_some_iff,Option.pure_def,
    Option.some.injEq] at h
  obtain ⟨en,hc,_,_,_,_,_,ha,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,cap,_,rfl⟩ := h
  refine ⟨?_,rfl,?_⟩
  · by_cases hnone : w.fam.escrow.tables.rows i.id = none
    · exact hnone
    · simp [guard,hnone] at ha
  · rintro x rfl
    exact (Option.map_eq_some_iff.mp hc).imp (fun _ he => he.1)

def ensure (w : World State) (custody : AccountId) : Prog State Unit := do
  let algorithms ← expect w.fam.escrow.context.allowedAlgorithms .policy
  require (algorithms.contains "Ed25519") .policy
  if !w.ledger.account custody then ledger (.account custody true)

def ensured (w : World State) (custody : AccountId) : Ledger :=
  if w.ledger.account custody then w.ledger else
    {w.ledger with account := fun k => decide (k = custody) || w.ledger.account k}

theorem ensure_ok {w w' v : World State} {a} {u : Unit} :
    (ensure v a).run w = .ok (u,w') ↔
      (∃ algs, v.fam.escrow.context.allowedAlgorithms = some algs ∧ "Ed25519" ∈ algs) ∧
      w' = {w with ledger := if v.ledger.account a then w.ledger else
        {w.ledger with account := fun k => decide (k = a) || w.ledger.account k}} := by
  cases u
  cases hx : v.ledger.account a <;> isi_ok [ensure,hx]
  all_goals simp [LedgerEvent.apply]
  all_goals exact ⟨fun ⟨xs,hx,hm,he⟩ => ⟨⟨xs,hx,hm⟩,he.symm⟩,
    fun ⟨⟨xs,hx,hm⟩,he⟩ => ⟨xs,hx,hm,he.symm⟩⟩

def recordOpening (s : State) (p : OpeningPlan) : Option State := do
  let next ← writeRow s p.row (some p.capture)
  match p.control with
  | none => return next
  | some bytes =>
    return {next with escrow := {next.escrow with
      controls := Escrow.put next.escrow.controls p.row.id (some (some bytes))}}

def fundable (s : State) (r : Escrow.Row) : Bool :=
  (s.escrow.tables.rows r.id).isNone &&
    r.custody == s.escrow.context.custodyFor r.id r.definition &&
    s.escrow.context.fundingEncoding r.id (Escrow.sourceKey r r.seller) (Escrow.sourceKey r r.custody) r.amount

def fundLeg (r : Escrow.Row) : Leg := ⟨r.seller,r.custody,r.amount,"NativeEscrowFunding"⟩

def openLock (a : AccountId) (i : OpenArgs) (o : Option ControlledOpen) : Prog State Unit := do
  let w ← view
  let p ← expect (prepareOpen w a i o) .policy
  ensure w p.row.custody
  require (fundable w.fam p.row) .policy
  movements w.fam.escrow.context.kernel p.row.definition [fundLeg p.row]
  let s ← expect (recordOpening w.fam p) .policy
  setFam s

theorem open_ok {a i o} {w w' : World State} :
    (openLock a i o).run w = .ok ((),w') ↔
    ∃ p, prepareOpen w a i o = some p ∧
      (∃ algs, w.fam.escrow.context.allowedAlgorithms = some algs ∧ "Ed25519" ∈ algs) ∧
      fundable w.fam p.row = true ∧ ∃ l, Moved w.fam.escrow.context.kernel p.row.definition
        [fundLeg p.row] (ensured w p.row.custody) l ∧
        ∃ s, recordOpening w.fam p = some s ∧ w' = ⟨l,w.authz,s⟩ := by
  isi_ok [openLock,ensure_ok,movements_ok,ensured]
  constructor
  · rintro ⟨p,hp,ha,hf,_,⟨l,hl,rfl⟩,s,hs,rfl⟩
    exact ⟨p,hp,ha,hf,l,hl,s,hs,rfl⟩
  · rintro ⟨p,hp,ha,hf,l,hl,s,hs,rfl⟩
    exact ⟨p,hp,ha,hf,_,⟨l,hl,rfl⟩,s,hs,rfl⟩

def openingEffects : Effects := {fam := true, moves := true, registers := true}

theorem open_within (a i o) : (openLock a i o).Within openingEffects := by
  unfold openLock ensure
  effects [movements_within rfl]

theorem open_supply {a i o} {w w' : World State} (h : (openLock a i o).run w = .ok ((),w')) :
    w'.ledger.supply = w.ledger.supply := (open_within a i o).supply_eq rfl rfl rfl h

theorem open_authority {a i o} {w w' : World State} (h : (openLock a i o).run w = .ok ((),w')) :
    ∀ x, o = some x → (∃ f, authenticate w.fam.contract w.ledger a x.terms = some f ∧ f.subject = a) ∧
      canDebit w.ledger w.authz a x.source i.definition = true := by
  obtain ⟨_,hp,_⟩ := open_ok.mp h
  intro x hx
  obtain ⟨_,he⟩ := (prepareOpen_shape hp).2.2 x hx
  exact open_grant he

end Iroha.Isi.Custody.Locks
