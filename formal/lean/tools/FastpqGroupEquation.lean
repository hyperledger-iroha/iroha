import FastpqGroupPath
import FastpqGroupLaw
import FastpqGroupSummand
import FastpqGroupScalar

/-! The signed-window evaluator and the bitwise signing equation agree on
affine coordinates. Equality of projective representatives would be too
strong. Specialized doubling and the two table conventions change their
scale. The quotient tracks exactly the two coordinates that enter the
final encoding. -/
namespace Fastpq.Security.GroupEquation
open GroupLaw (Element ofPoint plus zero neg)
open GroupPointBase (Extended view Bounded)
open GroupDecoded (FinitePoint add_finite)
open GroupLookup (Stack)
open GroupRecode (Stream)
open SignatureInput (Point basePoint add scale opposite compress decodePoint order)
open IteratorMapping (Process)
open NoritoProof (Bytes)
set_option maxRecDepth 16384
set_option maxHeartbeats 1800000

theorem laws : GroupDigits.Laws zero plus neg :=
  ⟨GroupLaw.assoc,GroupLaw.comm,GroupLaw.left,GroupLaw.cancel⟩

theorem map : GroupScalar.Preserves ofPoint zero plus neg :=
  ⟨GroupLaw.of_neutral,GroupLaw.of_add,GroupLaw.of_opposite⟩

def Represents (p : Point) (a : Element) := ∃ hp : FinitePoint p, ofPoint p hp = a

theorem sum {p q : Point} {a b : Element} (x : Represents p a) (y : Represents q b) :
    Represents (add p q) (plus a b) := by
  obtain ⟨hp,e⟩ := x
  obtain ⟨hq,f⟩ := y
  exact ⟨_,(GroupLaw.of_add p q hp hq).trans (congr (congrArg plus e) f)⟩

theorem repeated {p : Point} {a : Element} (x : Represents p a) :
    Represents (GroupDouble.signing (GroupDouble.signing (GroupDouble.signing
      (GroupDouble.signing p)))) (GroupDigits.four plus a) := by
  have y := sum x x
  have z := sum y y
  have w := sum z z
  exact sum w w

theorem window {p : Extended} {a : Element} (b : Bounded p) (x : Represents (view p) a) :
    Represents (view (GroupDouble.window p)) (GroupDigits.four plus a) := by
  obtain ⟨hp,eq⟩ := repeated x
  have curve := x.choose.1.2
  have restored := GroupDouble.window_recovered p b curve
  have ok := GroupDecoded.stretch_finite _ _ (GroupAffine.nonzero GroupDouble.window_inverse) hp
  have finite := (congrArg FinitePoint restored).mpr ok
  have pair := (GroupAffine.window p b curve).positions
  exact ⟨finite,((GroupLaw.of_eq _ _ finite hp).mpr pair).trans eq⟩

def generator := ofPoint basePoint GroupScalar.base

theorem entry {u s : Stack} {first : Extended} {k t : Nat}
    (built : GroupBuild.Constructed u s first) (hp : FinitePoint (view first))
    (hk : Stream s false k) (ht : Stream s true t) (i : Nat) (hi : i < 64) :
    Represents (view (GroupWindows.entry s i))
      (GroupDigits.summand zero plus neg s (ofPoint _ hp) generator i) := by
  have ev := (GroupWindows.entry_eq s i built.1 (hk.2 i hi) (ht.2 i hi)).2
  have hv := GroupScalar.variable_finite s _ hp i
  have hb := GroupScalar.fixed_finite s _ GroupScalar.base i
  have hs := GroupSummand.summand_finite built hp hk ht i hi
  have eq := GroupSummand.summand_coords built hp hk ht i hi
  have v := GroupScalar.variable_eq map s _ hp i
  have g := GroupScalar.fixed_eq map s _ GroupScalar.base i
  have a := add_finite _ _ hv hb
  have point := ((GroupLaw.of_eq _ _ hs a).mpr eq).trans (GroupLaw.of_add _ _ hv hb)
  rw [ev]
  exact ⟨hs,point.trans (congr (congrArg plus v) g)⟩

