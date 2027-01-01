import MaskedParents

/-!
A conditional hybrid on one finite public transcript, including rejection.
First replace the two compressed seals per parent. With all nonseal tapes
fixed, each seal has a fresh conditional law indexed by earlier publications.
Recompute the visible wrapper as a deterministic function of the published
inner seal and the fixed tape. No disclosure from hidden seal coins is
allowed. Then use the reindexing in PrefixSeed to represent the two
packets by the experiment of MaskedView.parents with the seals already
replaced. The two tape decompositions must give the same intermediate public
table. These are explicit premises. Establishing correspondence to a protocol is separate.
-/
namespace Hider.PacketHybrid
open Lean.Grind

/-- An integer mass difference with denominator n and TV below 1/q. -/
structure Difference {A : Type} (xs : List A) (q n : Int) where
  err : A → Int
  bound : q * total xs (fun x => mag (err x)) < 2*n

section
open MaskedView
variable {F Y : Type} [Field F] [DecidableEq Y] [DecidableEq (Words F 12)]
variable [DecidableEq (Free F)] [DecidableEq (Draw F)] [DecidableEq (Coins F)]

/-- The packet tag itself and the seed stay in the intermediate view. -/
def twoPackets (rs : List (Coins F)) (ss : List (Draw F)) (ys : List Y)
    (zs : List (Free F)) (cs : List (Words F 12))
    (tag : Coins F → Y) (h : Y → Draw F → Free F)
    (tag₂ : View F Y → Coins F → Y) (h₂ : View F Y → Y → Draw F → Free F)
    (hr : full rs) (hs : full ss) (hc : full cs) (hy : full ys) (hz : full zs)
    (nr : size rs = prime^29) (ns : size ss = prime^28) (nc : size cs = prime^12)
    (ny : size ys = 2^384) (nz : size zs = prime^16) :
    Difference (grid (space ss ys zs) (space ss ys zs)) (2^223)
      (mass rs ss zs * mass rs ss zs) where
  err w :=
    sequential (actual rs zs tag h) (fun x => actual rs zs (tag₂ x) (h₂ x)) w -
    sequential (reference rs tag) (fun x => reference rs (tag₂ x)) w
  bound := by
    rw [← Int.mul_assoc]
    exact parents rs ss ys zs tag h cs tag₂ h₂ hr hs hc hy hz nr ns nc ny nz
end

/-- Each kernel has normalized integer masses in both experiments. -/
structure Kernel {C : Type} (xs : List C) (n : Int) where
  real : C → Int
  ideal : C → Int
  rp : ∀ c, 0 ≤ real c
  ip : ∀ c, 0 ≤ ideal c
  rt : total xs real = n
  it : total xs ideal = n

structure Seal {C : Type} (xs : List C) (n : Int) extends Kernel xs n where
  close : 2^224 * deltaSum xs real ideal < 2*n

section
variable {F Y C : Type} [Field F] [DecidableEq Y] [DecidableEq C]
variable [DecidableEq (Seed F)] [DecidableEq (Words F 12)] [DecidableEq (Out F)]
variable [DecidableEq (Source F)]

/-- Apply the compressed-seal theorem when the conditional public mass
difference is the image of the specified real and reference experiments. -/
def sealKernel (ss : List (Seed F)) (cs : List (Words F 12)) (zs : List (Out F))
    (rs : List (Source F)) (ys : List Y) (tag : Source F → Y) (m : Out F)
    (out : List C) (hash : Y × Seed F × Out F → C)
    (ho : full out) (hr : full rs) (hs : full ss) (hc : full cs) (hy : full ys) (hz : full zs)
    (nr : size rs = prime^21) (ns : size ss = prime^20) (nc : size cs = prime^12)
    (ny : size ys = 2^384) (nz : size zs = prime^8)
    (k : Kernel out (size rs * size ss * size zs))
    (model : ∀ c, k.real c - k.ideal c =
      total (space ss ys zs) (fun w => hit (hash w) c * deviation rs zs tag (cipher m) w)) :
    Seal out (size rs * size ss * size zs) where
  toKernel := k
  close := by
    have q := published_distance ss cs zs rs ys tag m out hash ho hr hs hc hy hz nr ns nc ny nz
    simpa only [deltaSum,model,denom,published,Int.mul_assoc] using q
