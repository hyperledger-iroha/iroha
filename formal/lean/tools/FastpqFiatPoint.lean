import FastpqFiatSource
import FastpqFiatOutput
import FastpqStrictFieldPoint
import FastpqPaymentInput

/-! Compose the extracted Fiat arithmetic with the 64-bit strict public-key
check in strict_point/field.rs and strict_point.rs. The field wrappers use
the outputs of the checked operations. Their safety proofs are erased.
The point control flow is transcribed here. TODO: verify its extraction
and the Rust reference and compiler semantics. -/

namespace Fastpq.Security.FiatPoint
open StrictField (Fp Limbs)
open NoritoProof (Bytes)
set_option maxHeartbeats 120000
set_option maxRecDepth 8192

def finish (o : Option Limbs) (ok : ∃ x : Fp, o = some x.raw) : Fp :=
  have valid : o.isSome := by obtain ⟨x,h⟩ := ok; simp [h]
  ⟨o.get valid,by obtain ⟨x,h⟩ := ok; simp [h,x.tight]⟩

theorem finish_eq {o ok} {x : Fp} (h : o = some x.raw) : finish o ok = x := by
  cases x
  subst o
  rfl

def index (key : Bytes) (h : key.length = 32) (i : Fin 32) : UInt8 :=
  key[i.val]'(by omega)

theorem index_eq (key : Bytes) (h : key.length = 32) :
    List.ofFn (index key h) = key := by
  apply List.ext_getElem (by simp [h])
  intro i hi hj
  rw [List.getElem_ofFn]
  rfl

theorem read_ok (key : Bytes) (h : key.length = 32) :
    FiatSource.from_bytes (index key h) = some (StrictField.decode key h).raw := by
  rw [FiatSource.from_bytes_eq,index_eq]
  rfl

def read (key : Bytes) (h : key.length = 32) : Fp :=
  finish (FiatSource.from_bytes (index key h)) ⟨_,read_ok key h⟩

theorem read_eq (key : Bytes) (h : key.length = 32) :
    read key h = StrictField.decode key h := finish_eq (read_ok key h)

def constant (k : Nat) := read (DecoderRefinement.writeLE 32 k) (CompactFields.width ..)

theorem constant_eq (k : Nat) : constant k = StrictField.constant k := read_eq ..

def one := constant 1

theorem one_eq : one = StrictField.oneF := by
  rw [one,constant_eq]
  rfl

def bytes (x : Fp) := (FiatOutput.to_bytes x.raw).get
  (by rw [FiatOutput.to_bytes_eq x.tight]; rfl)

theorem bytes_eq (x : Fp) : bytes x = StrictField.toBytes x.raw := by
  simp [bytes,FiatOutput.to_bytes_eq x.tight]

def equal (x y : Fp) := bytes x == bytes y

theorem equal_eq (x y : Fp) : equal x y = StrictField.eqF x y := by
  rw [equal,bytes_eq,bytes_eq]
  rfl

def addRaw (x y : Fp) := (FiatSource.add x.raw y.raw).bind FiatSource.carry

theorem add_ok (x y : Fp) : addRaw x y = some (StrictField.plusF x y).raw := by
  rw [addRaw,FiatSource.add_eq x.tight y.tight,Option.bind_some]
  exact FiatSource.carry_eq (StrictField.add_safe x.tight y.tight).1

def add (x y : Fp) := finish (addRaw x y) ⟨_,add_ok x y⟩

theorem add_eq (x y : Fp) : add x y = StrictField.plusF x y := finish_eq (add_ok x y)

def subRaw (x y : Fp) := (FiatSource.sub x.raw y.raw).bind FiatSource.carry

theorem sub_ok (x y : Fp) : subRaw x y = some (StrictField.subF x y).raw := by
  rw [subRaw,FiatSource.sub_eq x.tight y.tight,Option.bind_some]
  exact FiatSource.carry_eq (StrictField.sub_safe x.tight y.tight).1

def sub (x y : Fp) := finish (subRaw x y) ⟨_,sub_ok x y⟩

theorem sub_eq (x y : Fp) : sub x y = StrictField.subF x y := finish_eq (sub_ok x y)

def negRaw (x : Fp) := (FiatSource.opp x.raw).bind FiatSource.carry

theorem neg_ok (x : Fp) : negRaw x = some (StrictField.negF x).raw := by
  rw [negRaw,FiatSource.opp_eq x.tight,Option.bind_some]
  exact FiatSource.carry_eq (StrictField.sub_safe StrictField.zeroF.tight x.tight).1

def neg (x : Fp) := finish (negRaw x) ⟨_,neg_ok x⟩

theorem neg_eq (x : Fp) : neg x = StrictField.negF x := finish_eq (neg_ok x)

def mulRaw (x y : Fp) := do
  let a ← FiatSource.relax x.raw
  let b ← FiatSource.relax y.raw
  FiatSource.carry_mul a b

theorem mul_ok (x y : Fp) : mulRaw x y = some (StrictField.mulF x y).raw := by
  simp only [mulRaw,FiatSource.relax_eq x.tight,FiatSource.relax_eq y.tight]
  exact FiatSource.carry_mul_eq (StrictField.relax x.tight) (StrictField.relax y.tight)