theorem prefixes {u s : Stack} {first : Extended} {k t : Nat}
    (built : GroupBuild.Constructed u s first) (hp : FinitePoint (view first))
    (hk : Stream s false k) (ht : Stream s true t) (n : Nat) (hn : n ≤ 63) :
    Represents (view (GroupWindows.acc s n))
      (GroupDigits.acc zero plus neg s (ofPoint _ hp) generator n) := by
  induction n with
  | zero => exact entry built hp hk ht 63 (by decide)
  | succ n ih =>
    have a := (GroupWindows.evaluated s k t built.1 hk ht n (by omega)).1
    have b := (GroupWindows.entry_eq s (62-n) built.1 (hk.2 _ (by omega)) (ht.2 _ (by omega))).1
    have d := (GroupDouble.window_eq _ a).1
    have plusEq := (GroupPoint.correct _ _ (GroupPointBase.signed d) (GroupPointBase.signed b)).2
    have z := sum (window a (ih (by omega))) (entry built hp hk ht (62-n) (by omega))
    rw [GroupWindows.acc,plusEq,GroupDigits.acc]
    exact z

theorem agreement {u s : Stack} {first : Extended} {k t : Nat}
    (built : GroupBuild.Constructed u s first) (hp : FinitePoint (view first))
    (hk : Stream s false k) (ht : Stream s true t) (lk : k < order) (lt : t < order) :
    GroupAffine.Same (GroupWindows.formula s 63)
      (add (scale k (view first)) (scale t basePoint)) := by
  obtain ⟨h,e⟩ := prefixes built hp hk ht 63 (by decide)
  have out := add_finite _ _ (GroupDecoded.scale_finite k _ hp)
    (GroupDecoded.scale_finite t _ GroupScalar.base)
  have eq := GroupScalar.equivalent map laws s _ _ hp GroupScalar.base k t lk lt hk ht
  have pos := (GroupLaw.of_eq _ _ h out).mp (e.trans eq)
  have f := (GroupWindows.evaluated s k t built.1 hk ht 63 (by decide)).2
  exact GroupAffine.same ((congrArg GroupAffine.coords f.symm).trans pos)

theorem projected {m : Process} {slide : Nat} {s u table : Stack} {regs : GroupOps.State}
    {key : Bytes} {p : Point} {k t : Nat} (ok : decodePoint key = some p)
    (hk : k < order) (ht : t < order)
    (receipt : GroupPath.Receipt m slide s regs p k t u table) :
    (GroupPath.projected m slide s regs (opposite p) k t).map compress =
      some (compress (add (scale k (opposite p)) (scale t basePoint))) := by
  have hp := (congrArg FinitePoint receipt.seed).mpr (GroupDecoded.decoded_finite ok).2
  have same := agreement receipt.built hp receipt.challenge receipt.scalar hk ht
  have replace := congrArg (fun x => compress (add (scale k x) (scale t basePoint))) receipt.seed
  exact receipt.output.trans (congrArg some (same.compression.trans replace))

theorem decision {m : Process} {slide : Nat} (h : GroupLink.Mapped m slide)
    (v : ScalarLink.Valid slide) {key : Bytes} {p : Point} (ok : decodePoint key = some p)
    (k t : Nat) (hk : k < order) (ht : t < order) (s : Stack) (regs : GroupOps.State) :
    ∃ q, GroupPath.projected m slide s regs (opposite p) k t = some q ∧
      compress q = compress (add (scale k (opposite p)) (scale t basePoint)) := by
  obtain ⟨_,_,receipt⟩ := GroupPath.submitted h v ok k t hk ht s regs
  have eq := projected ok hk ht receipt
  cases r : GroupPath.projected m slide s regs (opposite p) k t with
  | none => rw [r] at eq; contradiction
  | some q => rw [r,Option.map_some] at eq; exact ⟨q,rfl,Option.some.inj eq⟩

end Fastpq.Security.GroupEquation