end

variable {C : Type} {xs : List C} {n : Int}
private def pair (p : Seal xs n) (s : C → Seal xs n) : Kernel (grid xs xs) (n*n) where
  real := sequential p.real (fun x => (s x).real)
  ideal := sequential p.ideal (fun x => (s x).ideal)
  rp := fun w => Int.mul_nonneg (p.rp w.1) ((s w.1).rp w.2)
  ip := fun w => Int.mul_nonneg (p.ip w.1) ((s w.1).ip w.2)
  rt := by
    simp only [sequential,grid_sum,scale,fun x => (s x).rt,times,p.rt]
  it := by
    simp only [sequential,grid_sum,scale,fun x => (s x).it,times,p.it]

private theorem pair_close (hn : 0 < n) (p : Seal xs n) (s : C → Seal xs n) :
    2^223 * deltaSum (grid xs xs) (pair p s).real (pair p s).ideal < 2*(n*n) := by
  rw [← Int.mul_assoc]
  exact two_draws xs xs p.real p.ideal (fun x => (s x).real) (fun x => (s x).ideal)
    n hn p.ip (fun x => (s x).rp) p.it (fun x => (s x).rt) p.close (fun x => (s x).close)

/-- Early and late seal kernels per parent. Each is allowed to depend
on every preceding seal publication. -/
def fourSeals (hn : 0 < n) (p : Seal xs n) (s : C → Seal xs n)
    (p₂ : C × C → Seal xs n) (s₂ : C × C → C → Seal xs n) :
    Difference (grid (grid xs xs) (grid xs xs)) (2^222) ((n*n)*(n*n)) where
  err w :=
    sequential (pair p s).real (fun x => (pair (p₂ x) (s₂ x)).real) w -
    sequential (pair p s).ideal (fun x => (pair (p₂ x) (s₂ x)).ideal) w
  bound := by
    rw [← Int.mul_assoc]
    exact two_parents (grid xs xs) (grid xs xs) (pair p s).real (pair p s).ideal
      (fun x => (pair (p₂ x) (s₂ x)).real) (fun x => (pair (p₂ x) (s₂ x)).ideal)
      (n*n) (Int.mul_pos hn hn) (pair p s).ip (fun x => (pair (p₂ x) (s₂ x)).rp)
      (pair p s).it (fun x => (pair (p₂ x) (s₂ x)).rt)
      (pair_close hn p s) (fun x => pair_close hn (p₂ x) (s₂ x))

structure Plan (q : Int) where
  Tape : Type
  State : Type
  states : List State
  d : Int
  step : Tape → Difference states q d

variable {Ω : Type} [DecidableEq Ω]

/-- Mix conditional experiments over nonnegative tape weights.
All public effects of a local draw must pass through its stated observation.
A common denominator can be reached by scaling the tape weights. -/
structure Change (f g : Ω → Int) {q : Int} (P : Plan q) (N : Int) where
  tapes : List P.Tape
  weight : P.Tape → Int
  nz : ∀ t, 0 ≤ weight t
  norm : total tapes weight * P.d = N
  emit : P.Tape × P.State → Ω
  image : ∀ z, f z - g z = total (grid tapes P.states)
    (fun w => hit (emit w) z * (weight w.1 * (P.step w.1).err w.2))

