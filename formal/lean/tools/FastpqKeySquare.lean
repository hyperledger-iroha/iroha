import FastpqKeySquareBody
import FastpqGroupArithmetic
import FastpqKeyText

/-! Graviola's arm64 key decoder, words 422 through 506. The last ADCS
sets N for all four CSEL PL instructions. Unlike the point helpers,
this loop always stores a canonical representative. -/
namespace Fastpq.Security.KeySquare
open GroupOps (Op Args State read put step word reg)
open GroupScan (Field unpack zero)
open GroupWords (Fits)
open GroupPointBase (Tight val)
open GroupLinear (sum)
open SignatureInput (prime squares)
open KeySquareBody (loads body limbs enter loop)
set_option maxRecDepth 16384
set_option maxHeartbeats 1200000

def addition : List Op := [.addsI 6 2 19,.adcs 7 3 31,.adcs 8 4 31,.adcs 9 5 31]
def stores : List Op := [.mask 5 5,.store 2 3 false,.store 4 5 true]
def args : Args := ⟨⟨0,0⟩,⟨2,0⟩,⟨2,0⟩⟩
def selectors : List Nat := [2,3,4,5]
def branch := 0x54000000 + 32*(2^19-(494-425)) + 1
def code :=
  loads.map (word args) ++ [reg 0xaa0003e0 2 0 6] ++ body.map (word args) ++
  [0xf1000000+1024+32+1,branch] ++ addition.map (word args) ++
  selectors.map (fun j => reg 0x9a805000 j j (j+4)) ++
  stores.map (word args) ++ [0xd65f03c0]

def Linked : Prop :=
  (KeyText.text.drop 422).take 85 = code ∧ body.length = 68 ∧
  494-(2^19-branch/32%2^19) = 425 ∧ branch%16 = 1

theorem sites : Linked := by unfold Linked; decide +kernel

def select (pl : Bool) (s : State) (d : Nat) :=
  put s d (if pl then read s d else read s (d+4))

def finish (s : State) : Field :=
  let t := addition.foldl (step zero zero) s
  let u := selectors.foldl (select (decide (read t 9 < 2^63))) t
  GroupOps.run stores u zero zero

def mask (a : Field) : Field := (a.1,(a.2.1,GroupFold.low63 a.2.2))

def choose (a b : Field) : Field := if b.2.2 < 2^63 then a else b

private theorem select_eq (s : State) (pl : Bool) :
    GroupOps.run stores (selectors.foldl (select pl) s) zero zero =
      mask (if pl then limbs s else ((read s 6,read s 7),(read s 8,read s 9))) := by
  cases pl <;> rfl

private theorem sum_eq (s : State) :
    let t := addition.foldl (step zero zero) s
    limbs t = limbs s ∧
    ((read t 6,read t 7),(read t 8,read t 9)) = (sum (limbs s) (GroupLinear.low 19)).1 :=
  ⟨rfl,rfl⟩

theorem finish_eq (s : State) :
    finish s = mask (choose (limbs s) (sum (limbs s) (GroupLinear.low 19)).1) := by
  let t := addition.foldl (step zero zero) s
  let b := ((read t 6,read t 7),(read t 8,read t 9))
  have eq : finish s = mask (choose (limbs t) b) := by
    simp only [finish,select_eq,decide_eq_true_eq,choose,t,b]
  exact eq.trans (congrArg mask (congr (congrArg choose (sum_eq s).1) (sum_eq s).2))

