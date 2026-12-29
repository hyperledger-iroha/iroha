import FastpqInvRegisters

/-! The two ASR #20 updates use only the low words of the previous
operands. Each extracted matrix is negated, so the second group starts
with both values negated. Simultaneous negation leaves the branches
unchanged. The last group receives 24 reliable bits and consumes 19. -/
namespace Fastpq.Security.InvBatch
open InvSteps InvMatrix InvPrecision InvBlock InvRegisters
set_option maxHeartbeats 1700000
set_option maxRecDepth 10000

def word (n : Int) := BitVec.ofInt 64 n

def mulAdd (r : InvMatrix.Row) (x y : Int) :=
  word r.a * word x + word r.b * word y

theorem register (r : InvMatrix.Row) (x y : Int) :
    mulAdd r x y = word (dot r x y) := by
  simp only [mulAdd,word,dot,BitVec.ofInt_add,BitVec.ofInt_mul]

def shift20 (r : InvMatrix.Row) (s : State) := ((mulAdd r s.f s.g).sshiftRight 20).toInt

def hop (s : State) : State × Mat :=
  let (d,t) := decode s 20
  (⟨d,shift20 t.x s,shift20 t.y s⟩,t)

theorem lower {s t : State} {n : Nat} (h : Close s t n) (m : Nat) (hm : m ≤ n) :
    Close s t m := by
  have dvd : (2:Int)^m ∣ 2^n :=
    ⟨2^(n-m),by rw [← Int.pow_add,Nat.add_sub_of_le hm]⟩
  have cut {x y : Int} (e : x % 2^n = y % 2^n) : x % 2^m = y % 2^m := by
    rw [← Int.emod_emod_of_dvd x dvd,e,Int.emod_emod_of_dvd _ dvd]
  exact ⟨h.1,cut h.2.1,cut h.2.2⟩

theorem observed {s t : State} {n : Nat} (h : Close t s n) (o : Odd s)
    (d : s.d.natAbs ≤ 1200) (k : Nat) (hk : k = 20 ∨ k = 19) (bound : k ≤ n) :
    decode t k = ((run s k).d,negate (matrix s k)) := by
  have a : Odd t := (lower h 1 (by omega)).2.1.trans o
  have l : t.d.natAbs ≤ 1200 := by rw [h.1]; exact d
  obtain ⟨u,v⟩ := agree (lower h k bound)
  rw [decoded t a l k hk,u,v]

private theorem residue {s t : State} {n : Nat} (h : Close t s n) (r : InvMatrix.Row) :
    dot r t.f t.g % 2^n = dot r s.f s.g % 2^n := by
  rw [dot,dot,Int.add_emod,Int.add_emod (r.a*s.f),Int.mul_emod r.a t.f,Int.mul_emod r.b t.g,
    h.2.1,h.2.2,← Int.mul_emod,← Int.mul_emod]

theorem shifted {s t : State} {n : Nat} (h : Close t s n) (k : n = 64 ∨ n = 44)
    (r : InvMatrix.Row) (z : Int) (e : dot r s.f s.g = 2^20*z) :
    shift20 (negative r) t % 2^(n-20) = (-z) % 2^(n-20) := by
  have v := residue h (negative r)
  have neg (x y : Int) : dot (negative r) x y = -(dot r x y) := by
    simp [negative,dot,Int.neg_mul,Int.neg_add]
  rw [neg s.f,e] at v
  rw [shift20,register,word,InvPacked.asr_eq,InvPacked.asr,Int.bmod_def]
  rcases k with rfl|rfl <;> split <;> omega

theorem chunk {s t : State} {n : Nat} (h : Close t s n) (k : n = 64 ∨ n = 44)
    (o : Odd s) (d : s.d.natAbs ≤ 1200) :
    Close (hop t).1 (flip (run s 20)) (n-20) ∧ (hop t).2 = negate (matrix s 20) := by
  obtain ⟨a,b⟩ := result s o 20
  rw [hop,observed h o d 20 (.inl rfl) (by omega)]
  exact ⟨⟨rfl,shifted h k _ _ a,shifted h k _ _ b⟩,rfl⟩

theorem chunks (s : State) (o : Odd s) (d : s.d.natAbs ≤ 1081) :
    (hop s).2 = negate (matrix s 20) ∧
    (hop (hop s).1).2 = negate (matrix (run s 20) 20) ∧
    decode (hop (hop s).1).1 19 = ((run s 59).d,negate (matrix (run s 40) 19)) := by
  have start : Close s s 64 := ⟨rfl,rfl,rfl⟩
  obtain ⟨a,b⟩ := chunk start (.inl rfl) o (by omega)
  have odd20 := odd s o 20
  have alt : Odd (flip (run s 20)) := by
    unfold Odd at *
    simp only [InvPrecision.flip]
    omega
  have small20 := (delta s 20).1
  have small40 := (delta s 40).1
  obtain ⟨x,y⟩ := chunk a (.inr rfl) alt (by change (run s 20).d.natAbs ≤ 1200; omega)
  have e := signs (run s 20) odd20 20
  rw [e.1] at y
  rw [e.2,← InvSteps.append] at x
  have c : Close (hop (hop s).1).1 (run s 40) 24 := by
    have flipflip (z : State) : flip (flip z) = z := by simp [InvPrecision.flip]
    rw [flipflip] at x
    exact x
  refine ⟨b,y,?_⟩
  rw [observed c (odd s o 40) (by omega) 19 (.inr rfl) (by decide),← InvSteps.append]

end Fastpq.Security.InvBatch
