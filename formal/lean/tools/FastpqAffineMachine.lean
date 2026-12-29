import FastpqAffineFrame
import FastpqAffineNeg
import FastpqAffineLink

/-! Both mapped regions up to entry of edwards25519_scalarmuldouble.
Take the post-round SHA state and the decoded point from the source
model. The S copy, remainder and affine negation use one executable map.
SignatureExit connects ChallengeInputs to these operands and passes
them to GroupPath.projected.
TODO: derive the constructor output from the native point decoder. -/
namespace Fastpq.Security.AffineMachine
open IteratorMapping (Process fetch)
open ScalarMachine (Caller)
open WideStack (Stack)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE little)
open SignatureInput
set_option maxRecDepth 8192
set_option maxHeartbeats 1350000

abbrev Args := Nat × Point × Nat

/-- The paired load and store at offset 208 preserve S at SP. After
reduction the first five instructions preserve k at SP+32 and set X0
and X1 for negation. The final twelve copy the point, clear the output
and set X0 to X3. The 19 intervening words are interpreted individually. -/
def stores (first code : List Nat) : Prop :=
  first = [0xad4303e1,0xad0003e1] ∧
  code.take 5 = [0xad4987e0,0xad0107e0,0xad0313e4,0x910183e0,0xaa1403e1] ∧
  code.drop 24 = [0xad4303e1,0xad1003e1,0xad410e82,0xad0983e1,
    0xad0a8fe2,0xad1113e2,0xad1093e4,0x3d8083e4,0x910083e1,0x910003e3,0x910803e0,0x9104c3e2]
  deriving Decidable

theorem placement : stores AffineLink.saved AffineLink.text ∧
    (AffineLink.text.drop 5).take 19 = AffineNeg.text ∧
    AffineLink.entry+4*36 = ScalarLink.entry+980 := by decide +kernel

def prepare (first code : List Nat) (a : Caller) (s : Stack) (sig : Bytes)
    (t : Sha.State) (k : Nat) (p : Point) : Option Args := do
  guard (stores first code)
  let x ← AffineNeg.execute ((code.drop 5).take 19) (writeLE 32 p.x)
  let mem := AffineFrame.frame a s sig t k x p.y
  return AffineFrame.args a mem

theorem prepared (a : Caller) (s : Stack) (sig : Bytes) (size : sig.length = 64)
    (t : Sha.State) (k : Nat) (hk : k < order)
    {key : Bytes} {p : Point} (ok : decodePoint key = some p) :
    prepare AffineLink.saved AffineLink.text a s sig t k p =
      some (k,opposite p,little (sig.drop 32)) := by
  obtain ⟨hx,hy,_⟩ := AffineArgs.decoded ok
  have read := AffineArgs.read p.x hx
  have result := AffineNeg.words_eq (writeLE 32 p.x) (CompactFields.width ..) (by rw [read]; exact hx)
  rw [AffineNeg.words,read] at result
  have arg := AffineFrame.exact_args a s sig size t k (neg p.x) p.y hk
    (Nat.mod_lt _ (by decide)) hy
  rw [AffineArgs.point ok] at arg
  rw [prepare,placement.2.1,result]
  exact congrArg some arg

def execute (m : Process) (slide : Nat) (a : Caller) (s : Stack) (sig : Bytes)
    (t : Sha.State) (p : Point) : Option Args := do
  let first ← (List.range 2).mapM fun i => fetch m (slide+AffineLink.saveEntry+4*i)
  let k ← WideMachine.execute m slide a (AffineFrame.copyS a s sig) t
  let code ← (List.range 36).mapM fun i => fetch m (slide+AffineLink.entry+4*i)
  prepare first code a s sig t k p

theorem arguments {m : Process} {slide : Nat} (h : AffineLink.Mapped m slide)
    (v : ScalarLink.Valid slide) (a : Caller) (s : Stack) (sig : Bytes)
    (size : sig.length = 64) (t : Sha.State)
    {key : Bytes} {p : Point} (ok : decodePoint key = some p) :
    execute m slide a s sig t p = some (little (WideStack.lanes t) % order,
      opposite p,little (sig.drop 32)) := by
  simp only [execute,AffineLink.saveCode h v,AffineLink.code h v,bind,Option.bind_some,
    WideMachine.decision (AffineLink.wide h) v]
  exact prepared a s sig size t _ (Nat.mod_lt _ (by decide)) ok

end Fastpq.Security.AffineMachine
