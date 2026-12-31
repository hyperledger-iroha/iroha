import FastpqDeployLiftArithmetic
import FastpqDeployLiftInputs

/-! Follow the strict predicate from word 192 to 239, and then from 254
to 298 after the square and product calls. The first block moves the
fifth root limb out of X26. The second leaves X19 unmasked so that word
312 can propagate its carry. -/
namespace Fastpq.Security.DeployLiftEarly
open DeployLiftWords
open DeployLiftArithmetic
open StrictField (Fp Limbs B)
open GuardSave (CPU)
open GuardCarry (add sub double)
open GuardPowerSteps (Kept)
open DeployLiftInputs (Pending Twice)
open DeployOpeningCarry (Live start)
open WideStack (get put Stack)
open DecoderRefinement (little writeLE)
open DeployWords (strictEntry productEntry)
set_option maxRecDepth 22000
set_option maxHeartbeats 360000

def first (slide : Nat) (s : CPU) := run false slide s
def second (slide : Nat) (s : CPU) := run true slide s

structure State (e u : Fp) (s : CPU) : Prop where
  value : temp (start s).r = u.raw
  low : (s.reg 24).toNat%B = e.raw.a
  mid : (s.reg 23).toNat%B = e.raw.b
  high : (s.reg 27).toNat = e.raw.d
  a : read8 s.mem (s.sp+40) = e.raw.a
  b : read8 s.mem (s.sp+32) = e.raw.b
  c : read8 s.mem (s.sp+48) = e.raw.c
  d : read8 s.mem (s.sp+16) = e.raw.d
  last : read8 s.mem (s.sp+8) = e.raw.e

theorem State.shift {e u : Fp} {s t : CPU} (h : State e u s) (stk : t.sp = s.sp)
    (keep : Kept s.reg t.reg)
    (eq : ∀ i, s.sp+8 ≤ i → i < s.sp+56 → t.mem i = s.mem i) : State e u t := by
  have same (p : Nat) (lo : s.sp+8 ≤ p) (hi : p+8 ≤ s.sp+56) : read8 t.mem p = read8 s.mem p := by
    apply congrArg little
    apply List.map_congr_left
    intro j hj
    have := List.mem_range.mp hj
    exact eq _ (by omega) (by omega)
  unfold Kept at keep
  constructor
  · rw [← h.value]
    simp (disch := decide) only [temp,start,keep]
  all_goals simp (disch := omega) only [stk,same,keep,h.low,h.mid,h.high,h.a,h.b,h.c,h.d,h.last]

private theorem fits (n : Nat) (h : n ≤ B) : n.toUInt64.toNat = n :=
  GuardPowerBytes.repr (Nat.lt_of_le_of_lt h (by decide))

private theorem clip (n : Nat) : n.toUInt64.toNat%B = n%B := by
  rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_mod_of_dvd]
  exact ⟨8192,by decide⟩

theorem opening (s : CPU) (x : Fp) (live : Live x s) :
    (one (start s).r).2.2 = (double (sub GuardConstants.unit x)).raw := by
  let e := sub GuardConstants.unit x
  let p := GuardCarry.reversed x.raw (GuardCarry.base+1)
  have orig : GuardCarry.fold p = e.raw := GuardInline.reverse_eq x
  have ha : DeployOpeningCarry.firstCarry p%B = e.raw.a := congrArg Limbs.a orig
  have hb : DeployOpeningCarry.secondCarry p%B = e.raw.b := congrArg Limbs.b orig
  obtain ⟨l,m,a,b,c,d,j⟩ := live
  obtain ⟨fa,fb,fc,fd,fe⟩ := e.tight
  change s.reg 19 = (DeployOpeningCarry.firstCarry p).toUInt64 at l
  change s.reg 23 = (DeployOpeningCarry.secondCarry p).toUInt64 at m
  change s.reg 24 = e.raw.a.toUInt64 at a
  change s.reg 27 = e.raw.b.toUInt64 at b
  change s.reg 22 = e.raw.c.toUInt64 at c
  change s.reg 28 = e.raw.d.toUInt64 at d
  change s.reg 25 = e.raw.e.toUInt64 at j
  unfold one
  apply packedValue
  · simp only [start,l,m,c,d,j,clip,ha,hb,fits _ fc,fits _ fd,fits _ fe]
    rfl
  · simp only [start,a,fits _ fa];rfl
  · simp only [start,b,fits _ fb];rfl

