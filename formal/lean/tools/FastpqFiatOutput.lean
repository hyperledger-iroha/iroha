import FastpqFiatNormalize

/-! Generated from the locked curve25519_64.rs by fastpq_fiat_source.py.
The prefix consists of five subtract-with-borrow calls, one conditional
mask, and five add-with-carry calls. The remaining shifts and narrowings
emit 32 bytes. -/

namespace Fastpq.Security.FiatOutput
open StrictField (Limbs B Digits Tight)
open FiatWord FiatNormalize
open NoritoProof (Bytes)
set_option maxHeartbeats 4500000
set_option maxRecDepth 16384

def subborrowx_u51 (arg1 arg2 arg3 : Nat) : Nat × Nat :=
  let x1 := (s 64 ((s 128 (s 64 ((s 128 arg2) - (s 128 arg1)))) - (s 128 arg3)))
  let x2 := (s 8 (x1 / 2^51))
  let x3 := (u 64 (u 51 (s 128 x1)))
  (x3.toNat,(u 8 ((s 8 0x0) - (s 8 x2))).toNat)

theorem subborrowx_u51_eq (b x y : Nat) : subborrowx_u51 b x y = subborrow b x y := rfl

def addcarryx_u51 (arg1 arg2 arg3 : Nat) : Nat × Nat :=
  let x1 := (((u 64 arg1) + arg2) + arg3)
  let x2 := (u 51 x1)
  let x3 := (u 8 (x1 / 2^51))
  (x2.toNat,x3.toNat)

theorem addcarryx_u51_eq (b x y : Nat) : addcarryx_u51 b x y = addcarry b x y := rfl

def cmovznz_u64 (arg1 arg2 arg3 : Nat) : Nat :=
  let x1 := (255 - (255 - arg1))
  let x2 := (u 64 (u 64 (s 128 (s 8 ((s 8 0x0) - (s 8 x1)))))).toNat
  let x3 := ((x2 &&& arg3) ||| ((0xffffffffffffffff - x2) &&& arg2))
  x3

theorem cmovznz_u64_eq (b x y : Nat) : cmovznz_u64 b x y = cmov b x y := rfl

def subtract (x : Limbs) : Limbs × Nat :=
  let p0 := subborrowx_u51 0 x.a (B-19)
  let p1 := subborrowx_u51 p0.2 x.b (B-1)
  let p2 := subborrowx_u51 p1.2 x.c (B-1)
  let p3 := subborrowx_u51 p2.2 x.d (B-1)
  let p4 := subborrowx_u51 p3.2 x.e (B-1)
  (⟨p0.1,p1.1,p2.1,p3.1,p4.1⟩,p4.2)

theorem subtract_eq {x} (h : Tight x) : subtract x = StrictField.subtractPrime x := by
  obtain ⟨a,b,c,d,e⟩ := h
  have s0 := (safe_sub (by decide : 0 ≤ 1) a (.inl rfl)).2.2.2.2.2
  have h0 := (StrictField.borrow_step (by decide : 0 ≤ 1) a (.inl rfl)).2.1
  have s1 := (safe_sub h0 b (.inr rfl)).2.2.2.2.2
  have h1 := (StrictField.borrow_step h0 b (.inr rfl)).2.1
  have s2 := (safe_sub h1 c (.inr rfl)).2.2.2.2.2
  have h2 := (StrictField.borrow_step h1 c (.inr rfl)).2.1
  have s3 := (safe_sub h2 d (.inr rfl)).2.2.2.2.2
  have h3 := (StrictField.borrow_step h2 d (.inr rfl)).2.1
  have s4 := (safe_sub h3 e (.inr rfl)).2.2.2.2.2
  simp only [subtract,StrictField.subtractPrime,subborrowx_u51_eq,s0,s1,s2,s3,s4]

def restore (x : Limbs) (bit : Nat) : Limbs :=
  let x11 := cmovznz_u64 bit 0 0xffffffffffffffff
  let p0 := addcarryx_u51 0 x.a (x11 &&& (B-19))
  let p1 := addcarryx_u51 p0.2 x.b (x11 &&& (B-1))
  let p2 := addcarryx_u51 p1.2 x.c (x11 &&& (B-1))
  let p3 := addcarryx_u51 p2.2 x.d (x11 &&& (B-1))
  let p4 := addcarryx_u51 p3.2 x.e (x11 &&& (B-1))
  ⟨p0.1,p1.1,p2.1,p3.1,p4.1⟩

