import FastpqWideTrace
import FastpqWideStack

/-! The four-word remainder returned to the group operation. The model
starts from the post-round SHA state and a reserved stack frame. It uses
the immutable mapping shared with the scalar gate.
TODO: prove that the intervening compiled SHA calls produce this stack
state and follow the point computation after the final branch. -/
namespace Fastpq.Security.WideMachine
open WideCode (Quad run start)
open WideLink (text)
open WideEstimate (v firstQ nextQ nextTop)
open WideTrace (top takeWord reduced store)
open ScalarWords (value)
open SignatureInput (order)
open IteratorMapping (Process fetch)
open DecoderRefinement (little)
set_option maxRecDepth 16384
set_option maxHeartbeats 1800000

def nat (r : Quad) := v r.1 r.2.1 r.2.2.1 r.2.2.2

def Represents (r : Quad) (x : Nat) :=
  r.1 < 2^64 ∧ r.2.1 < 2^64 ∧ r.2.2.1 < 2^64 ∧ r.2.2.2 < 2^64 ∧ nat r = x % order

theorem initial (e f g h : UInt64) :
    Represents (top e f g h) (value [e,f,g,h]) := by
  obtain ⟨hq,eq,lo,hi⟩ := WideEstimate.first _ _ _ _ e.toNat_lt f.toNat_lt g.toNat_lt h.toNat_lt
  obtain ⟨l,m,n,t,res⟩ := WideLimbs.finish_eq false e.toNat f.toNat g.toNat (h.toNat % 2^60)
    _ e.toNat_lt f.toNat_lt g.toNat_lt (by omega) hq
  have val : value [e,f,g,h] = v e.toNat f.toNat g.toNat h.toNat := by
    simp [value,v]
  rw [val]
  exact ⟨l,m,n,t,res.trans (WideEstimate.result _ _ _ hq eq lo hi)⟩

theorem push {r : Quad} {xs : List UInt64} (valid : Represents r (value xs)) (x : UInt64) :
    Represents (takeWord r x) (value (x :: xs)) := by
  obtain ⟨ha,hb,hc,hd,rep⟩ := valid
  have less : nat r < order := rep ▸ Nat.mod_lt _ (by decide : 0 < order)
  obtain ⟨hq,eq,lo,hi⟩ := WideEstimate.step _ _ _ _ _ ha hb hc hd x.toNat_lt less
  obtain ⟨l,m,n,t,res⟩ := WideLimbs.finish_eq true _ _ _ (nextTop r.2.2.1 r.2.2.2)
    _ x.toNat_lt ha hb (Nat.mod_lt _ (by decide)) hq
  refine ⟨l,m,n,t,(res.trans (WideEstimate.result _ _ _ hq eq lo hi)).trans ?_⟩
  change (x.toNat + 2^64 * nat r) % order = _
  rw [value,rep,Nat.add_mod,Nat.mul_mod,Nat.mod_mod,← Nat.mul_mod,← Nat.add_mod]

theorem full (a b c d e f g h : UInt64) :
    Represents (reduced a b c d e f g h) (value [a,b,c,d,e,f,g,h]) :=
  push (push (push (push (initial e f g h) d) c) b) a

def calculate (code : List Nat) (xs : List UInt64) : Option Nat := do
  let final ← run code xs start 138
  guard (final.pc = 89 ∧ final.k = 0 ∧ final.output.length = 4)
  return final.output.foldr (fun x a => x + 2^64*a) 0

def scalar := calculate text

theorem written (r : Quad) :
    (store r).output.foldr (fun x a => x + 2^64*a) 0 = nat r := by
  simp [store,nat,v]

theorem reduction (xs : List UInt64) (count : xs.length = 8) :
    scalar xs = some (value xs % order) := by
  obtain _|⟨a,_|⟨b,_|⟨c,_|⟨d,_|⟨e,_|⟨f,_|⟨g,_|⟨h,_|⟨i,t⟩⟩⟩⟩⟩⟩⟩⟩⟩ := xs <;>
    simp only [List.length_cons,List.length_nil] at count
  all_goals try omega
  have rep := (full a b c d e f g h).2.2.2.2
  rw [scalar,calculate,WideTrace.trace,← rep,← written]
  rfl

def execute (m : Process) (slide : Nat) (a : ScalarMachine.Caller) (s : WideStack.Stack)
    (t : SignatureInput.Sha.State) : Option Nat := do
  let code ← (List.range 89).mapM fun i => fetch m (slide+WideLink.entry+4*i)
  let xs ← WideStack.setup code a s t
  calculate code xs

theorem prepared (a : ScalarMachine.Caller) (s : WideStack.Stack) (t : SignatureInput.Sha.State) :
    WideStack.setup text a s t = some (ScalarWords.load 8 (WideStack.lanes t)) := by
  rw [WideStack.setup,(WideStack.ready a s t).1]
  rfl

theorem decision {m : Process} {slide : Nat} (mapped : WideLink.Mapped m slide)
    (vld : ScalarLink.Valid slide) (a : ScalarMachine.Caller) (s : WideStack.Stack)
    (t : SignatureInput.Sha.State) :
    execute m slide a s t = some (little (WideStack.lanes t) % order) := by
  simp only [execute,WideLink.code mapped vld,bind,Option.bind_some,prepared]
  rw [← scalar,reduction _ (ScalarWords.count ..),ScalarWords.read _ _ (WideStack.width t)]

end Fastpq.Security.WideMachine