theorem reduction (x : Field) (ok : Tight x) :
    let y := mask (choose x (sum x (GroupLinear.low 19)).1)
    Fits y ∧ unpack y = val x := by
  let b := (sum x (GroupLinear.low 19)).1
  have e : unpack b + 2^256 * (sum x (GroupLinear.low 19)).2 = unpack x + 19 :=
    (GroupLinear.sum_eq _ _ ok.1 (by unfold Fits GroupLinear.low; decide)).2.2
  have hb : Fits b := (GroupLinear.sum_eq _ _ ok.1 (by unfold Fits GroupLinear.low; decide)).1
  change Fits (mask (choose x b)) ∧ unpack (mask (choose x b)) = val x
  obtain ⟨hx,h⟩ := ok
  have total : unpack b = unpack x + 19 := by unfold prime at h; omega
  have flag : b.2.2 < 2^63 ↔ unpack x < prime := by
    simp only [unpack,prime,Fits] at hb total ⊢
    omega
  have okMask (a : Field) (ha : Fits a) : Fits (mask a) := by
    simp only [Fits,mask,GroupFold.mask] at ha ⊢
    omega
  by_cases small : unpack x < prime
  · simp only [choose,flag.mpr small,↓reduceIte,val,Nat.mod_eq_of_lt small]
    refine ⟨okMask _ hx,?_⟩
    have lo : x.2.2 < 2^63 := by unfold unpack prime at small; omega
    simp only [mask,unpack,GroupFold.mask,Nat.mod_eq_of_lt lo]
  · have hi : 2^63 ≤ b.2.2 := by omega
    have e' : unpack x % prime = unpack x - prime := by
      rw [Nat.mod_eq_sub_mod (by omega : prime ≤ unpack x),Nat.mod_eq_of_lt (by omega)]
    simp only [choose,show ¬ b.2.2 < 2^63 by omega,↓reduceIte,val,e']
    refine ⟨okMask _ hb,?_⟩
    have r : b.2.2 % 2^63 = b.2.2 - 2^63 := by
      have lt := hb.2.2.2
      rw [Nat.mod_eq_sub_mod hi,Nat.mod_eq_of_lt (by omega)]
    simp only [mask,GroupFold.mask,unpack,prime,r] at total ⊢
    omega

theorem canonical (s : State) (h : Tight (limbs s)) :
    Fits (finish s) ∧ unpack (finish s) = val (limbs s) := by
  rw [finish_eq]
  exact reduction _ h

def run (s : State) (x : Field) (n : Nat) :=
  (loop (enter s x) n).map finish

theorem executed (s : State) (x : Field) (hx : Fits x) (n : Nat)
    (hn : 0 < n) (limit : n < 2^64) (counter : read s 1 = n) :
    ∃ y, run s x n = some y ∧ Fits y ∧ unpack y = squares (unpack x) n := by
  cases n with
  | zero => omega
  | succ n =>
    obtain ⟨start,_,c⟩ := KeySquareBody.initial s x
    obtain ⟨t,h,_,_,tight,q⟩ := KeySquareBody.loop_eq (enter s x) n
      (c.trans counter) limit (by rw [start]; exact hx)
    obtain ⟨fit,r⟩ := canonical _ tight
    refine ⟨finish t,by rw [run,h,Option.map_some],fit,?_⟩
    rw [r,q,start]
    have eq (k : Nat) : squares (val x) k = squares (unpack x) k := by
      induction k with
      | zero => simp only [val,squares,Nat.mod_mod]
      | succ k ih => rw [squares,ih]; rfl
    apply eq

def regs (n : Nat) : State := ⟨fun i => if i = 1 then n else 0,0,zero⟩

def execute (x n : Nat) :=
  ((run (regs n) (GroupRecode.limbs x) n).map unpack).getD 0

theorem positive (x n : Nat) (hx : x < prime) (hn : 0 < n) (limit : n < 2^64) :
    execute x n = squares x n := by
  obtain ⟨fit,value,_⟩ := GroupArithmetic.packed x hx
  obtain ⟨y,h,_,r⟩ := executed (regs n) _ fit n hn limit rfl
  rw [execute,h,Option.map_some,Option.getD_some,r,value]

theorem correct (x n : Nat) (hx : x < prime) (hn : 0 < n) (limit : n ≤ 125) :
    execute x n = squares x n := positive x n hx hn (by omega)

def Checked : Prop :=
  Linked ∧
  (∀ s x, Fits x → ∀ n, 0 < n → n < 2^64 → read s 1 = n →
    ∃ y, run s x n = some y ∧ Fits y ∧ unpack y = squares (unpack x) n) ∧
  ∀ x n, x < prime → 0 < n → n < 2^64 → execute x n = squares x n

theorem checked : Checked := ⟨sites,executed,positive⟩

end Fastpq.Security.KeySquare