theorem restore_eq {x bit} (h : Digits x) (hb : bit ≤ 1) :
    restore x bit = (StrictField.addBack x bit).1 := by
  have lo : StrictField.masked bit (B-19) < B := by
    rw [(StrictField.mask_eq hb).1]; unfold B; omega
  have hi : StrictField.masked bit (B-1) < B := by
    rw [(StrictField.mask_eq hb).2]; unfold B; omega
  obtain ⟨a,b,c,d,e⟩ := h
  have s0 := (safe_add (by decide : 0 ≤ 1) a lo).1
  have h0 := (StrictField.addCarry_ok (by decide : 0 ≤ 1) a lo).2.1
  have s1 := (safe_add h0 b hi).1
  have h1 := (StrictField.addCarry_ok h0 b hi).2.1
  have s2 := (safe_add h1 c hi).1
  have h2 := (StrictField.addCarry_ok h1 c hi).2.1
  have s3 := (safe_add h2 d hi).1
  have h3 := (StrictField.addCarry_ok h2 d hi).2.1
  have s4 := (safe_add h3 e hi).1
  simp only [restore,StrictField.addBack,addcarryx_u51_eq,cmovznz_u64_eq,cmov_eq hb,s0,s1,s2,s3,s4]

def serialize (x : Limbs) : Option Bytes :=
  let x22 : Word 64 := (FiatWord.shl (literal 64 x.e) 4)
  let x23 : Word 64 := (FiatWord.mul (literal 64 x.d) (cast 64 (literal 64 0x2)))
  let x24 : Word 64 := (FiatWord.shl (literal 64 x.c) 6)
  let x25 : Word 64 := (FiatWord.shl (literal 64 x.b) 3)
  let x26 : Word 8 := (cast 8 (FiatWord.mask (literal 64 x.a) (cast 64 (literal 64 0xff))))
  let x27 : Word 64 := (FiatWord.shr (literal 64 x.a) 8)
  let x28 : Word 8 := (cast 8 (FiatWord.mask x27 (cast 64 (literal 64 0xff))))
  let x29 : Word 64 := (FiatWord.shr x27 8)
  let x30 : Word 8 := (cast 8 (FiatWord.mask x29 (cast 64 (literal 64 0xff))))
  let x31 : Word 64 := (FiatWord.shr x29 8)
  let x32 : Word 8 := (cast 8 (FiatWord.mask x31 (cast 64 (literal 64 0xff))))
  let x33 : Word 64 := (FiatWord.shr x31 8)
  let x34 : Word 8 := (cast 8 (FiatWord.mask x33 (cast 64 (literal 64 0xff))))
  let x35 : Word 64 := (FiatWord.shr x33 8)
  let x36 : Word 8 := (cast 8 (FiatWord.mask x35 (cast 64 (literal 64 0xff))))
  let x37 : Word 8 := (cast 8 (FiatWord.shr x35 8))
  let x38 : Word 64 := (FiatWord.add x25 (cast 64 x37))
  let x39 : Word 8 := (cast 8 (FiatWord.mask x38 (cast 64 (literal 64 0xff))))
  let x40 : Word 64 := (FiatWord.shr x38 8)
  let x41 : Word 8 := (cast 8 (FiatWord.mask x40 (cast 64 (literal 64 0xff))))
  let x42 : Word 64 := (FiatWord.shr x40 8)
  let x43 : Word 8 := (cast 8 (FiatWord.mask x42 (cast 64 (literal 64 0xff))))
  let x44 : Word 64 := (FiatWord.shr x42 8)
  let x45 : Word 8 := (cast 8 (FiatWord.mask x44 (cast 64 (literal 64 0xff))))
  let x46 : Word 64 := (FiatWord.shr x44 8)
  let x47 : Word 8 := (cast 8 (FiatWord.mask x46 (cast 64 (literal 64 0xff))))
  let x48 : Word 64 := (FiatWord.shr x46 8)
  let x49 : Word 8 := (cast 8 (FiatWord.mask x48 (cast 64 (literal 64 0xff))))
  let x50 : Word 8 := (cast 8 (FiatWord.shr x48 8))
  let x51 : Word 64 := (FiatWord.add x24 (cast 64 x50))
  let x52 : Word 8 := (cast 8 (FiatWord.mask x51 (cast 64 (literal 64 0xff))))
  let x53 : Word 64 := (FiatWord.shr x51 8)
  let x54 : Word 8 := (cast 8 (FiatWord.mask x53 (cast 64 (literal 64 0xff))))
  let x55 : Word 64 := (FiatWord.shr x53 8)
  let x56 : Word 8 := (cast 8 (FiatWord.mask x55 (cast 64 (literal 64 0xff))))
  let x57 : Word 64 := (FiatWord.shr x55 8)
  let x58 : Word 8 := (cast 8 (FiatWord.mask x57 (cast 64 (literal 64 0xff))))
  let x59 : Word 64 := (FiatWord.shr x57 8)
  let x60 : Word 8 := (cast 8 (FiatWord.mask x59 (cast 64 (literal 64 0xff))))
  let x61 : Word 64 := (FiatWord.shr x59 8)
  let x62 : Word 8 := (cast 8 (FiatWord.mask x61 (cast 64 (literal 64 0xff))))
  let x63 : Word 64 := (FiatWord.shr x61 8)
  let x64 : Word 8 := (cast 8 (FiatWord.mask x63 (cast 64 (literal 64 0xff))))
  let x65 : Word 8 := (cast 8 (FiatWord.shr x63 8))
  let x66 : Word 64 := (FiatWord.add x23 (cast 64 x65))
  let x67 : Word 8 := (cast 8 (FiatWord.mask x66 (cast 64 (literal 64 0xff))))
  let x68 : Word 64 := (FiatWord.shr x66 8)
  let x69 : Word 8 := (cast 8 (FiatWord.mask x68 (cast 64 (literal 64 0xff))))
  let x70 : Word 64 := (FiatWord.shr x68 8)
  let x71 : Word 8 := (cast 8 (FiatWord.mask x70 (cast 64 (literal 64 0xff))))
  let x72 : Word 64 := (FiatWord.shr x70 8)
  let x73 : Word 8 := (cast 8 (FiatWord.mask x72 (cast 64 (literal 64 0xff))))
  let x74 : Word 64 := (FiatWord.shr x72 8)
  let x75 : Word 8 := (cast 8 (FiatWord.mask x74 (cast 64 (literal 64 0xff))))
  let x76 : Word 64 := (FiatWord.shr x74 8)
  let x77 : Word 8 := (cast 8 (FiatWord.mask x76 (cast 64 (literal 64 0xff))))
  let x78 : Word 8 := (cast 8 (FiatWord.shr x76 8))
  let x79 : Word 64 := (FiatWord.add x22 (cast 64 x78))
  let x80 : Word 8 := (cast 8 (FiatWord.mask x79 (cast 64 (literal 64 0xff))))
  let x81 : Word 64 := (FiatWord.shr x79 8)
  let x82 : Word 8 := (cast 8 (FiatWord.mask x81 (cast 64 (literal 64 0xff))))
  let x83 : Word 64 := (FiatWord.shr x81 8)
  let x84 : Word 8 := (cast 8 (FiatWord.mask x83 (cast 64 (literal 64 0xff))))
  let x85 : Word 64 := (FiatWord.shr x83 8)
  let x86 : Word 8 := (cast 8 (FiatWord.mask x85 (cast 64 (literal 64 0xff))))
  let x87 : Word 64 := (FiatWord.shr x85 8)
  let x88 : Word 8 := (cast 8 (FiatWord.mask x87 (cast 64 (literal 64 0xff))))
  let x89 : Word 64 := (FiatWord.shr x87 8)
  let x90 : Word 8 := (cast 8 (FiatWord.mask x89 (cast 64 (literal 64 0xff))))
  let x91 : Word 8 := (cast 8 (FiatWord.shr x89 8))
  emit [x26,x28,x30,x32,x34,x36,x39,x41,x43,x45,x47,x49,x52,x54,x56,x58,x60,x62,x64,x67,x69,x71,x73,x75,x77,x80,x82,x84,x86,x88,x90,x91]

