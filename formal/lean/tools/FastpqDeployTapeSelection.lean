import FastpqDeployTapeVerify
import FastpqDeployTapeMeter
import FastpqDeployArchivePayment

/-! Bind the cursor, the selected digest and the metered length to the
same tape object in the mounted address space. This theorem concerns a
single retained snapshot. -/

-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read.rs::fn verify_record(
-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::fn prepare_owned<'a>(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::fn materialize_effect_components(
namespace Fastpq.Security.DeployTapeSelection
open DeployArchiveRead (Full Tape Media)
open DeployTapeStorage (Separate view word)
open DeployTapeHeap (State regions memory node plan)
open DeployPrepare (Entry)
open DeployRecover (Observation)
open DeployContext (read64)
open SourceAdmission (Leaf)
open DeployChecked (invoke)
set_option maxHeartbeats 450000
set_option maxRecDepth 16384
noncomputable section

variable {P : Type} [DecidableEq P] {c : DeployArchiveRecord.Context P}
  {lim : DeployArchiveRecord.Limits} {file : Media} {s : State} {r : Full}
  {o : Observation} {e : Entry} {i : Nat} {t : Tape} {l : Leaf}

theorem verified (success : DeployArchiveRead.recover c lim file = some r)
    (row : DeployArchiveRecord.entry (.complete r) i = some (t,l)) :
    r.tapes[i]? = some t ∧ 0 < t.effects.length ∧
    t.effects.length = l.count.toNat ∧ DeployArchiveRecord.hashTape t = some l.digest := by
  obtain ⟨hit,leaf⟩ := DeployArchiveRecord.entry_iff.mp row
  obtain ⟨u,found,_,_,_,_,_,_,_,pos,num,_,digest⟩ :=
    DeployArchiveRecord.selected (DeployArchiveRead.accepted.mp success).verified leaf
  have eq : u = t := Option.some.inj (found.symm.trans hit)
  subst u
  exact ⟨hit,by rw [num]; exact Nat.pos_of_ne_zero fun h => pos (UInt32.toNat_inj.mp h),num,digest⟩

theorem addresses (ready : DeployArchiveMount.Ready c lim file r (plan s r))
    (found : DeployBinding.selected (node s r) o = some e) :
    e.effects = s.plan.tapes+232*o.cursor ∧ e.leaf = s.plan.leaves.base+240*o.cursor := by
  obtain ⟨_,eq⟩ := (DeployArchiveMount.lookup ready o e).mp found
  rw [eq]
  simp only [plan,DeployTapeHeap.withMemory,and_self]

theorem words (ok : Separate (regions s r)) (a off : Nat) :
    (node s r).m (a+off) = read64 (view (memory s r) a) off :=
  (congrFun (DeployTapeHeap.words ok) (a+off)).trans (DeployTapeStorage.views _ _ _).symm

structure Selected (s : State) (r : Full) (i : Nat) (t : Tape) (l : Leaf)
    (v : DeployView.Calls) (env : DeployCredit.Environment) (e : Entry) : Prop where
  tape : r.tapes[i]? = some t
  effects : e.effects = s.plan.tapes+232*i
  leaf : e.leaf = s.plan.leaves.base+240*i
  buffer : (node s r).m (e.effects+8) = s.nested i
  size : (node s r).m (e.effects+16) = t.effects.length
  count : t.effects.length = l.count.toNat
  digest : DeployTapeHeader.digest (memory s r) e.effects = some l.digest
  paid : DeployTapeMeter.Charge (DeployTapeMeter.frame (invoke (node s r) v) env e)
    t.effects.length (DeployTapeMeter.amount (invoke (node s r) v) env e)

theorem lookup {v env} {ctx : DeployBinding.Context}
    (paid : DeployCredit.Receipt (invoke ctx v) env o e) :
    DeployBinding.selected ctx o = some e := paid.bound.entry

theorem quote {v env n} {ctx : DeployBinding.Context}
    (paid : DeployCredit.Receipt (invoke ctx v) env o e)
    (pos : 0 < n) (len : ctx.m (e.effects+16) = n) :
    DeployTapeMeter.Charge (DeployTapeMeter.frame (invoke ctx v) env e)
      n (DeployTapeMeter.amount (invoke ctx v) env e) :=
  DeployTapeMeter.receipt paid pos len

theorem selected {v env}
    (ready : DeployArchiveMount.Ready c lim file r (plan s r))
    (ok : Separate (regions s r))
    (paid : DeployCredit.Receipt (invoke (node s r) v) env o e)
    (row : DeployArchiveRecord.entry (.complete r) o.cursor = some (t,l)) :
    Selected s r o.cursor t l v env e := by
  obtain ⟨hit,pos,num,digest⟩ := verified ready.ok row
  obtain ⟨effects,leaf⟩ := addresses ready (lookup paid)
  obtain ⟨ptr,len,_⟩ := DeployTapeVerify.retained ok hit pos
  have load (off : Nat) : (node s r).m (e.effects+off) =
      read64 (view (memory s r) (s.plan.tapes+232*o.cursor)) off :=
    (words ok e.effects off).trans
      (congrArg (fun a => read64 (view (memory s r) a) off) effects)
  have bound := (load 16).trans len
  have same := congrArg (DeployTapeHeader.digest (memory s r)) effects
  exact ⟨hit,effects,leaf,(load 8).trans ptr,bound,num,
    same.trans ((DeployTapeHeap.digest ok hit).trans digest),quote paid pos bound⟩

#print axioms lookup
#print axioms quote
#print axioms verified
#print axioms addresses
#print axioms words
#print axioms selected
end
end Fastpq.Security.DeployTapeSelection
