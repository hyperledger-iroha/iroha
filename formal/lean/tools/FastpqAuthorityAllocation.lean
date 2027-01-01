import FastpqAuthorityCompare

/-! Space for two disjoint reply objects. At each step keep either
the low or the high third of an address range. The excluded interval
is no wider than a third, so it cannot overlap both ends. -/
namespace Fastpq.Security.AuthorityNative
open DispatchMemcmpLink (entry)
set_option maxHeartbeats 800000

private def avoid (p n x : Nat) := if p+n ≤ x then p else p+2*n

private theorem avoid_eq (p n x y : Nat) (size : y ≤ x+n) :
    let q := avoid p n x
    p ≤ q ∧ q+n ≤ p+3*n ∧ (q+n ≤ x ∨ y ≤ q) := by
  unfold avoid
  split <;> omega

/-- The first 32 bytes contain the witness. The 33 bytes at offset
64 contain the tagged key. No platform or executable bytes are used. -/
structure Reservation (s cache f : Nat) (sigp tx : UInt64) (p : Nat) : Prop where
  positive : 0 < p
  fits : p+128 ≤ 2^64
  code : p+128 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ p
  platform : p+128 ≤ entry cache-16 ∨ entry cache+140 ≤ p
  stack : p+128 ≤ f+560-64-528-2576 ∨ f+1056 ≤ p
  desc : p+128 ≤ tx.toNat+456 ∨ tx.toNat+456+16 ≤ p
  signature : p+128 ≤ sigp.toNat ∨ sigp.toNat+64 ≤ p

def allocate (s cache f : Nat) (sigp tx : UInt64) : Nat :=
  let n := 0x200000000
  let p := avoid n (81*n) s
  let p := avoid p (27*n) cache
  let p := avoid p (9*n) (f-2608)
  let p := avoid p (3*n) tx.toNat
  avoid p n sigp.toNat

theorem reserved (s cache f : Nat) (sigp tx : UInt64) :
    Reservation s cache f sigp tx (allocate s cache f sigp tx) := by
  let n := 0x200000000
  let a := avoid n (81*n) s
  let b := avoid a (27*n) cache
  let c := avoid b (9*n) (f-2608)
  let d := avoid c (3*n) tx.toNat
  let p := avoid d n sigp.toNat
  have width : n = 0x200000000 := rfl
  obtain ⟨la,ha,sa⟩ := avoid_eq n (81*n) s (s+0x118d08000) (by omega)
  obtain ⟨lb,hb,sb⟩ := avoid_eq a (27*n) cache (cache+0x1855f0554) (by omega)
  obtain ⟨lc,hc,sc⟩ := avoid_eq b (9*n) (f-2608) (f+1056) (by omega)
  obtain ⟨ld,hd,sd⟩ := avoid_eq c (3*n) tx.toNat (tx.toNat+472) (by omega)
  obtain ⟨lp,hp,se⟩ := avoid_eq d n sigp.toNat (sigp.toNat+64) (by omega)
  have atCmp : entry cache = cache+0x1855e8170 := by
    change cache+0x1855e7000+0x1170 = _
    rw [Nat.add_assoc]
  change Reservation s cache f sigp tx p
  constructor <;> omega

#print axioms reserved
end Fastpq.Security.AuthorityNative
