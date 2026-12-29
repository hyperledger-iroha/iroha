import FastpqGuardRootBytes

/-! Byte execution up to each conditional branch of strict_point::sqrt.
The first path copies the candidate through two Q registers and X8.
The other successful path multiplies into the payload through X8. -/
namespace Fastpq.Security.GuardRootFrame
open StrictField (Fp)
open GuardRootCall (Context save)
open WideStack (Stack get put)
open GuardPre (write bytes)
open GuardRootPlan (Flow Op thenDo)
open GuardRootOps (input)
open GuardText (correctionEntry)
set_option maxRecDepth 24576
set_option maxHeartbeats 2500000

theorem local_source (b : View) (arg : Nat) (s : Stack) (p : Nat)
    (a : p ≠ input) (c : p ≠ correctionEntry) : source b arg s p = GuardPre.read s p := by
  simp [source,a,c]

theorem raw (s : Stack) (p : Nat) (x : Fp) : get (write s p x) p 40 = bytes x := by
  rw [write,AffineFrame.read _ _ _ _ (GuardPre.width x)]

theorem across_pack (s : Stack) (p q : Nat) (x : Fp) (h : p+40 ≤ q ∨ q+32 ≤ p) :
    get (put s q (GuardPack.run x)) p 40 = get s p 40 :=
  AffineFrame.apart _ _ _ _ _ (by rw [(GuardPack.recovered x).1];exact h)

theorem across_write (s : Stack) (p q : Nat) (x : Fp) (h : p+40 ≤ q ∨ q+40 ≤ p) :
    get (write s q x) p 40 = get s p 40 :=
  AffineFrame.apart _ _ _ _ _ (by rw [GuardPre.width];exact h)

theorem primary_candidate (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) :
    get (primary ctx s arg z) 80 40 = bytes (candidate z) := by
  simp (disch := decide) only [primary,across_pack,across_write,spill_other,raw]

theorem secondary_candidate (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) :
    get (secondary ctx s arg z) 80 40 = bytes (candidate z) := by
  simp (disch := decide) only [secondary,across_pack,across_write,primary_candidate]

theorem primary_square (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) :
    get (primary ctx s arg z) 120 40 = bytes (square z) := by
  simp (disch := decide) only [primary,across_pack,raw]

theorem to_first (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) (h : GuardPre.read s arg = some z)
    (b : View) (v : Borrowed ctx b s arg) (rest : Flow) :
    eval ctx.origin b arg (save ctx s arg) (thenDo GuardRootPlan.body rest) =
      eval ctx.origin b arg (primary ctx s arg z) rest := by
  let t0 := save ctx s arg
  let t1 := put t0 160 (get s arg 40)
  have k1 : Keeps t0 t1 :=
    (keeps_initial _).writeBelow (by decide) (by rw [KeyStoreOps.width];decide)
  have a1 : applyOp ctx.origin b arg t0 (.copy 160 input) = some t1 := by
    simp only [applyOp,move_eq,↓reduceIte,transferred]
    rw [v _ (keeps_initial _)]
  let t2 := write t1 120 (GuardPower.run z)
  have k2 : Keeps t0 t2 := k1.field (by decide) (by decide)
  have a2 : applyOp ctx.origin b arg t1 (.power 120 160) = some t2 := by
    have load : GuardPre.read t1 160 = some z := by
      rw [GuardPre.read,AffineFrame.read _ _ _ _ (KeyStoreOps.width ..)]
      exact h
    simp (disch := decide) only [applyOp,local_source,load,bind,pure,Option.bind_some]
    <;> rfl
  let t3 := write (spill ctx.origin arg t2) 80 (candidate z)
  have a3 : applyOp ctx.origin b arg t2 (.product 80 120 input) = some t3 := by
    have load : source b arg t2 input = some z := by
      simp only [source,↓reduceIte,v.read_at k2 h]
    have power : GuardPre.read t2 120 = some (GuardPower.run z) := GuardPre.stored ..
    simp (disch := decide) only [applyOp,local_source,power,load,bind,pure,Option.bind_some]
    <;> rfl
  let t4 := write t3 160 (candidate z)
  have a4 : applyOp ctx.origin b arg t3 (.copy 160 80) = some t4 := by
    simp only [applyOp,move_eq,input,Nat.reduceEqDiff,↓reduceIte]
    rw [GuardPre.transferred _ _ _ (by decide),raw]
    rfl
  let t5 := write (write (spill ctx.origin arg t4) 160 (square z)) 120 (square z)
  have a5 : applyOp ctx.origin b arg t4 (.square 120 160 1) = some t5 := by
    have load : GuardPre.read t4 160 = some (candidate z) := GuardPre.stored ..
    simp (disch := decide) only [applyOp,local_source,load,bind,pure,Option.bind_some]
    <;> rfl
  let t6 := put t5 240 (GuardPack.run (square z))
  have a6 : applyOp ctx.origin b arg t5 (.pack 240 120) = some t6 := by
    have load : GuardPre.read t5 120 = some (square z) := GuardPre.stored ..
    simp (disch := decide) only [applyOp,local_source,load,bind,pure,Option.bind_some]
    <;> rfl
  have k6 : Keeps t0 t6 := by
    apply Keeps.packed _ (by decide) (by decide)
    iterate 2 apply Keeps.field _ (by decide) (by decide)
    apply Keeps.spilled
    iterate 2 apply Keeps.field _ (by decide) (by decide)
    apply Keeps.spilled
    exact k2
  have a7 : applyOp ctx.origin b arg t6 (.pack 160 input) = some (primary ctx s arg z) := by
    have load : source b arg t6 input = some z := by
      simp only [source,↓reduceIte,v.read_at k6 h]
    simp only [applyOp,load,bind,pure,Option.bind_some]
    <;> rfl
  unfold thenDo GuardRootPlan.body
  simp only [List.foldr_cons,List.foldr_nil]
  rw [eval,a1,Option.bind_some,eval,a2,Option.bind_some,eval,a3,Option.bind_some]
  rw [eval,a4,Option.bind_some,eval,a5,Option.bind_some,eval,a6,Option.bind_some]
  rw [eval,a7,Option.bind_some]

