import FastpqDeployMirEval

/-! Symbolic local states at the service boundaries of VerifyingKey::verify.
Each equation executes the generated block, including all moves and drops.
The continuation states retain the never-StorageDead local 30. -/
namespace Fastpq.Security.DeployMir.Machine
open SignatureInput (Point)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
set_option maxHeartbeats 460000
set_option maxRecDepth 30000

structure Input where
  v : Slice
  k : Bytes
  msg : Hash
  p : Point

variable (x : Input) (r t : Slice) (s : Nat) (d : Bytes) (c : Nat) (neg q : Point) (enc : Bytes)

def Input.init (x : Input) := start x.v x.k x.msg x.p
def parts : Locals := (5,.bytes t) :: (4,.bytes r) :: x.init
def base : Locals := [(30,.array t),(5,.bytes t),(4,.bytes r),(1,.key x.k x.p),(2,.signature x.v)]
def ready : Locals := (30,.array t) :: parts x r t
def hashing : Locals := (19,.keyArray x.k) :: (10,.scalar s) :: base x r t
def reduced : Locals := (16,.scalar c) :: (10,.scalar s) :: base x r t
def groupFrame : Locals :=
  [(52,.limbs .thin false 4 10),(50,.limbs .thin false 8 24),
   (48,.limbs .thin false 4 16),(46,.limbs .thin true 8 40),
   (45,.limbs .array false 4 10),(44,.limbs .array false 8 24),
   (43,.limbs .array false 4 16),(42,.limbs .array true 8 40),
   (40,.buffer),(24,.point neg)] ++ reduced x r t s c
def packed : Locals := (23,.point q) :: (24,.point neg) :: reduced x r t s c
def compareFrame : Locals := (21,.compressed enc) :: reduced x r t s c

/-- Split a block at any statement boundary. The intermediate states
below bound reduction cost without choosing a different evaluator. -/
def body (pc : Nat) : Code := blocks[pc]?.getD ⟨[],.impossible⟩

def rest (pc skip : Nat) (z : Locals) : Option Step := do
  let t ← ((body pc).body.drop skip).foldlM statement z
  terminate t (body pc).term

theorem startBlock (pc : Nat) (hit : blocks[pc]? = some (body pc)) (z : Locals) :
    step blocks pc z = rest pc 0 z := by
  rw [step,hit]
  rfl

theorem chunk {pc skip : Nat} {z : Locals} (n : Nat) (t : Locals)
    (h : (((body pc).body.drop skip).take n).foldlM statement z = some t) :
    rest pc skip z = rest pc (skip+n) t := by
  unfold rest
  rw [← List.drop_drop]
  generalize (body pc).body.drop skip = xs at *
  conv => lhs; arg 1; rw [← List.take_append_drop n xs,List.foldlM_append,h]
  rfl

theorem entry : step blocks 0 x.init =
    some (.issue .split [.input x.v] (some 32) true 6 1 x.init) := by rfl

theorem tailBranch (len : t.len = 32) :
    step blocks 1 (put x.init 6 (.pair r t)) =
      some (.jump 13 (some 32) ((28,.tag 32) :: parts x r t)) := by
  change some (Step.jump (([(32,13)] : List (Nat × Nat)).lookup t.len |>.getD 14)
    (some t.len) ((28,.tag t.len) :: parts x r t)) = _
  rw [len]
  rfl

theorem tailCast (same : t.asPtr.as32 = t) :
    step blocks 13 ((28,.tag 32) :: parts x r t) =
      some (.jump 15 none ((9,.cast (.ok t)) :: ready x r t)) := by
  change some (Step.jump 15 none ((9,.cast (.ok t.asPtr.as32)) ::
    (30,.array t.asPtr.as32) :: parts x r t)) = _
  rw [same]
  rfl

theorem unwrapCall : step blocks 15 ((9,.cast (.ok t)) :: ready x r t) =
    some (.issue .unwrap [.cast (.ok t)] none true 8 2 (ready x r t)) := by rfl

theorem scalarCall : step blocks 2 (put (ready x r t) 8 (.array t)) =
    some (.issue .scalar [.array t] none true 13 3 (ready x r t)) := by rfl

