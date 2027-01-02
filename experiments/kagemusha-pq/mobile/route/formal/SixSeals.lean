import PacketHybrid

/-!
A finite conditional hybrid with three compressed publications in each of
two parents, followed by replacement of the two masked packets. The order
within a parent is source, product, diagonal. Each conditional kernel may
depend on the full nonseal tape and all earlier published seals. The third
plaintext may in particular depend on the already formed masked packet.

All effects of seal coins on the observation must factor through these
publications. Packet replacement uses the same intermediate transcript
mass table, including acceptance or rejection. The exact pushforward and
conditional coin hypotheses are premises, as in PacketHybrid. No retry
leakage, authentication, hash property, or implementation theorem follows.
-/
namespace Hider.SixSeals
open Lean.Grind PacketHybrid

variable {A B C T Ω : Type} {xs : List A} {ys : List B}
variable {n m a b : Int}

/-- Keep the exact integer count of draws instead of rounding each
composition to a power of two. The denominator remains n. -/
structure Law (xs : List A) (n count : Int) extends Kernel xs n where
  positive : 0 < n
  close : 2^224 * deltaSum xs real ideal < 2*n*count

def single (hn : 0 < n) (p : Seal xs n) : Law xs n 1 where
  toKernel := p.toKernel
  positive := hn
  close := by simpa only [Int.mul_one] using p.close

private theorem step (x y u v : Int) (hy : 0 ≤ y) (hu : 0 ≤ u) :
    mag (x*u-y*v) ≤ mag (x-y)*u + y*mag (u-v) := by
  rw [show x*u-y*v = (x-y)*u + y*(u-v) by grind]
  have addmag (i j : Int) : mag (i+j) ≤ mag i + mag j := by unfold mag; omega
  have mulmag (i j : Int) : mag (i*j) = mag i * mag j := by
    simp only [mag,Int.natAbs_mul,Int.natCast_mul]
  have py : mag y = y := by unfold mag; omega
  have pu : mag u = u := by unfold mag; omega
  simpa only [mulmag,py,pu] using addmag ((x-y)*u) (y*(u-v))

private theorem split (p : Law xs n a) (s : A → Law ys m b) (hm : 0 < m) :
    2^224 * deltaSum (grid xs ys)
      (sequential p.real (fun x => (s x).real))
      (sequential p.ideal (fun x => (s x).ideal)) < 2*(n*m)*(a+b) := by
  let q : Int := 2^224
  have hq : 0 ≤ q := by decide +kernel
  have row (x : A) :
      q * total ys (fun y => mag (p.real x * (s x).real y - p.ideal x * (s x).ideal y)) ≤
        q * mag (p.real x - p.ideal x) * m + p.ideal x * (2*m*b) := by
    have h := mono ys _ _ (fun y => step (p.real x) (p.ideal x)
      ((s x).real y) ((s x).ideal y) (p.ip x) ((s x).rp y))
    rw [add,scale,(s x).rt,scale] at h
    have r := Int.mul_le_mul_of_nonneg_left h hq
    have t := Int.mul_le_mul_of_nonneg_left (Int.le_of_lt (s x).close) (p.ip x)
    change p.ideal x * (q * total ys (fun y => mag ((s x).real y - (s x).ideal y))) ≤ _ at t
    grind
  unfold deltaSum sequential
  rw [grid_sum]
  have r := mono xs _ _ row
  rw [scale,add,times,scale,times,p.it] at r
  have k := Int.mul_lt_mul_of_pos_right p.close hm
  unfold deltaSum at k
  change q * total xs (fun i => mag (p.real i - p.ideal i)) * m < _ at k
  change q * _ < _
  grind

/-- Bind a second finite kernel after observing the entire first
publication. The denominators multiply and the error counts add. -/
def bind (p : Law xs n a) (s : A → Law ys m b) (hm : 0 < m) :
    Law (grid xs ys) (n*m) (a+b) where
  real := sequential p.real (fun x => (s x).real)
  ideal := sequential p.ideal (fun x => (s x).ideal)
  rp := fun w => Int.mul_nonneg (p.rp w.1) ((s w.1).rp w.2)
  ip := fun w => Int.mul_nonneg (p.ip w.1) ((s w.1).ip w.2)
  rt := by simp only [sequential,grid_sum,scale,fun x => (s x).rt,times,p.rt]
  it := by simp only [sequential,grid_sum,scale,fun x => (s x).it,times,p.it]
  positive := Int.mul_pos p.positive hm
  close := split p s hm

abbrev Triple (C : Type) := (C × C) × C
def triples (out : List C) := grid (grid out out) out

variable {out : List C}

def parent (hn : 0 < n) (early : Seal out n) (late : C → Seal out n)
    (diagonal : C × C → Seal out n) : Law (triples out) ((n*n)*n) 3 :=
  bind (bind (single hn early) (fun x => single hn (late x)) hn)
    (fun x => single hn (diagonal x)) hn