theorem to_second (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) (h : GuardPre.read s arg = some z)
    (b : View) (v : Borrowed ctx b s arg) (rest : Flow) :
    eval ctx.origin b arg (primary ctx s arg z) (thenDo GuardRootPlan.alternative rest) =
      eval ctx.origin b arg (secondary ctx s arg z) rest := by
  let t0 := primary ctx s arg z
  let t1 := write t0 160 (GuardRoot.negate z)
  have a1 : applyOp ctx.origin b arg t0 (.negate 160 input) = some t1 := by
    have load : source b arg t0 input = some z := by
      simp only [source,↓reduceIte]
      rw [v.read_at (keeps_primary ctx s arg z) h]
    simp only [applyOp,load,bind,pure,Option.bind_some]
    <;> rfl
  let t2 := put t1 208 (GuardPack.run (square z))
  have a2 : applyOp ctx.origin b arg t1 (.pack 208 120) = some t2 := by
    have load : GuardPre.read t1 120 = some (square z) := by
      rw [GuardPre.read,across_write _ _ _ _ (by decide),primary_square,GuardPre.roundtrip]
    simp (disch := decide) only [applyOp,local_source,load,bind,pure,Option.bind_some]
    <;> rfl
  have a3 : applyOp ctx.origin b arg t2 (.pack 240 160) = some (secondary ctx s arg z) := by
    have load : GuardPre.read t2 160 = some (GuardRoot.negate z) := by
      rw [GuardPre.read,across_pack _ _ _ _ (by decide),raw,GuardPre.roundtrip]
    simp (disch := decide) only [applyOp,local_source,load,bind,pure,Option.bind_some]
    <;> rfl
  unfold thenDo GuardRootPlan.alternative
  simp only [List.foldr_cons,List.foldr_nil]
  rw [eval,a1,Option.bind_some,eval,a2,Option.bind_some,eval,a3,Option.bind_some]

theorem direct_store (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) (b : View) :
    applyOp ctx.origin b arg (primary ctx s arg z) (.copy 616 80) =
      some (write (primary ctx s arg z) 616 (candidate z)) := by
  simp only [applyOp,move_eq,input,Nat.reduceEqDiff,↓reduceIte]
  rw [GuardPre.transferred _ _ _ (by decide),primary_candidate]
  rfl