theorem rejected : step blocks 3 (put (ready x r t) 13 (.decoded none)) =
    some (.jump 16 (some 0) ((13,.decoded none) :: ready x r t)) := by rfl

/-- The downcasts, equality and assume all evaluate. In particular
an uninitialized or false assumption would leave this block stuck. -/
theorem residualReturn : step blocks 16 ((13,.decoded none) :: ready x r t) =
    some (.jump 12 none ((0,.result false) :: ready x r t)) := by
  rw [startBlock 16 rfl]
  refine (chunk 6 (
    (35,.bad) :: ready x r t) ?_).trans ?_
  · rfl
  refine (chunk 6 (
    (11,.stop) :: ready x r t) ?_).trans ?_
  · rfl
  refine (chunk 6 (
    (37,.tag 1) ::
    (14,.residual) ::
    (11,.stop) :: ready x r t) ?_).trans ?_
  · rfl
  refine (chunk 6 (
    (0,.result false) ::
    (14,.residual) ::
    (11,.stop) :: ready x r t) ?_).trans ?_
  · rfl
  rfl

theorem decoded : step blocks 3 (put (ready x r t) 13 (.decoded (some s))) =
    some (.jump 17 (some 1) ((13,.decoded (some s)) :: ready x r t)) := by rfl

theorem digestCall : step blocks 17 ((13,.decoded (some s)) :: ready x r t) =
    some (.issue .digest [.bytes r,.keyBytes x.k,.message x.msg] none true 17 5
      (hashing x r t s)) := by
  rw [startBlock 17 rfl]
  refine (chunk 6 (
    (12,.ok s) :: ready x r t) ?_).trans ?_
  · rfl
  refine (chunk 6 (
    (11,.proceed s) :: ready x r t) ?_).trans ?_
  · rfl
  refine (chunk 6 (
    (10,.scalar s) :: ready x r t) ?_).trans ?_
  · rfl
  rfl

theorem reduceCall : step blocks 5 (put (hashing x r t s) 17 (.digest d)) =
    some (.issue .reduce [.hashRef d] none true 16 6
      ((17,.digest d) :: (10,.scalar s) :: base x r t)) := by rfl

theorem negateCall :
    step blocks 6 (put ((17,.digest d) :: (10,.scalar s) :: base x r t) 16 (.scalar c)) =
      some (.issue .negate [.pointRef x.p] none true 24 7 (reduced x r t s c)) := by rfl

theorem groupCall : step blocks 7 (put (reduced x r t s c) 24 (.point neg)) =
    some (.issue .group [.scalar c,.point neg,.scalar s] none false 40 18
      (groupFrame x r t s c neg)) := by
  rw [startBlock 7 rfl]
  refine (chunk 6 (
    (40,.buffer) ::
    (24,.point neg) :: reduced x r t s c) ?_).trans ?_
  · rfl
  refine (chunk 6 (
    (44,.limbs .array false 8 24) ::
    (43,.limbs .array false 4 16) ::
    (42,.limbs .array true 8 40) ::
    (40,.buffer) ::
    (24,.point neg) :: reduced x r t s c) ?_).trans ?_
  · rfl
  refine (chunk 6 (
    (47,.limbs .slice true 8 40) ::
    (45,.limbs .array false 4 10) ::
    (44,.limbs .array false 8 24) ::
    (43,.limbs .array false 4 16) ::
    (42,.limbs .array true 8 40) ::
    (40,.buffer) ::
    (24,.point neg) :: reduced x r t s c) ?_).trans ?_
  · rfl
  refine (chunk 6 (
    (46,.limbs .thin true 8 40) ::
    (45,.limbs .array false 4 10) ::
    (44,.limbs .array false 8 24) ::
    (43,.limbs .array false 4 16) ::
    (42,.limbs .array true 8 40) ::
    (40,.buffer) ::
    (24,.point neg) :: reduced x r t s c) ?_).trans ?_
  · rfl
  refine (chunk 6 (
    (48,.limbs .thin false 4 16) ::
    (46,.limbs .thin true 8 40) ::
    (45,.limbs .array false 4 10) ::
    (44,.limbs .array false 8 24) ::
    (43,.limbs .array false 4 16) ::
    (42,.limbs .array true 8 40) ::
    (40,.buffer) ::
    (24,.point neg) :: reduced x r t s c) ?_).trans ?_
  · rfl
  refine (chunk 6 (
    (50,.limbs .thin false 8 24) ::
    (56,.limbs .rawSlice false 8 24) ::
    (51,.limbs .slice false 8 24) ::
    (48,.limbs .thin false 4 16) ::
    (46,.limbs .thin true 8 40) ::
    (45,.limbs .array false 4 10) ::
    (44,.limbs .array false 8 24) ::
    (43,.limbs .array false 4 16) ::
    (42,.limbs .array true 8 40) ::
    (40,.buffer) ::
    (24,.point neg) :: reduced x r t s c) ?_).trans ?_
  · rfl
  refine (chunk 6 (
    (53,.limbs .slice false 4 10) ::
    (50,.limbs .thin false 8 24) ::
    (48,.limbs .thin false 4 16) ::
    (46,.limbs .thin true 8 40) ::
    (45,.limbs .array false 4 10) ::
    (44,.limbs .array false 8 24) ::
    (43,.limbs .array false 4 16) ::
    (42,.limbs .array true 8 40) ::
    (40,.buffer) ::
    (24,.point neg) :: reduced x r t s c) ?_).trans ?_
  · rfl
  rfl

