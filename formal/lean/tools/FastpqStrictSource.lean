import FastpqFiatPoint

/-! Rust fragments below are copied from the 64-bit strict-key path by
scripts/formal/fastpq_strict_source.py. The local grammar elaborates Rust
expressions and branches over the checked Fiat words. Only spacing, comments
and literal spelling are normalized by the extractor.
TODO: verify the extractor, the grammar elaborator and lowering by rustc. -/

namespace Fastpq.Security.StrictSource
open NoritoProof (Bytes)
open StrictField (Fp)
set_option maxHeartbeats 45000
set_option maxRecDepth 1800

/-- The three disjoint slices used by the byte guard. -/
structure Parts where
  lo : UInt8
  middle : Bytes
  hi : UInt8
  width : middle.length = 30

def join (x : Parts) := x.lo :: (x.middle ++ [x.hi])

theorem join_width (x : Parts) : (join x).length = 32 := by simp [join,x.width]

def parts (key : Bytes) (h : key.length = 32) : Parts :=
  ⟨key[0]'(by omega),(key.drop 1).take 30,key[31]'(by omega),by simp [h]⟩

theorem join_parts (key : Bytes) (h : key.length = 32) : join (parts key h) = key := by
  cases key with
  | nil => cases h
  | cons lo rest =>
    have len : rest.length = 31 := by simp at h; exact h
    obtain ⟨hi,drop,eq,_⟩ := SignatureInput.last_byte rest 30 len
    have last : rest[30]'(by omega) = hi := by
      have head := congrArg List.head? drop
      simpa [List.head?_drop,List.getElem?_eq_getElem (show 30 < rest.length by omega)] using head
    change lo :: (rest.take 30 ++ [rest[30]'(by omega)]) = _
    rw [last,← eq]

def fromBytes (x : Parts) := FiatPoint.read (join x) (join_width x)

def slot (x : Parts) (i : Nat) (_ : i = 0 ∨ i = 31) : UInt8 :=
  if i = 0 then x.lo else x.hi

def interior (x : Parts) (i j : Nat) (_ : i = 1 ∧ j = 31) := x.middle
def tail (x : Parts) (i : Nat) (_ : i = 1) := x.middle ++ [x.hi]
def mask (x : Parts) (i : Nat) (k : UInt8) (_ : i = 31) := { x with hi := x.hi &&& k }

def compareParts (x y : Parts) :=
  x.lo == y.lo && x.middle == y.middle && x.hi == y.hi

theorem compareParts_eq (x y : Parts) : compareParts x y = (join x == join y) := by
  apply Bool.eq_iff_iff.mpr
  simp only [compareParts,Bool.and_eq_true,beq_iff_eq,join,List.cons.injEq]
  constructor
  · rintro ⟨⟨l,m⟩,r⟩; rw [l,m,r]; exact ⟨rfl,rfl⟩
  · rintro ⟨l,h⟩
    obtain ⟨m,r⟩ := List.append_inj h (x.width.trans y.width.symm)
    exact ⟨⟨l,m⟩,List.singleton_inj.mp r⟩

def Y_MINUS_ONE : Parts := ⟨0xec,List.replicate 30 0xff,0x7f,by simp⟩

-- BEGIN strict-source constants
def ONE : Fp := FiatPoint.read
  [0x01,0x00,0x00,0x00,0x00,0x00,0x00,0x00,
   0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,
   0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,
   0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00] rfl

def D : Fp := FiatPoint.read
  [0xa3,0x78,0x59,0x13,0xca,0x4d,0xeb,0x75,
   0xab,0xd8,0x41,0x41,0x4d,0x0a,0x70,0x00,
   0x98,0xe8,0x79,0x77,0x79,0x40,0xc7,0x8c,
   0x73,0xfe,0x6f,0x2b,0xee,0x6c,0x03,0x52] rfl

def A_MINUS_D : Fp := FiatPoint.read
  [0x49,0x87,0xa6,0xec,0x35,0xb2,0x14,0x8a,
   0x54,0x27,0xbe,0xbe,0xb2,0xf5,0x8f,0xff,
   0x67,0x17,0x86,0x88,0x86,0xbf,0x38,0x73,
   0x8c,0x01,0x90,0xd4,0x11,0x93,0xfc,0x2d] rfl

def A : Fp := FiatPoint.read
  [0x57,0xf1,0xb2,0x26,0x94,0x9b,0xd6,0xeb,
   0x56,0xb1,0x83,0x82,0x9a,0x14,0xe0,0x00,
   0x30,0xd1,0xf3,0xee,0xf2,0x80,0x8e,0x19,
   0xe7,0xfc,0xdf,0x56,0xdc,0xd9,0x06,0x24] rfl

def SQRT_M1 : Fp := FiatPoint.read
  [0xb0,0xa0,0x0e,0x4a,0x27,0x1b,0xee,0xc4,
   0x78,0xe4,0x2f,0xad,0x06,0x18,0x43,0x2f,
   0xa7,0xd7,0xfb,0x3d,0x99,0x00,0x4d,0x2b,
   0x0b,0xdf,0xc1,0x4f,0x80,0x24,0x83,0x2b] rfl

def TANGENT_SLOPE : Fp := FiatPoint.read
  [0xa9,0x9d,0x13,0x27,0x8f,0x23,0x0c,0x87,
   0x6c,0x72,0x50,0x91,0x25,0x4c,0xc1,0xbd,
   0x49,0x53,0xe3,0xdf,0xc4,0xfa,0x13,0x75,
   0x6e,0x4f,0x8a,0xf6,0x7e,0xac,0xd8,0x45] rfl
-- END strict-source constants

def letSome (r : Option Fp) (k : Fp → Bool) : Bool :=
  match r with
  | none => false
  | some x => k x

theorem candidate_shape (u e : Fp) (a : Option Fp) (b : Unit → Option Fp) :
    FiatPoint.candidate u e a b =
      letSome a (fun ru => letSome (b ()) (fun rp =>
        let twice := FiatPoint.add e e
        let up := FiatPoint.sub (FiatPoint.add (FiatPoint.add u u)
          (FiatPoint.mul (FiatPoint.constant SignatureInput.coeff) (FiatPoint.sq e)))
          (FiatPoint.mul (FiatPoint.add twice twice) rp)
        FiatPoint.preimage up (FiatPoint.add ru ru) e)) := by
  unfold FiatPoint.candidate letSome
  rfl

section
local instance : BEq Fp where beq := FiatPoint.equal
local instance : BEq Parts where beq := compareParts

theorem minus_one (x : Parts) : (x == Y_MINUS_ONE) =
    (x.lo == 236 && x.middle.all (· == 255) && x.hi == 127) := by
  have ff : (x.middle == List.replicate 30 255) = x.middle.all (· == 255) := by
    apply Bool.eq_iff_iff.mpr
    simp only [List.all_eq_true,beq_iff_eq,List.eq_replicate_iff,x.width,true_and]
  exact congrArg (fun v => x.lo == 236 && v && x.hi == 127) ff

/-- Rust precedence levels in this subset, from postfix calls down to ||.
The two operands of a comparison have strictly higher precedence. -/
declare_syntax_cat rsStrictExpr
local syntax ident : rsStrictExpr
local syntax num : rsStrictExpr
local syntax:max "Fp::ONE" : rsStrictExpr
local syntax:max "Fp::ZERO" : rsStrictExpr
local syntax:max "Fp::from_bytes" "(" rsStrictExpr ")" : rsStrictExpr
local syntax:max "(" rsStrictExpr ")" : rsStrictExpr
local syntax:max ident "(" rsStrictExpr ")" : rsStrictExpr
local syntax:max ident "(" rsStrictExpr "," rsStrictExpr "," rsStrictExpr ")" : rsStrictExpr
local syntax:max "Some" "(" rsStrictExpr ")" : rsStrictExpr
local syntax:max "None" : rsStrictExpr
local syntax:100 rsStrictExpr:100 ".square" "(" ")" : rsStrictExpr
local syntax:100 rsStrictExpr:100 ".square_n" "(" num ")" : rsStrictExpr
local syntax:100 rsStrictExpr:100 "[" num "]" : rsStrictExpr
local syntax:100 rsStrictExpr:100 "[" num ".." num "]" : rsStrictExpr
local syntax:100 rsStrictExpr:100 "[" num ".." "]" : rsStrictExpr
local syntax:100 rsStrictExpr:100 ".iter" "(" ")" ".all" "(" "|" ident "|" rsStrictExpr ")" : rsStrictExpr
local syntax:90 "-" rsStrictExpr:90 : rsStrictExpr
local syntax:90 "!" rsStrictExpr:90 : rsStrictExpr
local syntax:90 "*" rsStrictExpr:90 : rsStrictExpr
local syntax:70 rsStrictExpr:70 " * " rsStrictExpr:71 : rsStrictExpr
local syntax:65 rsStrictExpr:65 " + " rsStrictExpr:66 : rsStrictExpr
local syntax:65 rsStrictExpr:65 " - " rsStrictExpr:66 : rsStrictExpr
local syntax:60 rsStrictExpr:60 " & " rsStrictExpr:61 : rsStrictExpr
local syntax:50 rsStrictExpr:51 " == " rsStrictExpr:51 : rsStrictExpr
local syntax:50 rsStrictExpr:51 " != " rsStrictExpr:51 : rsStrictExpr
local syntax:50 rsStrictExpr:51 " >= " rsStrictExpr:51 : rsStrictExpr
local syntax:40 rsStrictExpr:40 " && " rsStrictExpr:41 : rsStrictExpr
local syntax:30 rsStrictExpr:30 " || " rsStrictExpr:31 : rsStrictExpr
local syntax "keyExpr!" "{" rsStrictExpr "}" : term

local macro_rules
  | `(keyExpr!{ $i:ident }) => `($i)
  | `(keyExpr!{ $n:num }) => `($n)
  | `(keyExpr!{ Fp::ONE }) => `(ONE)
  | `(keyExpr!{ Fp::ZERO }) => `(StrictField.zeroF)
  | `(keyExpr!{ Fp::from_bytes($x:rsStrictExpr) }) => `(fromBytes (keyExpr!{ $x }))
  | `(keyExpr!{ ($x:rsStrictExpr) }) => `(keyExpr!{ $x })
  | `(keyExpr!{ $f:ident($x:rsStrictExpr) }) => `($f (keyExpr!{ $x }))
  | `(keyExpr!{ $f:ident($x:rsStrictExpr,$y:rsStrictExpr,$z:rsStrictExpr) }) =>
    `($f (keyExpr!{ $x }) (keyExpr!{ $y }) (keyExpr!{ $z }))
  | `(keyExpr!{ Some($x:rsStrictExpr) }) => `(some (keyExpr!{ $x }))
  | `(keyExpr!{ None }) => `(none)
  | `(keyExpr!{ $x:rsStrictExpr .square() }) => `(FiatPoint.sq (keyExpr!{ $x }))
  | `(keyExpr!{ $x:rsStrictExpr .square_n($n:num) }) => `(FiatPoint.sqN (keyExpr!{ $x }) $n)
  | `(keyExpr!{ $x:rsStrictExpr [$i:num] }) => `(slot (keyExpr!{ $x }) $i (by decide))
  | `(keyExpr!{ $x:rsStrictExpr [$i:num .. $j:num] }) => `(interior (keyExpr!{ $x }) $i $j (by decide))
  | `(keyExpr!{ $x:rsStrictExpr [$i:num ..] }) => `(tail (keyExpr!{ $x }) $i (by decide))
  | `(keyExpr!{ $x:rsStrictExpr .iter() .all(|$i:ident| $b:rsStrictExpr) }) =>
    `(List.all (keyExpr!{ $x }) (fun $i => keyExpr!{ $b }))
  | `(keyExpr!{ -$x:rsStrictExpr }) => `(FiatPoint.neg (keyExpr!{ $x }))
  | `(keyExpr!{ !$x:rsStrictExpr }) => `(!(keyExpr!{ $x }))
  | `(keyExpr!{ *$x:rsStrictExpr }) => `(keyExpr!{ $x })
  | `(keyExpr!{ $x:rsStrictExpr * $y:rsStrictExpr }) => `(FiatPoint.mul (keyExpr!{ $x }) (keyExpr!{ $y }))
  | `(keyExpr!{ $x:rsStrictExpr + $y:rsStrictExpr }) => `(FiatPoint.add (keyExpr!{ $x }) (keyExpr!{ $y }))
  | `(keyExpr!{ $x:rsStrictExpr - $y:rsStrictExpr }) => `(FiatPoint.sub (keyExpr!{ $x }) (keyExpr!{ $y }))
  | `(keyExpr!{ $x:rsStrictExpr & $y:rsStrictExpr }) => `(keyExpr!{ $x } &&& keyExpr!{ $y })
  | `(keyExpr!{ $x:rsStrictExpr == $y:rsStrictExpr }) => `(keyExpr!{ $x } == keyExpr!{ $y })
  | `(keyExpr!{ $x:rsStrictExpr != $y:rsStrictExpr }) => `(keyExpr!{ $x } != keyExpr!{ $y })
  | `(keyExpr!{ $x:rsStrictExpr >= $y:rsStrictExpr }) => `(decide (keyExpr!{ $x } ≥ keyExpr!{ $y }))
  | `(keyExpr!{ $x:rsStrictExpr && $y:rsStrictExpr }) => `(keyExpr!{ $x } && keyExpr!{ $y })
  | `(keyExpr!{ $x:rsStrictExpr || $y:rsStrictExpr }) => `(keyExpr!{ $x } || keyExpr!{ $y })

declare_syntax_cat rsStrictStmt
local syntax "let" ident "=" rsStrictExpr ";" rsStrictStmt : rsStrictStmt
local syntax "let" "mut" ident "=" rsStrictExpr ";" rsStrictStmt : rsStrictStmt
local syntax ident "[" num "]" "&=" num ";" rsStrictStmt : rsStrictStmt
local syntax "let" "Some" "(" ident ")" "=" rsStrictExpr "else" "{"
  "return" "false" ";" "}" ";" rsStrictStmt : rsStrictStmt
local syntax "if" rsStrictExpr "{" "return" "false" ";" "}" rsStrictStmt : rsStrictStmt
local syntax "if" rsStrictExpr "{" "return" "true" ";" "}" rsStrictStmt : rsStrictStmt
local syntax "if" rsStrictExpr "{" rsStrictExpr "}" "else" "if" rsStrictExpr "{"
  rsStrictExpr "}" "else" "{" rsStrictExpr "}" : rsStrictStmt
local syntax rsStrictExpr : rsStrictStmt
local syntax "keyBody!" "{" rsStrictStmt "}" : term

local macro_rules
  | `(keyBody!{ let $i:ident = $e:rsStrictExpr; $rest:rsStrictStmt }) =>
    `(let $i := keyExpr!{ $e }; keyBody!{ $rest })
  | `(keyBody!{ let mut $i:ident = $e:rsStrictExpr; $rest:rsStrictStmt }) =>
    `(let $i := keyExpr!{ $e }; keyBody!{ $rest })
  | `(keyBody!{ $i:ident [$j:num] &= $n:num; $rest:rsStrictStmt }) =>
    `(let $i := mask $i $j $n (by decide); keyBody!{ $rest })
  | `(keyBody!{ let Some($i:ident) = $e:rsStrictExpr else { return false; }; $rest:rsStrictStmt }) =>
    `(letSome (keyExpr!{ $e }) (fun $i => keyBody!{ $rest }))
  | `(keyBody!{ if $b:rsStrictExpr { return false; } $rest:rsStrictStmt }) =>
    `(if keyExpr!{ $b } then Bool.false else keyBody!{ $rest })
  | `(keyBody!{ if $b:rsStrictExpr { return true; } $rest:rsStrictStmt }) =>
    `(if keyExpr!{ $b } then Bool.true else keyBody!{ $rest })
  | `(keyBody!{ if $b:rsStrictExpr { $x:rsStrictExpr } else if $c:rsStrictExpr
      { $y:rsStrictExpr } else { $z:rsStrictExpr } }) =>
    `(if keyExpr!{ $b } then keyExpr!{ $x } else if keyExpr!{ $c } then keyExpr!{ $y } else keyExpr!{ $z })
  | `(keyBody!{ $e:rsStrictExpr }) => `(keyExpr!{ $e })

-- BEGIN strict-source exponent
def pow_p58 (self : Fp) : Fp := keyBody!{
        let z2 = self .square();
        let z9 = z2 .square_n(2) * self;
        let t5 = (z9 * z2) .square() * z9;
        let t10 = t5 .square_n(5) * t5;
        let t20 = t10 .square_n(10) * t10;
        let t40 = t20 .square_n(20) * t20;
        let t50 = t40 .square_n(10) * t10;
        let t100 = t50 .square_n(50) * t50;
        let t200 = t100 .square_n(100) * t100;
        let t250 = t200 .square_n(50) * t50;
        t250 .square_n(2) * self
}
-- END strict-source exponent

local syntax:100 rsStrictExpr:100 ".pow_p58" "(" ")" : rsStrictExpr
local macro_rules
  | `(keyExpr!{ $x:rsStrictExpr .pow_p58() }) => `(pow_p58 (keyExpr!{ $x }))

-- BEGIN strict-source predicate
def is_canonical_encoding (bytes : Parts) : Bool := keyBody!{
    let sign = bytes[31] & 0x80 != 0;
    let mut y = *bytes;
    y[31] &= 0x7f;
    let y_at_least_p = y[0] >= 0xed && y[1..31] .iter() .all(|byte| *byte == 0xff) && y[31] == 0x7f;
    if y_at_least_p {
        return false;
    }
    if !sign {
        return true;
    }
    let y_is_one = y[0] == 1 && y[1..] .iter() .all(|byte| *byte == 0);
    !(y_is_one || y == Y_MINUS_ONE)
}

def sqrt (z : Fp) : Option Fp := keyBody!{
    let r = z .pow_p58() * z;
    let square = r .square();
    if square == z {
        Some(r)
    } else if square == -z {
        Some(r * SQRT_M1)
    } else {
        None
    }
}

def in_prime_preimage (up wp e : Fp) : Bool := keyBody!{
    let v = up + (e + e) .square();
    let line = up * wp - TANGENT_SLOPE * e * v;
    let f = (line * v) .square() * v;
    f .pow_p58() .square() * f == Fp::ONE
}

def is_strict_encoding (bytes : Parts) : Bool := keyBody!{
    if !is_canonical_encoding(bytes) {
        return false;
    }
    let y = Fp::from_bytes(*bytes);
    let y2 = y .square();
    let delta = Fp::ONE - y2;
    let denom = Fp::ONE + D * y2;
    if delta == Fp::ZERO || y == Fp::ZERO {
        return false;
    }
    let e = Fp::ONE - y;
    let u = A_MINUS_D * delta;
    let Some(root_u) = sqrt(u) else {
        return false;
    };
    let Some(root_product) = sqrt(-A_MINUS_D * denom) else {
        return false;
    };
    let twice_e = e + e;
    let up = u + u + A * e .square() - (twice_e + twice_e) * root_product;
    in_prime_preimage(up, root_u + root_u, e)
}
-- END strict-source predicate

end

theorem one_eq : ONE = FiatPoint.one := rfl
theorem coeff_eq : A = FiatPoint.constant SignatureInput.coeff := rfl
theorem d_eq : D = FiatPoint.constant SignatureInput.d := rfl
theorem aMd_eq : A_MINUS_D = FiatPoint.constant SignatureInput.aMd := rfl
theorem sqrtM1_eq : SQRT_M1 = FiatPoint.constant SignatureInput.sqrtM1 := rfl
theorem slope_eq : TANGENT_SLOPE = FiatPoint.constant SignatureInput.slope := rfl

theorem pow_eq (z : Fp) : pow_p58 z = FiatPoint.pow58 z := by
  unfold pow_p58 FiatPoint.pow58
  rfl

theorem sqrt_eq (z : Fp) : sqrt z = FiatPoint.sqrt z := by
  rw [sqrt,pow_eq,sqrtM1_eq]
  rfl

theorem preimage_eq (up wp e : Fp) :
    in_prime_preimage up wp e = FiatPoint.preimage up wp e := by
  rw [in_prime_preimage,slope_eq,one_eq]
  simp only [pow_eq]
  rfl

theorem canonical_eq (x : Parts) :
    is_canonical_encoding x = SignatureInput.canonicalBytes (join x) := by
  rw [join,SignatureInput.canonicalBytes_eq,← SignatureInput.byteCanonical_eq _ _ _ x.width]
  apply Bool.eq_iff_iff.mpr
  simp [is_canonical_encoding,slot,mask,interior,tail,minus_one,
    SignatureInput.byteCanonical,or_assoc]
  simp only [UInt8.lt_iff_toNat_lt,← UInt8.toNat_inj,UInt8.toNat_and]
  rfl

theorem guard_eq (b ok : Bool) : (if !b then false else ok) = (b && ok) := by
  cases b <;> rfl

theorem strict_body (x : Parts) : is_strict_encoding x =
    (is_canonical_encoding x && FiatPoint.member (fromBytes x)) := by
  rw [← guard_eq]
  simp only [is_strict_encoding,one_eq,d_eq,aMd_eq,coeff_eq,sqrt_eq,preimage_eq,
    FiatPoint.member,FiatPoint.roots,candidate_shape]
  rfl

def strict (key : Bytes) :=
  if h : key.length = 32 then is_strict_encoding (parts key h) else false

theorem strict_eq (key : Bytes) : strict key = FiatPoint.strict key := by
  rw [strict,FiatPoint.strict]
  split
  · simp only [strict_body,canonical_eq,fromBytes,join_parts]
  · rfl

theorem criterion (key : Bytes) : strict key =
    (SignatureInput.canonicalBytes key && SignatureInput.member (SignatureInput.yPart key)) :=
  (strict_eq key).trans (FiatPoint.criterion key)

/-- Use the extracted predicate at the key guard. The subsequent group
and challenge operations still use the existing arithmetic model. -/
def decodePoint (key : Bytes) : Option SignatureInput.Point := do
  guard (strict key)
  let y := SignatureInput.yPart key
  let yy := SignatureInput.square y
  let r ← SignatureInput.root (SignatureInput.mul (SignatureInput.sub yy 1)
    (SignatureInput.invert ((SignatureInput.mul SignatureInput.d yy+1)%SignatureInput.prime)))
  let x := if r%2 = SignatureInput.signBit key then r else SignatureInput.neg r
  return SignatureInput.affine x y

theorem decodePoint_eq (key : Bytes) : decodePoint key = FiatPoint.decodePoint key := by
  rw [decodePoint,strict_eq]
  rfl

def decodeEd (key : Bytes) := (decodePoint key).map (fun _ => key)

theorem decodeEd_eq : decodeEd = FiatPoint.decodeEd := by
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

theorem verifyEd_eq : verifyEd = FiatPoint.verifyEd := by
  funext key msg sig
  rw [verifyEd,decodePoint_eq]
  rfl

open AuthenticatedExecution (Evidence)

def install (d : Evidence) := { d with env := { d.env with decodeEd,verifyEd } }

theorem install_eq : install = FiatPoint.install := by
  funext d
  rw [install,decodeEd_eq,verifyEd_eq]
  rfl

def recover (c : PaymentInput.Context) (raw : Bytes) : Option Evidence := do
  let tx ← PaymentInput.extract raw
  let a ← PaymentInput.action tx
  return PaymentDigest.install (install
    ⟨c.env,tx,a,c.block,c.capture,c.archive,c.codec,c.selection,c.index,c.ordinal⟩)

theorem recover_eq (c : PaymentInput.Context) (raw : Bytes) :
    recover c raw = FiatPoint.recover c raw := by
  rw [recover,install_eq]
  rfl

noncomputable def admit (c : PaymentInput.Context) (raw : Bytes) (s : StatementBinding.Source) :=
  (recover c raw).bind fun d => if PaymentInput.checks c raw d s then some d else none

theorem admit_eq (c : PaymentInput.Context) (raw : Bytes) (s : StatementBinding.Source) :
    admit c raw s = PaymentInput.admit c raw s := by
  rw [admit,recover_eq,← FiatPoint.admit_eq]
  rfl

theorem signed {c raw s d} (ok : admit c raw s = some d) :
    ∃ e, SignedWire.decode raw = some e ∧ d.tx.payloadBytes = e.payload ∧
      d.tx.signature = e.signature ∧ d.tx.witness = .ed25519 e.key ∧
      strict e.key = true ∧
      verifyEd e.key (HashWriter.new PaymentDigest.payment e.payload) e.signature = true := by
  rw [admit_eq,← FiatPoint.admit_eq] at ok
  obtain ⟨e,wire,payload,sig,w,good,verified⟩ := FiatPoint.signed ok
  rw [verifyEd_eq]
  exact ⟨e,wire,payload,sig,w,(strict_eq _).trans good,verified⟩

theorem rejects {c raw s e} (wire : SignedWire.decode raw = some e) (bad : strict e.key = false) :
    admit c raw s = none := by
  rw [admit_eq]
  exact FiatPoint.rejects wire ((strict_eq e.key).symm.trans bad)

end Fastpq.Security.StrictSource