def buffer (s : CPU) (e : Fp) :=
  put (scatter s.mem s.sp e.raw) (s.sp+24) (writeLE 8 (s.reg 26).toNat)

theorem saved (s : CPU) (e : Fp) :
    little (get (buffer s e) (s.sp+24) 8) = (s.reg 26).toNat := by
  rw [buffer,AffineFrame.read _ _ _ _ (CompactFields.width ..),
    CompactFields.little_write _ _ (s.reg 26).toNat_lt]

theorem outside (s : CPU) (e : Fp) (i : Nat) (h : i < s.sp+8 ∨ s.sp+56 ≤ i) :
    buffer s e i = s.mem i := by
  simp (disch := simp only [CompactFields.width];omega) only [buffer,scatter,WideStack.outside]

private theorem lane (m : Stack) (p n : Nat) (fit : n ≤ B) :
    little (get (put m p (writeLE 8 n)) p 8) = n := by
  rw [AffineFrame.read _ _ _ _ (CompactFields.width ..),
    CompactFields.little_write _ _ (Nat.lt_of_le_of_lt fit (by decide))]

private theorem shifted (s : CPU) (e : Fp) :
    get (scatter s.mem s.sp e.raw) (s.sp+464) 40 = get s.mem (s.sp+464) 40 := by
  simp (disch := simp only [CompactFields.width];omega) only [scatter,AffineFrame.apart]

private theorem captured (s t : CPU) (u e : Fp) (stk : t.sp = s.sp)
    (m : t.mem = buffer s e) (v : temp (start t).r = u.raw)
    (lo : (t.reg 24).toNat%B = e.raw.a) (mi : (t.reg 23).toNat%B = e.raw.b)
    (hi : (t.reg 27).toNat = e.raw.d) : State e u t := by
  obtain ⟨a,b,c,d,j⟩ := e.tight
  refine ⟨v,lo,mi,hi,?_,?_,?_,?_,?_⟩
  all_goals
    simp (disch := simp only [CompactFields.width];omega) only
      [stk,m,buffer,scatter,read8,AffineFrame.apart]
    apply lane
    assumption

private theorem tempFits (r : Registers) (x : Fp) (h : temp r = x.raw) :
    temp (fun i => (r i).toUInt64.toNat) = x.raw := by
  obtain ⟨a,b,c,d,e⟩ := x.tight
  rw [← h] at a b c d e ⊢
  simp only [temp] at a b c d e ⊢
  rw [fits _ a,fits _ b,fits _ c,fits _ d,fits _ e]