private theorem same_word (s : Stack) (p : Nat) (bs : NoritoProof.Bytes) (h : get s p 8 = bs) :
    put s p bs = s := by
  subst bs
  funext i
  by_cases lo : p ≤ i
  · by_cases hi : i-p < 8
    · have bound : i-p < (get s p 8).length := by rw [KeyStoreOps.width];exact hi
      simp only [put,lo,↓reduceIte,List.getElem?_eq_getElem bound,Option.getD_some]
      simp only [WideStack.get,List.getElem_map,List.getElem_range,Nat.add_sub_of_le lo]
    · exact WideStack.outside _ _ _ _ (by rw [KeyStoreOps.width];omega)
  · exact WideStack.outside _ _ _ _ (by omega)

/-- The correction product saves precisely the two pointers already
stored by square_n. Its pre-indexed store leaves those bytes unchanged. -/
theorem respill (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) :
    spill ctx.origin arg (secondary ctx s arg z) = secondary ctx s arg z := by
  let t := secondary ctx s arg z
  have a : get t 64 8 = DecoderRefinement.writeLE 8 (ctx.origin+arg).toUInt64.toNat := by
    unfold t secondary primary
    simp (disch := (left;decide)) only [GuardPre.write,AffineFrame.apart]
    rw [spill,ReturnSave.store,ChallengeStack.pair,
      AffineFrame.apart _ _ _ _ _ (by rw [CompactFields.width];decide),
      AffineFrame.read _ _ _ _ (CompactFields.width ..)]
  have b : get t 72 8 = DecoderRefinement.writeLE 8 (ctx.origin+608).toUInt64.toNat := by
    unfold t secondary primary
    simp (disch := (left;decide)) only [GuardPre.write,AffineFrame.apart]
    rw [spill,ReturnSave.store,ChallengeStack.pair,
      show 64+8 = 72 by decide,AffineFrame.read _ _ _ _ (CompactFields.width ..)]
  change ReturnSave.store t 64 ((ctx.origin+arg).toUInt64,(ctx.origin+608).toUInt64) = t
  simp only [ReturnSave.store,ChallengeStack.pair,Nat.reduceAdd,same_word _ _ _ a,same_word _ _ _ b]

theorem corrected_store (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) (b : View) :
    applyOp ctx.origin b arg (secondary ctx s arg z) (.product 616 80 correctionEntry) =
      some (write (secondary ctx s arg z) 616 (adjusted z)) := by
  have load : GuardPre.read (secondary ctx s arg z) 80 = some (candidate z) := by
    rw [GuardPre.read,secondary_candidate,GuardPre.roundtrip]
  have literal : source b arg (secondary ctx s arg z) correctionEntry =
      some GuardConstants.correction := by
    simp only [source,input,correctionEntry,Nat.reduceEqDiff,↓reduceIte]
  simp (disch := decide) only [applyOp,local_source,load,literal,respill,bind,pure,Option.bind_some]
  <;> rfl

theorem executed (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) (h : GuardPre.read s arg = some z)
    (b : View) (v : Borrowed ctx b s arg) :
    execute ctx b s arg = some (effect ctx s arg z (GuardRoot.run z)) := by
  rw [execute,GuardRootPlan.decoded,Option.bind_some,GuardRootPlan.expected,
    to_first ctx s arg z h b v,eval,primary_test,decision]
  by_cases d : direct z = true
  · simp [d]
    rw [eval,direct_store,Option.bind_some,eval,effect,scratch]
    simp [d]
  simp [d]
  rw [to_second ctx s arg z h b v,eval,secondary_test]
  by_cases c : correct z = true
  · simp [c]
    rw [eval,corrected_store,Option.bind_some,eval,effect,scratch]
    simp [d]
  simp [c]
  rw [eval,effect,scratch]
  simp [d]

theorem returned (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) (h : GuardPre.read s arg = some z) :
    invoke ctx s arg = some (effect ctx s arg z (GuardRoot.run z)) :=
  executed ctx s arg z h _ (frozen ctx s arg)

/-- At both caller addresses all reads of X20 can instead use the
current stack, including the one after a failed first comparison. -/
theorem live (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) (h : GuardPre.read s arg = some z)
    (lo : 304 ≤ arg) :
    execute ctx id s arg = invoke ctx s arg :=
  (executed ctx s arg z h id (current ctx s arg lo)).trans (returned ctx s arg z h).symm

end Fastpq.Security.GuardRootFrame