/-- All three publications of the first parent may affect every draw
of the second. The two denominators have not been rescaled. -/
def six (first : Law (triples out) ((n*n)*n) 3)
    (next : Triple C → Law (triples out) ((n*n)*n) 3) :
    Law (grid (triples out) (triples out)) (((n*n)*n)*((n*n)*n)) 6 :=
  bind first next first.positive

variable [DecidableEq Ω] {N : Int} {f g : Ω → Int}

/-- A common tape mixes the conditional experiments with nonnegative
integer weights. All uses of the private seal draws in the observed
transcript must pass through the advertised kernel publications. -/
structure Mixture (f g : Ω → Int) (draw : T → Law xs n a) (N : Int) where
  tapes : List T
  weight : T → Int
  nz : ∀ t, 0 ≤ weight t
  norm : total tapes weight * n = N
  emit : T × A → Ω
  image : ∀ z, f z - g z = total (grid tapes xs)
    (fun w => hit (emit w) z *
       (weight w.1 * ((draw w.1).real w.2 - (draw w.1).ideal w.2)))

/-- Integer masses keep at least one unit of slack on every row. A
positive total denominator therefore preserves the strict inequality. -/
theorem strict_mix {draw : T → Law xs n a} (visible : List Ω) (ho : full visible)
    (H : Mixture f g draw N) (hn : 0 < N) :
    2^224 * deltaSum visible f g < 2*N*a := by
  let err := fun w : T × A => H.weight w.1 * ((draw w.1).real w.2 - (draw w.1).ideal w.2)
  have image : deltaSum visible f g = published (grid H.tapes xs) visible H.emit err := by
    simp only [deltaSum,H.image,published,err]
  rw [image]
  apply Int.lt_of_le_of_lt (Int.mul_le_mul_of_nonneg_left
    (postprocess (grid H.tapes xs) visible H.emit err ho)
    (show 0 ≤ (2:Int)^224 by decide +kernel))
  have hm (t : T) (x : A) :
      mag (err (t,x)) = H.weight t * mag ((draw t).real x - (draw t).ideal x) := by
    have hp : mag (H.weight t) = H.weight t := by unfold mag; have := H.nz t; omega
    simp only [err,mag,Int.natAbs_mul,Int.natCast_mul]
    rw [show (↑(H.weight t).natAbs : Int) = H.weight t from hp]
  have row (t : T) :
      2^224 * total xs (fun x => mag (err (t,x))) ≤ H.weight t * (2*n*a-1) := by
    simp only [hm,scale]
    rw [Int.mul_left_comm]
    apply Int.mul_le_mul_of_nonneg_left _ (H.nz t)
    have h := (draw t).close
    unfold deltaSum at h
    omega
  have r := mono H.tapes _ _ row
  rw [scale,times] at r
  rw [grid_sum]
  apply Int.lt_of_le_of_lt r
  have hw : 0 < total H.tapes H.weight := by
    have hw := nn H.tapes _ H.nz
    have h := H.norm
    by_cases hz : total H.tapes H.weight = 0
    · rw [hz,Int.zero_mul] at h
      omega
    · omega
  conv => rhs; rw [← H.norm]
  grind

variable {p : Plan (2^223)} {draw : T → Law xs n 6}

omit [DecidableEq Ω] in
private theorem triangle (visible : List Ω) (f mid g : Ω → Int) :
    deltaSum visible f g ≤ deltaSum visible f mid + deltaSum visible mid g := by
  unfold deltaSum
  rw [← add]
  apply mono
  intro z
  unfold mag
  omega

/-- Six seal draws cost strictly less than six units, the two masked
packets cost at most two, and both changes use the same intermediate law. -/
theorem before (visible : List Ω) (ho : full visible) (mid : Ω → Int)
    (packets : Change mid g p N) (seals : Mixture f mid draw N)
    (hn : 0 < N) : 2^221 * deltaSum visible f g < 2*N := by
  have h1 := strict_mix visible ho seals hn
  have h2 := PacketHybrid.lift visible ho packets (by decide +kernel)
  have h3 := triangle visible f mid g
  simp only [Int.reducePow] at h1 h2 ⊢
  omega

omit [DecidableEq Ω] in
private theorem massGap (ys : List Ω) (f g : Ω → Int) :
    total ys g - total ys f ≤ deltaSum ys f g := by
  unfold deltaSum mag
  induction ys with
  | nil => simp [total]
  | cons x ys ih =>
    simp only [total]
    omega