private theorem firstData (s : CPU) (x u : Fp) (l : Live x s)
    (arg : GuardPre.read s.mem (s.sp+464) = some u) :
    let e := double (sub GuardConstants.unit x)
    State e (double u) (final false s) ∧ (final false s).mem = buffer s e := by
  have ab := firstBlock s.sp (start s)
  have bc := secondBlock s.sp (mid false s)
  change (let t := mid false s; let v := one (start s).r; t.mem = scatter s.mem s.sp v.2.2 ∧
    t.r 24 = v.1 ∧ t.r 23 = v.2.1 ∧ t.r 27 = v.2.2.d ∧ t.r 14 = 19 ∧ t.r 26 = (s.reg 26).toNat) at ab
  change (let t := endFrame false s; let g := mid false s;
    temp t.r = doubleAt (field s.sp g 464) (g.r 14) ∧
    t.mem = put g.mem (s.sp+24) (writeLE 8 (g.r 26)) ∧
    t.r 24 = g.r 24 ∧ t.r 23 = g.r 23 ∧ t.r 27 = g.r 27) at bc
  unfold final
  generalize endFrame false s = t at bc ⊢
  generalize mid false s = g at ab bc
  let e := double (sub GuardConstants.unit x)
  let v := one (start s).r
  have raw : v.2.2 = e.raw := opening s x l
  obtain ⟨mem,ra,rb,rd,mult,high⟩ := ab
  change g.mem = scatter s.mem s.sp v.2.2 at mem
  change g.r 24 = v.1 at ra
  change g.r 23 = v.2.1 at rb
  change g.r 27 = v.2.2.d at rd
  change g.r 14 = 19 at mult
  change g.r 26 = (s.reg 26).toNat at high
  rw [raw] at mem rd
  have arg' : field s.sp g 464 = u.raw := by
    apply loaded
    rw [mem,GuardPre.read,shifted]
    exact arg
  obtain ⟨vu,mt,ca,cb,cd⟩ := bc
  rw [arg',mult] at vu
  rw [mem,high] at mt
  have out : (DeployOpeningCarry.finish s (count false) t).mem = buffer s e := mt
  refine ⟨captured s _ _ e rfl out (tempFits t.r (double u) vu) ?_ ?_ ?_,out⟩
  · change (t.r 24).toUInt64.toNat%B = _
    rw [clip,show t.r 24 = v.1 from ca.trans ra]
    exact congrArg Limbs.a raw
  · change (t.r 23).toUInt64.toNat%B = _
    rw [clip,show t.r 23 = v.2.1 from cb.trans rb]
    exact congrArg Limbs.b raw
  · change (t.r 27).toUInt64.toNat = _
    rw [show t.r 27 = e.raw.d from cd.trans rd]
    exact fits _ e.tight.2.2.2.1

theorem initial (slide : Nat) (s : CPU) (x u : Fp)
    (pos : s.pc = slide+strictEntry+4*192) (room : s.sp+816 < 2^64)
    (valid : slide+productEntry+520 < 2^64) (l : Live x s)
    (arg : GuardPre.read s.mem (s.sp+464) = some u) :
    ∃ t, first slide s = some t ∧ t.sp = s.sp ∧ t.pc = slide+strictEntry+4*239 ∧
      t.reg 20 = s.reg 20 ∧ t.reg 21 = s.reg 21 ∧ t.reg 29 = s.reg 29 ∧
      State (double (sub GuardConstants.unit x)) (double u) t ∧
      little (get t.mem (s.sp+24) 8) = (s.reg 26).toNat ∧
      (∀ i, i < s.sp+8 ∨ s.sp+56 ≤ i → t.mem i = s.mem i) := by
  obtain ⟨a,b,c⟩ := preserved false s
  obtain ⟨h,m⟩ := firstData s x u l arg
  exact ⟨final false s,issued false slide s pos room valid,rfl,congrArg (·+4*47) pos,
    a,b,c,h,by rw [m];exact saved _ _,by rw [m];exact outside _ _⟩

private theorem pendingFits (r : Registers) (y : Fp) (p : Limbs) (h : pending r = y.raw)
    (n : r 19 = DeployOpeningCarry.secondCarry p) (c : r 26 = p.c%B) :
    Pending (fun i => (r i).toUInt64) y := by
  have b : (r 19).toUInt64.toNat = r 19 := by
    rw [n]
    exact GuardPowerBytes.repr (Nat.mod_lt _ (by decide : 0 < 2^64))
  have k : (r 26).toUInt64.toNat = r 26 := fits _ (by rw [c]; exact Nat.le_of_lt (Nat.mod_lt _ (by decide : 0 < B)))
  obtain ⟨fa,_,_,fd,fe⟩ := y.tight
  rw [← h] at fa fd fe
  unfold pending at h fa fd fe
  constructor
  · exact (fits _ fa).trans (congrArg Limbs.a h)
  · simp only [b];exact congrArg Limbs.b h
  · simp only [b,k];exact congrArg Limbs.c h
  · exact (fits _ fd).trans (congrArg Limbs.d h)
  · exact (fits _ fe).trans (congrArg Limbs.e h)

private theorem twiceFits {s t : CPU} {e u : Fp} (h : State e u s) (stk : t.sp = s.sp)
    (m : t.mem = GuardPre.write s.mem (s.sp+336) (double e))
    (k : (t.reg 27).toNat = e.raw.e) : Twice t e := by
  have word (p : Nat) (lo : p+8 ≤ 336) :
      (ChallengeStack.word t.mem (t.sp+p)).toNat = read8 s.mem (s.sp+p) := by
    have b := (CompactFields.write_little (get s.mem (s.sp+p) 8)).2
    rw [KeyStoreOps.width] at b
    rw [ChallengeStack.word,m,GuardPre.write,stk,AffineFrame.apart _ _ _ _ _ (.inl (by omega))]
    exact GuardPowerBytes.repr b
  constructor
  · exact (word _ (by decide)).trans h.a
  · exact (word _ (by decide)).trans h.b
  · exact (word _ (by decide)).trans h.c
  · exact (word _ (by decide)).trans h.d
  · exact k

private theorem secondData (s : CPU) (e u k : Fp) (h : State e u s)
    (arg : GuardPre.read s.mem (s.sp+336) = some k) :
    let t := final true s
    Pending t.reg (add u k) ∧ Twice t e ∧
    t.mem = GuardPre.write s.mem (s.sp+336) (double e) := by
  have ab := thirdBlock s.sp (start s)
  have bc := fourthBlock s.sp (mid true s)
  change (let t := mid true s
          let p := GuardCarry.propagate (mixed (temp (start s).r) (field s.sp (start s) 336))
          pending t.r = GuardCarry.fold p ∧ t.r 19 = DeployOpeningCarry.secondCarry p ∧
          t.r 26 = p.c%B ∧ t.r 14 = 19 ∧ t.mem = s.mem ∧
          t.r 24 = (s.reg 24).toNat ∧ t.r 23 = (s.reg 23).toNat ∧ t.r 27 = (s.reg 27).toNat) at ab
  change (let t := endFrame true s; let g := mid true s
          t.mem = put g.mem (s.sp+336) (DeployRootNeg.bytes (two s.sp g).2.2) ∧
          t.r 27 = read8 g.mem (s.sp+8) ∧ pending t.r = pending g.r ∧
          t.r 19 = g.r 19 ∧ t.r 26 = g.r 26) at bc
  unfold final
  generalize endFrame true s = t at bc ⊢
  generalize mid true s = g at ab bc
  have data := loaded s.sp (start s) 336 k arg
  simp only [h.value,data,mixedEq] at ab
  obtain ⟨p,n,c,mult,mem,lo,mi,hi⟩ := ab
  obtain ⟨out,back,stable,low,high⟩ := bc
  have val : (two s.sp g).2.2 = (double e).raw := by
    apply secondValue _ _ _ _ mult
    rw [mem,lo,mi,hi,h.low,h.mid,h.c,h.high,h.last]
  rw [val,mem] at out
  rw [mem,h.last] at back
  refine ⟨pendingFits t.r (add u k) _ (stable.trans p) (low.trans n) (high.trans c),
    twiceFits h rfl out ?_,out⟩
  change (t.r 27).toUInt64.toNat = _
  rw [back]
  exact fits _ e.tight.2.2.2.2

theorem combined (slide : Nat) (s : CPU) (e u k : Fp)
    (pos : s.pc = slide+strictEntry+4*254) (room : s.sp+816 < 2^64)
    (valid : slide+productEntry+520 < 2^64) (live : State e u s)
    (arg : GuardPre.read s.mem (s.sp+336) = some k) :
    ∃ t, second slide s = some t ∧ t.sp = s.sp ∧ t.pc = slide+strictEntry+4*298 ∧
      t.reg 20 = s.reg 20 ∧ t.reg 21 = s.reg 21 ∧ t.reg 29 = s.reg 29 ∧
      Pending t.reg (add u k) ∧ Twice t e ∧
      t.mem = GuardPre.write s.mem (s.sp+336) (double e) := by
  obtain ⟨a,b,c⟩ := preserved true s
  exact ⟨final true s,issued true slide s pos room valid,rfl,congrArg (·+4*44) pos,
    a,b,c,secondData s e u k live arg⟩

#print axioms State.shift
#print axioms opening
#print axioms saved
#print axioms outside
#print axioms initial
#print axioms combined
end Fastpq.Security.DeployLiftEarly