def mul (x y : Fp) := finish (mulRaw x y) ⟨_,mul_ok x y⟩

theorem mul_eq (x y : Fp) : mul x y = StrictField.mulF x y := finish_eq (mul_ok x y)

def sqRaw (x : Fp) := (FiatSource.relax x.raw).bind FiatSource.carry_square

theorem sq_ok (x : Fp) : sqRaw x = some (StrictField.sqF x).raw := by
  rw [sqRaw,FiatSource.relax_eq x.tight,Option.bind_some]
  exact FiatSource.carry_square_eq (StrictField.relax x.tight)

def sq (x : Fp) := finish (sqRaw x) ⟨_,sq_ok x⟩

theorem sq_eq (x : Fp) : sq x = StrictField.sqF x := finish_eq (sq_ok x)

def sqN (x : Fp) : Nat → Fp
  | 0 => x
  | n+1 => sq (sqN x n)

theorem sqN_eq (x : Fp) (n : Nat) : sqN x n = StrictField.sqN x n := by
  induction n with
  | zero => rfl
  | succ n ih => rw [sqN,sq_eq,ih,StrictField.sqN]

def pow58 (x : Fp) : Fp :=
  let z2 := sq x
  let z9 := mul (sqN z2 2) x
  let t5 := mul (sqN (mul z9 z2) 1) z9
  let t10 := mul (sqN t5 5) t5
  let t20 := mul (sqN t10 10) t10
  let t40 := mul (sqN t20 20) t20
  let t50 := mul (sqN t40 10) t10
  let t100 := mul (sqN t50 50) t50
  let t200 := mul (sqN t100 100) t100
  let t250 := mul (sqN t200 50) t50
  mul (sqN t250 2) x

theorem pow58_eq (x : Fp) : pow58 x = StrictField.pow58F x := by
  simp only [pow58,StrictField.pow58F,sq_eq,mul_eq,sqN_eq]

def sqrt (z : Fp) : Option Fp :=
  let r := mul (pow58 z) z
  let square := sq r
  if equal square z then some r
  else if equal square (neg z) then some (mul r (constant SignatureInput.sqrtM1))
  else none

theorem sqrt_eq (z : Fp) : sqrt z = StrictField.rootF z := by
  simp only [sqrt,pow58_eq,mul_eq,sq_eq,equal_eq,neg_eq,constant_eq]
  rfl

def preimage (up wp e : Fp) : Bool :=
  let v := add up (sq (add e e))
  let line := sub (mul up wp) (mul (mul (constant SignatureInput.slope) e) v)
  let f := mul (sq (mul line v)) v
  equal (mul (sq (pow58 f)) f) one

theorem preimage_eq (up ru e : Fp) :
    preimage up (add ru ru) e = StrictField.preimageF up ru e := by
  simp only [preimage,add_eq,sq_eq,sub_eq,mul_eq,constant_eq,equal_eq,pow58_eq,one_eq]
  rfl

/-- The second square root is evaluated only if the first succeeded. -/
def candidate (u e : Fp) (a : Option Fp) (b : Unit → Option Fp) :=
  match a with
  | none => false
  | some ru =>
    match b () with
    | none => false
    | some rp =>
      let twice := add e e
      let up := sub (add (add u u) (mul (constant SignatureInput.coeff) (sq e)))
        (mul (add twice twice) rp)
      preimage up (add ru ru) e

theorem candidate_eq (u e : Fp) (a : Option Fp) (b : Unit → Option Fp) :
    candidate u e a b = StrictField.candidateF u e a (b ()) := by
  cases a with
  | none => cases b () <;> rfl
  | some ru =>
    unfold candidate
    cases b () with
    | none => rfl
    | some rp =>
      dsimp only
      rw [preimage_eq]
      simp only [sub_eq,add_eq,mul_eq,constant_eq,sq_eq]
      rfl

def roots (u e t : Fp) := candidate u e (sqrt u) (fun _ => sqrt t)

theorem roots_eq (u e t : Fp) :
    roots u e t = StrictField.candidateF u e (StrictField.rootF u) (StrictField.rootF t) := by
  rw [roots,candidate_eq,sqrt_eq,sqrt_eq]

def member (y : Fp) :=
  let y2 := sq y
  let delta := sub one y2
  let denom := add one (mul (constant SignatureInput.d) y2)
  if equal delta StrictField.zeroF || equal y StrictField.zeroF then false else
  let e := sub one y
  let aMd := constant SignatureInput.aMd
  let u := mul aMd delta
  roots u e (mul (neg aMd) denom)

theorem member_eq (y : Fp) : member y = StrictField.memberF y := by
  simp only [member,sq_eq,sub_eq,one_eq,add_eq,mul_eq,constant_eq,equal_eq,
    roots_eq,neg_eq,Bool.or_eq_true]
  rfl

def strict (key : Bytes) :=
  if h : key.length = 32 then
    SignatureInput.canonicalBytes key && member (read key h)
  else false