theorem compressCall : step blocks 18 (put (groupFrame x r t s c neg) 40 (.point q)) =
    some (.issue .compress [.pointRef q] none true 21 8 (packed x r t s c neg q)) := by
  rw [startBlock 18 rfl]
  refine (chunk 6 (
    (40,.point q) ::
    (43,.limbs .array false 4 16) ::
    (42,.limbs .array true 8 40) ::
    (24,.point neg) :: reduced x r t s c) ?_).trans ?_
  · rfl
  rfl

theorem headBranch (len : r.len = 32) :
    step blocks 8 (put (packed x r t s c neg q) 21 (.compressed enc)) =
      some (.jump 20 (some 32) ((58,.tag 32) :: (27,.encodedRef enc) :: compareFrame x r t s c enc)) := by
  change some (Step.jump (([(32,20)] : List (Nat × Nat)).lookup r.len |>.getD 21)
    (some r.len) ((58,.tag r.len) :: (27,.encodedRef enc) :: compareFrame x r t s c enc)) = _
  rw [len]
  rfl

theorem eqCall (same : r.asPtr.as32 = r) :
    step blocks 20 ((58,.tag 32) :: (27,.encodedRef enc) :: compareFrame x r t s c enc) =
      some (.issue .rawEq [.array r,.encodedRef enc] none false 26 19 (compareFrame x r t s c enc)) := by
  change some (Step.issue .rawEq [.array r.asPtr.as32,.encodedRef enc] none false 26 19
    (compareFrame x r t s c enc)) = _
  rw [same]

theorem resultBranch (b : Bool) :
    step blocks 19 (put (compareFrame x r t s c enc) 26 (.bit b)) =
      some (.jump (if b then 9 else 10) (some b.toNat) (compareFrame x r t s c enc)) := by
  cases b <;> rfl

theorem storeResult (b : Bool) :
    step blocks (if b then 9 else 10) (compareFrame x r t s c enc) =
      some (.jump 11 none ((0,.result b) :: compareFrame x r t s c enc)) := by
  cases b <;> rfl

theorem cleanup (b : Bool) :
    step blocks 11 ((0,.result b) :: compareFrame x r t s c enc) =
      some (.jump 12 none ((0,.result b) :: base x r t)) := by rfl

theorem returning (b : Bool) (z : Locals) :
    step blocks 12 ((0,.result b) :: z) = some (.ret b) := by rfl
#print axioms startBlock
#print axioms chunk
#print axioms entry
#print axioms tailBranch
#print axioms tailCast
#print axioms unwrapCall
#print axioms scalarCall
#print axioms rejected
#print axioms residualReturn
#print axioms decoded
#print axioms digestCall
#print axioms reduceCall
#print axioms negateCall
#print axioms groupCall
#print axioms compressCall
#print axioms headBranch
#print axioms eqCall
#print axioms resultBranch
#print axioms storeResult
#print axioms cleanup
#print axioms returning
end Fastpq.Security.DeployMir.Machine