variable {f g : Ω → Int} {q N : Int} {P : Plan q}
theorem lift (out : List Ω) (ho : full out) (H : Change f g P N) (hq : 0 ≤ q) :
    q * deltaSum out f g ≤ 2*N := by
  let err := fun w : P.Tape × P.State => H.weight w.1 * (P.step w.1).err w.2
  have image : deltaSum out f g = published (grid H.tapes P.states) out H.emit err := by
    simp only [deltaSum,H.image,published,err]
  rw [image]
  apply Int.le_trans (Int.mul_le_mul_of_nonneg_left
    (postprocess (grid H.tapes P.states) out H.emit err ho) hq)
  have hm (t : P.Tape) (x : P.State) :
      mag (err (t,x)) = H.weight t * mag ((P.step t).err x) := by
    have hp : mag (H.weight t) = H.weight t := by unfold mag; have := H.nz t; omega
    simp only [err,mag,Int.natAbs_mul,Int.natCast_mul]
    rw [show (↑(H.weight t).natAbs : Int) = H.weight t from hp]
  have row (t : P.Tape) :
      q * total P.states (fun x => mag (err (t,x))) ≤ H.weight t * (2*P.d) := by
    simp only [hm,scale]
    rw [Int.mul_left_comm]
    exact Int.mul_le_mul_of_nonneg_left (Int.le_of_lt (P.step t).bound) (H.nz t)
  have r := mono H.tapes _ _ row
  rw [scale,times,Int.mul_left_comm,H.norm] at r
  rw [grid_sum]
  exact r

omit [DecidableEq Ω] in
private theorem triangle (out : List Ω) (f m g : Ω → Int) :
    deltaSum out f g ≤ deltaSum out f m + deltaSum out m g := by
  unfold deltaSum
  rw [← add]
  apply mono
  intro z
  unfold mag
  omega

variable {p : Plan (2^223)} {s : Plan (2^222)}

/-- Use fourSeals for the first change, twoPackets for the second.
The same intermediate table m is required on both sides. The two changes
can have different tape spaces and different internal denominators. -/
theorem before (out : List Ω) (ho : full out) (m : Ω → Int)
    (packets : Change m g p N) (seals : Change f m s N)
    (hn : 0 < N) : 2^221 * deltaSum out f g < 2*N := by
  have p := lift out ho packets (by decide +kernel)
  have s := lift out ho seals (by decide +kernel)
  have t := triangle out f m g
  simp only [Int.reducePow] at p s ⊢
  omega

omit [DecidableEq Ω] in
private theorem massGap (xs : List Ω) (f g : Ω → Int) :
    total xs g - total xs f ≤ deltaSum xs f g := by
  unfold deltaSum mag
  induction xs with
  | nil => simp [total]
  | cons x xs ih =>
    simp only [total]
    omega

/-- yes and no partition the same public transcript space under both laws.
Only the reference acceptance probability needs to be at least one half.
Positive real acceptance follows. No retry leakage is covered. -/
theorem accepted (yes no : List Ω) (ho : full (yes ++ no)) (m : Ω → Int)
    (packets : Change m g p N) (seals : Change f m s N)
    (hn : 0 < N) (nonneg : ∀ z, 0 ≤ f z)
    (fnorm : total (yes ++ no) f = N) (gnorm : total (yes ++ no) g = N)
    (a b : Int) (fa : total yes f = a) (gb : total yes g = b)
    (prob : N ≤ 2*b) :
    0 < a ∧ 2^220 * total yes (fun x => mag (b*f x - a*g x)) < 2*a*b := by
  have prior := before (yes ++ no) ho m packets seals hn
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

/-- A complete enumeration of a finite alphabet of the specified size. -/
structure Alphabet (A : Type) [DecidableEq A] (n : Int) where
  xs : List A
  all : full xs
  count : size xs = n

variable {F Y : Type} [Field F] [DecidableEq Y] [DecidableEq (Words F 12)]
variable [DecidableEq (Free F)] [DecidableEq (Draw F)] [DecidableEq (Coins F)]
variable (cs : Alphabet (Words F 12) (prime^12)) (ys : Alphabet Y (2^384))

structure Packets (F Y T : Type) where
  tag : T → Coins F → Y
  offset : T → Y → Draw F → Free F
  nextTag : T → View F Y → Coins F → Y
  nextOffset : T → View F Y → Y → Draw F → Free F

variable {T U : Type}
variable (rp : Alphabet (Coins F) (prime^29)) (sp : Alphabet (Draw F) (prime^28))
variable (zp : Alphabet (Free F) (prime^16))

