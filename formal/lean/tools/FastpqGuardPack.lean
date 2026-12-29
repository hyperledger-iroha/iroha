import FastpqGuardPackOps

/-! Fiat field serialization on arm64. NEG followed by UXTB recovers
the borrow between limbs. SBFX turns the final borrow into a 64-bit
mask. The unmasked top limb keeps its high bits until UBFX extracts
the last seven bits of the encoding. -/
namespace Fastpq.Security.GuardPack
open GuardPackOps
open StrictField (B Limbs Tight Fp borrow subtractPrime addBack)
open NoritoProof (Bytes)
open DecoderRefinement (little writeLE)
set_option maxRecDepth 24576
set_option maxHeartbeats 2500000

private def sign (b : Nat) := if b = 0 then 0 else 2^64-1

private theorem subtract {x v b c : Nat} (h : v%256 = b) (hx : x ≤ B) (hb : b ≤ 1)
    (lo : 1 ≤ c) (hi : c ≤ 19) :
    let t := arm.add (arm.sub x v) (2^64-B+c)
    let r := borrow b x (B-c)
    arm.mask t = r.1 ∧ arm.neg t%256 = r.2 ∧ arm.sign t = sign r.2 := by
  simp only [arm,borrow,B,sign] at *
  refine ⟨by omega,by omega,?_⟩
  have extend (z n : Nat) (eq : z = n*255) (fit : n ≤ 1) :
      (if z < 128 then z else 2^64-256+z) = if n = 0 then 0 else 2^64-1 := by
    subst z
    rcases (show n = 0 ∨ n = 1 by omega) with rfl|rfl <;> decide
  apply extend <;> omega

private def clip (x : Limbs) : Limbs :=
  ⟨x.a%B,x.b%B,x.c%B,x.d%B,x.e%B⟩

theorem subtracted (x : Limbs) (h : Tight x) :
    let t := minus arm x
    let p := subtractPrime x
    t.a = p.1.a ∧ t.b = p.1.b ∧ t.c = p.1.c ∧ t.d = p.1.d ∧
    t.e%B = p.1.e ∧ arm.sign t.e = sign p.2 := by
  obtain ⟨a,b,c,d,e⟩ := h
  have init : arm.sub x.a 0 = x.a := by
    simp only [arm]
    unfold B at a
    omega
  obtain ⟨aa,ab,_⟩ := subtract (v := 0) (b := 0) (c := 19) rfl a (by decide) (by decide) (by decide)
  rw [init] at aa ab
  have ha := (StrictField.borrow_step (by decide : 0 ≤ 1) a (.inl rfl)).2.1
  obtain ⟨ba,bc,_⟩ := subtract (c := 1) ab b ha (by decide) (by decide)
  have hb := (StrictField.borrow_step ha b (.inr rfl)).2.1
  obtain ⟨ca,cd,_⟩ := subtract (c := 1) bc c hb (by decide) (by decide)
  have hc := (StrictField.borrow_step hb c (.inr rfl)).2.1
  obtain ⟨da,de,_⟩ := subtract (c := 1) cd d hc (by decide) (by decide)
  have hd := (StrictField.borrow_step hc d (.inr rfl)).2.1
  obtain ⟨ea,es⟩ := subtract (c := 1) de e hd (by decide) (by decide)
  simp only [minus,constants.1]
  exact ⟨aa,ba,ca,da,ea,es.2⟩

private theorem restored {t y : Limbs} {b : Nat} (small : StrictField.Digits y)
    (bit : b ≤ 1) (a : t.a = y.a) (j : t.b = y.b) (c : t.c = y.c) (d : t.d = y.d)
    (e : t.e%B = y.e) (s : arm.sign t.e = sign b) :
    clip (restore arm t) = (addBack y b).1 := by
  obtain ⟨p,q,r,l,_⟩ := small
  simp only [restore,s,a,j,c,d,constants.2,addBack,StrictField.addCarry,clip,Limbs.mk.injEq]
  have f : arm.bits (sign b) (B-19) = b*(B-19) := by
    rcases (show b = 0 ∨ b = 1 by omega) with rfl|rfl <;> decide
  have g : arm.mask (sign b) = b*(B-1) := by
    rcases (show b = 0 ∨ b = 1 by omega) with rfl|rfl <;> decide
  rw [f,g,(StrictField.mask_eq bit).1,(StrictField.mask_eq bit).2]
  rcases (show b = 0 ∨ b = 1 by omega) with rfl|rfl
  · simp only [arm,show sign 0 = 0 by decide,B] at *
    omega
  · simp only [arm,show sign 1 = 2^64-1 by decide,B] at *
    omega

theorem normalized (x : Limbs) (h : Tight x) :
    clip (restore arm (minus arm x)) = StrictField.normalize x := by
  obtain ⟨a,b,c,d,e,s⟩ := subtracted x h
  obtain ⟨small,bit,_⟩ := StrictField.subtractPrime_ok h
  exact restored small bit a b c d e s

private theorem byte (x : Nat) : x.toUInt8.toNat = x%256 := rfl

theorem packed (x : Limbs) : emit arm x = StrictField.pack (clip x) := by
  simp only [emit,arm,StrictField.pack,StrictField.groups,StrictField.put,clip,B,
    writeLE,List.map_cons,List.map_nil,List.cons_append,List.nil_append,
    List.cons.injEq,← UInt8.toNat_inj,byte,and_true,Nat.div_div_eq_div_mul]
  repeat' apply And.intro
  all_goals omega

theorem projected (x : Limbs) (h : Tight x) (s : CPU) :
    output (execute arm x s) = StrictField.toBytes x := by
  rw [executed,packed,normalized x h]
  rfl

def initial : CPU := ⟨fun _ => 0,fun _ => 0⟩
def run (x : Fp) : Bytes := output (execute arm x.raw initial)

theorem correct (x : Fp) : run x = FiatPoint.bytes x := by
  rw [run,projected _ x.tight,FiatPoint.bytes_eq]

theorem encoded (x : Fp) : run x = writeLE 32 (StrictField.val x) := by
  rw [run,projected _ x.tight,StrictField.toBytes_eq x.tight]
  rfl

theorem recovered (x : Fp) :
    (run x).length = 32 ∧ little (run x) = StrictField.val x := by
  rw [encoded]
  exact ⟨CompactFields.width ..,CompactFields.little_write _ _
    (Nat.lt_trans (StrictField.val_lt x) (by decide))⟩

theorem unique (x y : Fp) : run x = run y ↔ StrictField.val x = StrictField.val y := by
  constructor
  · intro e
    rw [← (recovered x).2,← (recovered y).2,e]
  · intro e
    rw [encoded,encoded,e]

structure Checked : Prop where
  linked : Linked
  stores : ∀ x, Tight x → ∀ s, output (execute arm x s) = StrictField.toBytes x
  agrees : ∀ x, run x = FiatPoint.bytes x
  bytes : ∀ x, (run x).length = 32 ∧ little (run x) = StrictField.val x
  identity : ∀ x y, run x = run y ↔ StrictField.val x = StrictField.val y

theorem checked : Checked := ⟨sites,projected,correct,recovered,unique⟩

end Fastpq.Security.GuardPack