theorem strict_eq (key : Bytes) : strict key = StrictField.strict64 key := by
  simp only [strict,StrictField.strict64,member_eq,read_eq]

theorem criterion (key : Bytes) : strict key =
    (SignatureInput.canonicalBytes key && SignatureInput.member (SignatureInput.yPart key)) :=
  (strict_eq key).trans (StrictField.strict64_eq key)

theorem admitted {c raw s d} (ok : PaymentInput.admit c raw s = some d) :
    ∃ e, SignedWire.decode raw = some e ∧ d.tx.witness = .ed25519 e.key ∧
      strict e.key = true := by
  obtain ⟨e,wire,_,_,w,_,valid,_⟩ := PaymentInput.authenticated ok
  exact ⟨e,wire,w,(strict_eq _).trans (StrictField.verified (SignatureInput.verify_iff.mpr valid))⟩

theorem rejects {c raw s e} (wire : SignedWire.decode raw = some e) (bad : strict e.key = false) :
    PaymentInput.admit c raw s = none := by
  cases ok : PaymentInput.admit c raw s with
  | none => rfl
  | some d =>
    obtain ⟨f,h,_,good⟩ := admitted ok
    obtain rfl := Option.some.inj (wire.symm.trans h)
    exact (Bool.false_ne_true (bad.symm.trans good)).elim

/-- Substitute the extracted key predicate at the public-key guard.
The remaining point equation and digest use their existing models. -/
def decodePoint (key : Bytes) : Option SignatureInput.Point := do
  guard (strict key)
  let y := SignatureInput.yPart key
  let yy := SignatureInput.square y
  let r ← SignatureInput.root (SignatureInput.mul (SignatureInput.sub yy 1)
    (SignatureInput.invert ((SignatureInput.mul SignatureInput.d yy+1)%SignatureInput.prime)))
  let x := if r%2 = SignatureInput.signBit key then r else SignatureInput.neg r
  return SignatureInput.affine x y

theorem decodePoint_eq (key : Bytes) : decodePoint key = SignatureInput.decodePoint key := by
  rw [decodePoint,criterion]
  rfl

def decodeEd (key : Bytes) := (decodePoint key).map (fun _ => key)

theorem decodeEd_eq : decodeEd = SignatureInput.decodeEd := by
  funext key
  rw [decodeEd,decodePoint_eq]
  rfl

def verifyEd (key : Bytes) (msg : SourceAdmission.Hash) (sig : Bytes) : Bool :=
  (decodePoint key).any fun p =>
    let r := sig.take 32
    let s := DecoderRefinement.little (sig.drop 32)
    decide (sig.length = 64) && decide (r ≠ DecoderRefinement.writeLE 32 1) &&
      SignatureInput.scalarBytes (sig.drop 32) &&
      decide (SignatureInput.expected key msg r s p = r)

theorem verifyEd_eq : verifyEd = SignatureInput.verifyEd := by
  funext key msg sig
  rw [verifyEd,decodePoint_eq]
  rfl

open AuthenticatedExecution (Evidence)

def install (d : Evidence) := { d with env := { d.env with decodeEd,verifyEd } }

theorem install_eq : install = SignatureInput.install := by
  funext d
  rw [install,decodeEd_eq,verifyEd_eq]
  rfl

def recover (c : PaymentInput.Context) (raw : Bytes) : Option Evidence := do
  let tx ← PaymentInput.extract raw
  let a ← PaymentInput.action tx
  return PaymentDigest.install (install
    ⟨c.env,tx,a,c.block,c.capture,c.archive,c.codec,c.selection,c.index,c.ordinal⟩)

theorem recover_eq (c : PaymentInput.Context) (raw : Bytes) :
    recover c raw = PaymentInput.recover c raw := by
  rw [recover,install_eq]
  rfl

noncomputable def admit (c : PaymentInput.Context) (raw : Bytes) (s : StatementBinding.Source) :=
  (recover c raw).bind fun d => if PaymentInput.checks c raw d s then some d else none

/-- Exact equality of both outcomes, including all fields of admitted evidence. -/
theorem admit_eq (c : PaymentInput.Context) (raw : Bytes) (s : StatementBinding.Source) :
    admit c raw s = PaymentInput.admit c raw s := by
  rw [admit,recover_eq]
  rfl

theorem signed {c raw s d} (ok : admit c raw s = some d) :
    ∃ e, SignedWire.decode raw = some e ∧ d.tx.payloadBytes = e.payload ∧
      d.tx.signature = e.signature ∧ d.tx.witness = .ed25519 e.key ∧
      strict e.key = true ∧
      verifyEd e.key (HashWriter.new PaymentDigest.payment e.payload) e.signature = true := by
  rw [admit_eq] at ok
  obtain ⟨e,wire,payload,sig,w,_,valid,_⟩ := PaymentInput.authenticated ok
  have yes := SignatureInput.verify_iff.mpr valid
  rw [verifyEd_eq]
  exact ⟨e,wire,payload,sig,w,(strict_eq _).trans (StrictField.verified yes),yes⟩

end Fastpq.Security.FiatPoint