def packetPlan (picks : Packets F Y T) : Plan (2^223) where
  Tape := T
  State := View F Y × View F Y
  states := grid (space sp.xs ys.xs zp.xs) (space sp.xs ys.xs zp.xs)
  d := mass rp.xs sp.xs zp.xs * mass rp.xs sp.xs zp.xs
  step t := twoPackets rp.xs sp.xs ys.xs zp.xs cs.xs (picks.tag t) (picks.offset t)
    (picks.nextTag t) (picks.nextOffset t) rp.all sp.all cs.all ys.all zp.all
    rp.count sp.count cs.count ys.count zp.count

variable [DecidableEq (Seed F)] [DecidableEq (Out F)] [DecidableEq (Source F)]
variable (rs : Alphabet (Source F) (prime^21)) (ss : Alphabet (Seed F) (prime^20))
variable (zs : Alphabet (Out F) (prime^8)) [DecidableEq C] (out : List C)

/-- The observable law of one conditional seal draw is required to have
the indicated pushforward difference. No distance estimate is assumed. -/
structure Compressed where
  tag : Source F → Y
  plaintext : Out F
  hash : Y × Seed F × Out F → C
  k : Kernel out (size rs.xs * size ss.xs * size zs.xs)
  model : ∀ c, k.real c - k.ideal c = total (space ss.xs ys.xs zs.xs)
    (fun w => hit (hash w) c * deviation rs.xs zs.xs tag (cipher plaintext) w)

def compress (h : full out) (draw : Compressed ys rs ss zs out) :
    Seal out (size rs.xs * size ss.xs * size zs.xs) :=
  sealKernel ss.xs cs.xs zs.xs rs.xs ys.xs draw.tag draw.plaintext out draw.hash
    h rs.all ss.all cs.all ys.all zs.all rs.count ss.count cs.count ys.count zs.count
    draw.k draw.model

structure Seals (U : Type) where
  early : U → Compressed ys rs ss zs out
  late : U → C → Compressed ys rs ss zs out
  nextEarly : U → C × C → Compressed ys rs ss zs out
  nextLate : U → C × C → C → Compressed ys rs ss zs out

def sealPlan (h : full out) (picks : Seals ys rs ss zs out U) : Plan (2^222) where
  Tape := U
  State := (C × C) × (C × C)
  states := grid (grid out out) (grid out out)
  d := let d := size rs.xs * size ss.xs * size zs.xs
       (d*d)*(d*d)
  step t :=
    let draw := compress cs ys rs ss zs out h
    fourSeals (by rw [rs.count,ss.count,zs.count]; decide +kernel)
      (draw (picks.early t)) (fun x => draw (picks.late t x))
      (fun x => draw (picks.nextEarly t x)) (fun x y => draw (picks.nextLate t x y))

/-- Both conclusions for the stated packet and seal laws. A common table
m links the two images. Here m is the table with all four seals
replaced and the packet masks still real. No implementation refinement is assumed
to follow from this inequality. -/
theorem combined (h : full out) (packet : Packets F Y T) (draws : Seals ys rs ss zs out U)
    (yes no : List Ω) (all : full (yes ++ no)) (obs : Kernel (yes ++ no) N) (m : Ω → Int)
    (packets : Change m obs.ideal (packetPlan cs ys rp sp zp packet) N)
    (seals : Change obs.real m (sealPlan cs ys rs ss zs out h draws) N)
    (hn : 0 < N) (prob : N ≤ 2 * total yes obs.ideal) :
    let a := total yes obs.real
    let b := total yes obs.ideal
    (2^221 * deltaSum (yes ++ no) obs.real obs.ideal < 2*N) ∧
    0 < a ∧
    2^220 * total yes (fun x => mag (b*obs.real x - a*obs.ideal x)) < 2*a*b := by
  exact ⟨before _ all m packets seals hn, accepted yes no all m packets seals hn
    obs.rp obs.rt obs.it _ _ rfl rfl prob⟩

end

end Hider.PacketHybrid
#print axioms Hider.PacketHybrid.twoPackets
#print axioms Hider.PacketHybrid.sealKernel
#print axioms Hider.PacketHybrid.fourSeals
#print axioms Hider.PacketHybrid.lift
#print axioms Hider.PacketHybrid.before
#print axioms Hider.PacketHybrid.accepted
#print axioms Hider.PacketHybrid.combined