theorem serialize_eq {x} (h : Digits x) :
    serialize x = some (DecoderRefinement.writeLE 32 (StrictField.eval x)) := by
  obtain ⟨a,b,c,d,e⟩ := h
  have x22 := (shl_ok 4 (input_ok 64 (show x.e ≤ B-1 from Nat.le_sub_one_of_lt e) (by decide)) (by decide) (by decide))
  have x23 := (mul_ok (input_ok 64 (show x.d ≤ B-1 from Nat.le_sub_one_of_lt d) (by decide)) (cast_ok 64 (lit_ok 64 0x2 (by decide)) (by decide)) (by decide))
  have x24 := (shl_ok 6 (input_ok 64 (show x.c ≤ B-1 from Nat.le_sub_one_of_lt c) (by decide)) (by decide) (by decide))
  have x25 := (shl_ok 3 (input_ok 64 (show x.b ≤ B-1 from Nat.le_sub_one_of_lt b) (by decide)) (by decide) (by decide))
  have x26 := (cast_ok 8 (mask_ok 8 (input_ok 64 (show x.a ≤ B-1 from Nat.le_sub_one_of_lt a) (by decide)) (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x27 := (shr_ok 8 (input_ok 64 (show x.a ≤ B-1 from Nat.le_sub_one_of_lt a) (by decide)) (by decide))
  have x28 := (cast_ok 8 (mask_ok 8 x27 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x29 := (shr_ok 8 x27 (by decide))
  have x30 := (cast_ok 8 (mask_ok 8 x29 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x31 := (shr_ok 8 x29 (by decide))
  have x32 := (cast_ok 8 (mask_ok 8 x31 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x33 := (shr_ok 8 x31 (by decide))
  have x34 := (cast_ok 8 (mask_ok 8 x33 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x35 := (shr_ok 8 x33 (by decide))
  have x36 := (cast_ok 8 (mask_ok 8 x35 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x37 := (cast_ok 8 (shr_ok 8 x35 (by decide)) (by decide))
  have x38 := (add_ok x25 (cast_ok 64 x37 (by decide)) (by decide))
  have x39 := (cast_ok 8 (mask_ok 8 x38 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x40 := (shr_ok 8 x38 (by decide))
  have x41 := (cast_ok 8 (mask_ok 8 x40 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x42 := (shr_ok 8 x40 (by decide))
  have x43 := (cast_ok 8 (mask_ok 8 x42 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x44 := (shr_ok 8 x42 (by decide))
  have x45 := (cast_ok 8 (mask_ok 8 x44 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x46 := (shr_ok 8 x44 (by decide))
  have x47 := (cast_ok 8 (mask_ok 8 x46 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x48 := (shr_ok 8 x46 (by decide))
  have x49 := (cast_ok 8 (mask_ok 8 x48 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x50 := (cast_ok 8 (shr_ok 8 x48 (by decide)) (by decide))
  have x51 := (add_ok x24 (cast_ok 64 x50 (by decide)) (by decide))
  have x52 := (cast_ok 8 (mask_ok 8 x51 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x53 := (shr_ok 8 x51 (by decide))
  have x54 := (cast_ok 8 (mask_ok 8 x53 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x55 := (shr_ok 8 x53 (by decide))
  have x56 := (cast_ok 8 (mask_ok 8 x55 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x57 := (shr_ok 8 x55 (by decide))
  have x58 := (cast_ok 8 (mask_ok 8 x57 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x59 := (shr_ok 8 x57 (by decide))
  have x60 := (cast_ok 8 (mask_ok 8 x59 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x61 := (shr_ok 8 x59 (by decide))
  have x62 := (cast_ok 8 (mask_ok 8 x61 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x63 := (shr_ok 8 x61 (by decide))
  have x64 := (cast_ok 8 (mask_ok 8 x63 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x65 := (cast_ok 8 (shr_ok 8 x63 (by decide)) (by decide))
  have x66 := (add_ok x23 (cast_ok 64 x65 (by decide)) (by decide))
  have x67 := (cast_ok 8 (mask_ok 8 x66 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x68 := (shr_ok 8 x66 (by decide))
  have x69 := (cast_ok 8 (mask_ok 8 x68 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x70 := (shr_ok 8 x68 (by decide))
  have x71 := (cast_ok 8 (mask_ok 8 x70 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x72 := (shr_ok 8 x70 (by decide))
  have x73 := (cast_ok 8 (mask_ok 8 x72 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x74 := (shr_ok 8 x72 (by decide))
  have x75 := (cast_ok 8 (mask_ok 8 x74 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x76 := (shr_ok 8 x74 (by decide))
  have x77 := (cast_ok 8 (mask_ok 8 x76 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x78 := (cast_ok 8 (shr_ok 8 x76 (by decide)) (by decide))
  have x79 := (add_ok x22 (cast_ok 64 x78 (by decide)) (by decide))
  have x80 := (cast_ok 8 (mask_ok 8 x79 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x81 := (shr_ok 8 x79 (by decide))
  have x82 := (cast_ok 8 (mask_ok 8 x81 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x83 := (shr_ok 8 x81 (by decide))
  have x84 := (cast_ok 8 (mask_ok 8 x83 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x85 := (shr_ok 8 x83 (by decide))
  have x86 := (cast_ok 8 (mask_ok 8 x85 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x87 := (shr_ok 8 x85 (by decide))
  have x88 := (cast_ok 8 (mask_ok 8 x87 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x89 := (shr_ok 8 x87 (by decide))
  have x90 := (cast_ok 8 (mask_ok 8 x89 (cast_ok 64 (lit_ok 64 0xff (by decide)) (by decide)) (by decide)) (by decide))
  have x91 := (cast_ok 8 (shr_ok 8 x89 (by decide)) (by decide))
  have w0 := FiatNormalize.next x91 empty
  have w1 := FiatNormalize.next x90 w0
  have w2 := FiatNormalize.next x88 w1
  have w3 := FiatNormalize.next x86 w2
  have w4 := FiatNormalize.next x84 w3
  have w5 := FiatNormalize.next x82 w4
  have w6 := FiatNormalize.next x80 w5
  have w7 := FiatNormalize.next x77 w6
  have w8 := FiatNormalize.next x75 w7
  have w9 := FiatNormalize.next x73 w8
  have w10 := FiatNormalize.next x71 w9
  have w11 := FiatNormalize.next x69 w10
  have w12 := FiatNormalize.next x67 w11
  have w13 := FiatNormalize.next x64 w12
  have w14 := FiatNormalize.next x62 w13
  have w15 := FiatNormalize.next x60 w14
  have w16 := FiatNormalize.next x58 w15
  have w17 := FiatNormalize.next x56 w16
  have w18 := FiatNormalize.next x54 w17
  have w19 := FiatNormalize.next x52 w18
  have w20 := FiatNormalize.next x49 w19
  have w21 := FiatNormalize.next x47 w20
  have w22 := FiatNormalize.next x45 w21
  have w23 := FiatNormalize.next x43 w22
  have w24 := FiatNormalize.next x41 w23
  have w25 := FiatNormalize.next x39 w24
  have w26 := FiatNormalize.next x36 w25
  have w27 := FiatNormalize.next x34 w26
  have w28 := FiatNormalize.next x32 w27
  have w29 := FiatNormalize.next x30 w28
  have w30 := FiatNormalize.next x28 w29
  have w31 := FiatNormalize.next x26 w30
  refine (emitted w31).trans (congrArg (fun n => some (DecoderRefinement.writeLE 32 n)) ?_)
  simp only [StrictField.eval,B] at *
  omega

def to_bytes (x : Limbs) :=
  let z := subtract x
  serialize (restore z.1 z.2)

theorem to_bytes_eq {x} (h : Tight x) :
    to_bytes x = some (StrictField.toBytes x) := by
  obtain ⟨small,bit,_⟩ := StrictField.subtractPrime_ok h
  obtain ⟨digits,eq⟩ := StrictField.normalized h
  rw [to_bytes,subtract_eq h,restore_eq small bit]
  change serialize (StrictField.normalize x) = _
  rw [serialize_eq digits,eq,StrictField.toBytes_eq h]

end Fastpq.Security.FiatOutput