/-- Conditional total variation after the reference law accepts at least
half the mass. No retries or other side observations are included. -/
theorem accepted (yes no : List Ω) (ho : full (yes ++ no)) (mid : Ω → Int)
    (packets : Change mid g p N) (seals : Mixture f mid draw N)
    (hn : 0 < N) (nonneg : ∀ z, 0 ≤ f z)
    (fnorm : total (yes ++ no) f = N) (gnorm : total (yes ++ no) g = N)
    (a b : Int) (fa : total yes f = a) (gb : total yes g = b)
    (prob : N ≤ 2*b) :
    0 < a ∧ 2^220 * total yes (fun x => mag (b*f x - a*g x)) < 2*a*b := by
  have prior := before (yes ++ no) ho mid packets seals hn
  have pb : 0 < b := by omega
  have pa : 0 < a := by
    have v := massGap yes f g
    have w : 0 ≤ deltaSum no f g := nn no _ (fun _ => Int.natCast_nonneg _)
    rw [gb,fa] at v
    unfold deltaSum at prior v w
    simp only [append,Int.reducePow] at prior
    omega
  refine ⟨pa, ?_⟩
  have post := condition yes no f g a b N pa pb nonneg fa gb fnorm gnorm
  have h := Int.mul_lt_mul_of_pos_left prior pa
  have k := Int.mul_le_mul_of_nonneg_left prob (Int.le_of_lt pa)
  have twice : (2 : Int)^221 = 2 * (2 : Int)^220 := by decide +kernel
  rw [twice] at h
  have u := Int.mul_le_mul_of_nonneg_left post (show 0 ≤ (2 : Int)^220 by decide +kernel)
  grind

section
open MaskedView
variable {F Y U : Type} [Field F] [DecidableEq Y] [DecidableEq (Words F 12)]
variable [DecidableEq (Free F)] [DecidableEq (Draw F)] [DecidableEq (Coins F)]
variable (cs : Alphabet (Words F 12) (prime^12)) (ys : Alphabet Y (2^384))
variable (rp : Alphabet (Coins F) (prime^29)) (sp : Alphabet (Draw F) (prime^28))
variable (zp : Alphabet (Free F) (prime^16))
variable [DecidableEq (Seed F)] [DecidableEq (Out F)] [DecidableEq (Source F)]
variable (rs : Alphabet (Source F) (prime^21)) (ss : Alphabet (Seed F) (prime^20))
variable (zs : Alphabet (Out F) (prime^8)) [DecidableEq C] (out : List C)

/-- Every component supplies the exact finite model used by
PacketHybrid.compress. Later inputs may depend on all earlier seals. -/
structure Picks (U : Type) where
  early : U → Compressed ys rs ss zs out
  late : U → C → Compressed ys rs ss zs out
  diagonal : U → C × C → Compressed ys rs ss zs out
  nextEarly : U → Triple C → Compressed ys rs ss zs out
  nextLate : U → Triple C → C → Compressed ys rs ss zs out
  nextDiagonal : U → Triple C → C × C → Compressed ys rs ss zs out

def denom₆ (d : Int) := ((d*d)*d)*((d*d)*d)

/-- The same 21 source, 20 seed and 8 output words per draw as in
PacketHybrid. The denominator is the sixth power of their common mass. -/
def kernels (h : full out) (picks : Picks ys rs ss zs out U) (t : U) :
    Law (grid (triples out) (triples out))
      (denom₆ (size rs.xs * size ss.xs * size zs.xs)) 6 :=
  let run := PacketHybrid.compress cs ys rs ss zs out h
  have hn : 0 < size rs.xs * size ss.xs * size zs.xs := by
    rw [rs.count,ss.count,zs.count]; decide +kernel
  six (parent hn (run (picks.early t)) (fun x => run (picks.late t x))
    (fun x => run (picks.diagonal t x)))
    (fun w => parent hn (run (picks.nextEarly t w)) (fun x => run (picks.nextLate t w x))
      (fun x => run (picks.nextDiagonal t w x)))

/-- Both bounds refer to one finite transcript space and a common
intermediate mass table. First replace the six seals, leaving packets
real. Then replace the two packets. The two tape factorizations need
not be the same. The acceptance event must have reference mass ≥ N/2. -/
theorem combined (h : full out) (packet : Packets F Y T) (draws : Picks ys rs ss zs out U)
    (yes no : List Ω) (all : full (yes ++ no)) (obs : Kernel (yes ++ no) N) (mid : Ω → Int)
    (packets : Change mid obs.ideal (packetPlan cs ys rp sp zp packet) N)
    (seals : Mixture obs.real mid (kernels cs ys rs ss zs out h draws) N)
    (hn : 0 < N) (prob : N ≤ 2 * total yes obs.ideal) :
    let a := total yes obs.real
    let b := total yes obs.ideal
    (2^224 * deltaSum (yes ++ no) obs.real mid < 2*N*6) ∧
    (2^221 * deltaSum (yes ++ no) obs.real obs.ideal < 2*N) ∧
    0 < a ∧
    2^220 * total yes (fun x => mag (b*obs.real x - a*obs.ideal x)) < 2*a*b := by
  exact ⟨strict_mix _ all seals hn, before _ all mid packets seals hn,
    accepted yes no all mid packets seals hn obs.rp obs.rt obs.it _ _ rfl rfl prob⟩

end
end Hider.SixSeals

#print axioms Hider.SixSeals.single
#print axioms Hider.SixSeals.bind
#print axioms Hider.SixSeals.parent
#print axioms Hider.SixSeals.six
#print axioms Hider.SixSeals.strict_mix
#print axioms Hider.SixSeals.before
#print axioms Hider.SixSeals.accepted
#print axioms Hider.SixSeals.kernels
#print axioms Hider.SixSeals.combined
