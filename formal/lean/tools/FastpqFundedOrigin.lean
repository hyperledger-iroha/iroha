import FastpqFundedPositions
import FastpqFundedTrace

/-! Connect one chronological preparation to the effect records read by
the admission gate. Check every ordinal, authority, purpose and entry. A
transfer also supplies the two routed balance identities. Other operations
have supply or lifecycle ports outside the transfer identity type.
TODO: identify the typed effects directly with the raw tape carried in the
authenticated archive and derive the first-touch state from ledger storage. -/
namespace Fastpq.Security.FundedOrigin
open FundedTape
open EffectExecution (Entry)
open IteratorExecution (Request)
open FundedTrace (trace)
set_option maxHeartbeats 2000000
set_option maxRecDepth 8192

def agrees (e : Effect) (u : Entry) (m : EffectSelection.Record) : Bool :=
  decide (m.ordinal = e.ordinal ∧ m.authority = e.authority ∧ m.purpose = e.purpose ∧ m.entry = u) &&
  match e.op with
  | .transfer _ l _ r _ => decide (m.source = l.project ∧ m.destination = r.project)
  | _ => true

def align : Tape → List Entry → List EffectSelection.Record → Bool
  | [],[],[] => true
  | e::es,u::us,m::ms => agrees e u m && align es us ms
  | _,_,_ => false

def Aligned (t : Tape) (us : List Entry) (ms : List EffectSelection.Record) :=
  t.length = ms.length ∧ ∀ (i : Nat) e, t[i]? = some e →
    ∃ u m, us[i]? = some u ∧ ms[i]? = some m ∧ m.ordinal = e.ordinal ∧
      m.authority = e.authority ∧ m.purpose = e.purpose ∧ m.entry = u ∧
      ∀ a l b r v, e.op = .transfer a l b r v → m.source = l.project ∧ m.destination = r.project

theorem aligned {t us ms} (ok : align t us ms = true) : Aligned t us ms := by
  induction t generalizing us ms with
  | nil =>
    cases us <;> cases ms <;> simp [align] at ok
    exact ⟨rfl,by simp⟩
  | cons e es ih =>
    cases us <;> cases ms <;> simp only [align,Bool.and_eq_true,Bool.false_eq_true] at ok
    rename_i u us m ms
    obtain ⟨len,tail⟩ := ih ok.2
    obtain ⟨⟨ord,who,what,row⟩,ports⟩ :=
      (show _ ∧ _ from by simpa only [agrees,Bool.and_eq_true,decide_eq_true_eq] using ok.1)
    refine ⟨congrArg Nat.succ len,?_⟩
    rintro (_|i) a hit
    · cases hit
      refine ⟨u,m,rfl,rfl,ord,who,what,row,?_⟩
      intro x l y r v op
      simpa only [op,decide_eq_true_eq] using ports
    · exact tail i a hit

structure Choice where
  tape : Result
  history : FundedHistory.History
  effect : Effect
  input : FundedStatement.Input
  entry : Entry

def Choice.census (b : Choice) (q : Request) (t : Tape) (lim : Limits) :=
  FundedTape.census t q.ctx.ordinal.toNat b.effect lim

def Choice.output (b : Choice) : FundedStatement.Output := ⟨b.tape.table,b.entry⟩

def read : Op → Option FundedStatement.Input
  | .transfer _ l _ r v => some (FundedTape.input l r v)
  | _ => none

def select (q : Request) (t : Tape) (lim : Limits) : Option Choice := do
  let o ← prepare t lim
  let h ← FundedHistory.chronology (trace o)
  if !(align t o.rows q.ctx.selection.tape.effects) then none else
    let e ← t[q.ctx.ordinal.toNat]?
    let x ← read e.op
    let u ← o.rows[q.ctx.ordinal.toNat]?
    return ⟨o,h,e,x,u⟩

structure Verified (q : Request) (t : Tape) (lim : Limits) (b : Choice) : Prop where
  full : prepare t lim = some b.tape
  aligned : Aligned t b.tape.rows q.ctx.selection.tape.effects
  chronology : FundedHistory.chronology (trace b.tape) = some b.history
  serial : FundedTrace.Serial b.tape b.history
  positions : FundedPositions.Assigned t lim b.tape
  effect : t[q.ctx.ordinal.toNat]? = some b.effect
  entry : b.tape.rows[q.ctx.ordinal.toNat]? = some b.entry
  transfer : ∃ tok l r v, b.effect.op = .transfer tok l tok r v ∧ l.definition = r.definition ∧
    b.input = FundedTape.input l r v
  keys : (FundedStatement.keys (b.census q t lim) b.input).Perm (FundedTape.keys t)
  scale : (∀ e ∈ t, e.asset = b.effect.asset → e.op.values.peak ≤ (b.census q t lim).scale) ∧
    ∃ e ∈ t, e.asset = b.effect.asset ∧ e.op.values.peak = (b.census q t lim).scale
  prepared : FundedStatement.prepare (b.census q t lim) b.input = some b.output

theorem verified {q t lim b} (pass : select q t lim = some b) : Verified q t lim b := by
  obtain ⟨o,full,pass⟩ := Option.bind_eq_some_iff.mp pass
  obtain ⟨h,order,pass⟩ := Option.bind_eq_some_iff.mp pass
  split at pass
  · contradiction
  rename_i rows
  obtain ⟨e,hit,pass⟩ := Option.bind_eq_some_iff.mp pass
  obtain ⟨x,readOp,pass⟩ := Option.bind_eq_some_iff.mp pass
  obtain ⟨u,row,pass⟩ := Option.bind_eq_some_iff.mp pass
  cases pass
  cases op : e.op <;> simp only [op,read,Option.some.injEq,reduceCtorEq] at readOp
  rename_i tok l j r v
  obtain ⟨rfl,defs,sub⟩ := FundedSlice.transfer full hit op row
  cases readOp
  exact ⟨full,aligned (by simpa using rows),order,FundedTrace.serial full order,
    FundedPositions.positions full,hit,row,⟨tok,l,r,v,op,defs,rfl⟩,
    FundedSlice.moved hit op lim,maximum (List.mem_of_getElem? hit),sub⟩

end Fastpq.Security.FundedOrigin
