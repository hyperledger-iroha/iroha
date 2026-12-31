import FastpqDeployDalekCalls

/-! Derive W0 from the two comparison values on the deployed
is_small_order epilogue, including the nested byte store and load. -/
namespace Fastpq.Security.DeployDalekReturn
open DeployDalekCalls DeployDalekMachine
open DeployWords (smallOrder smallOrderEntry)
set_option maxRecDepth 18000
set_option maxHeartbeats 1600000

variable (s : State)

def result (x y : UInt32) : UInt32 := if (x &&& y).toUInt8 = 0 then 0 else 1

theorem sized (s : State) (i x : Nat) : (s.base i x).g.size = s.g.size := by
  simp [State.base]

theorem other (s : State) (i j v : Nat) (ne : i ≠ j) :
    (s.base i v).raw j = s.raw j := by
  simp [State.raw,State.base,ne]

theorem changed (s : State) (i v : Nat) (h : i < s.g.size) :
    (s.base i v).raw i = v%size := by
  simp [State.raw,State.base,h]

def mask (s : State) := s.base 0 ((s.x 0 &&& s.x 19)%half)
def call (s : State) := invoke fields (smallOrderEntry+604) 0x9400064b (mask s)
def roundTrip (s : State) :=
  let a := s.base 31 (s.sp+size-16)
  let p := (a.sp+15)%size
  let t := access (access a false p 1 0) true p 1 0
  t.base 31 (t.sp+16)


theorem byte (h : s.g.size = 32) (sp : s.sp = 1440) (m : s.mem.size = 2560) :
    (roundTrip s).raw 0 = (s.raw 0).toUInt8.toNat := by
  have p : ((s.base 31 (s.sp+size-16)).sp+15)%size = 1439 := by
    rw [sp,State.sp,changed _ _ _ (by omega)]
    rfl
  simp only [roundTrip,p,other _ 31 0 _ (by decide)]
  simp [access,State.put,load,store,DeployDalekMachine.read,List.range_succ,State.check,State.x,
    State.base,State.raw,m,h,size]
  omega


def links (s : State) := (mask s).base 30 (smallOrderEntry+608)
def test (s : State) := {s with z := s.raw 0%256 == 0, c := false}
def select (s : State) := s.base 0 (!s.z).toNat

private theorem route :
    call s = (roundTrip (links s)).check (preserved (links s) (roundTrip (links s))) := by
  have a (t : State) : fields (GuardControl.target (smallOrderEntry+604) 0x9400064b) t =
      block noneLeft DeployWords.blackBoxEntry DeployWords.blackBox t := by
    simp only [show GuardControl.target (smallOrderEntry+604) 0x9400064b =
      DeployWords.blackBoxEntry from rfl]
    rfl
  have b (t : State) : block noneLeft DeployWords.blackBoxEntry DeployWords.blackBox t =
      roundTrip t := by
    have p : DeployWords.blackBox.zipIdx = [(0xd10043ff,0),(0x39003fe0,1),(0x39403fe0,2),
        (0x910043ff,3),(0xd65f03c0,4)] := by decide +kernel
    have b₀ (pc : Nat) (u : State) : next noneLeft pc 0xd10043ff u = u.base 31 (u.sp+size-16) := by rfl
    have b₁ (pc : Nat) (u : State) : next noneLeft pc 0x39003fe0 u =
        access u false ((u.sp+15)%size) 1 0 := by rfl
    have b₂ (pc : Nat) (u : State) : next noneLeft pc 0x39403fe0 u =
        access u true ((u.sp+15)%size) 1 0 := by rfl
    have b₃ (pc : Nat) (u : State) : next noneLeft pc 0x910043ff u = u.base 31 (u.sp+16) := by rfl
    have b₄ (pc : Nat) (u : State) : next noneLeft pc 0xd65f03c0 u = u := by rfl
    simp only [block,p,List.foldl_cons,List.foldl_nil,b₀,b₁,b₂,b₃,b₄]
    rfl
  simp only [call,invoke,a,b]
  rfl

private theorem zero (pc w : Nat) (h : w = 0xa9427bfd ∨ w = 0xa9414ff4 ∨ w = 0xa8c357f6)
    (t : State) : (next fields pc w t).raw 0 = t.raw 0 := by
  have loadEq (u : State) (p i : Nat) (ne : i ≠ 0) (nz : i ≠ 31) :
      (access u true p 8 i).raw 0 = u.raw 0 := by
    simp only [access,State.put,ite_true,show ¬8 = 16 by decide,nz,ite_false,other _ i 0 _ ne]
    rfl
  have q (k : Nat) (n : Nat) (q : k%32 = n) (ne : n ≠ 0) (nz : n ≠ 31)
      (p : Nat) (pp : DeployDalekDecode.reg k 10 = p) (a : p ≠ 0) (b : p ≠ 31)
      (base : DeployDalekDecode.reg k 5 = 31) (d : DeployDalekDecode.decode k = .pair 8) (ld : k.testBit 22 = true) :
      (next fields pc k t).raw 0 = t.raw 0 := by
    have first : DeployDalekDecode.reg k 0 = n := q
    simp only [next,d,op,double,base,pp,first,ld]
    split
    · rw [loadEq _ _ _ a b,loadEq _ _ _ ne nz]
    · rw [other _ _ _ _ (by decide),loadEq _ _ _ a b,loadEq _ _ _ ne nz]
  rcases h with rfl|rfl|rfl
  · exact q _ 29 rfl (by decide) (by decide) 30 rfl (by decide) (by decide) rfl rfl rfl
  · exact q _ 20 rfl (by decide) (by decide) 19 rfl (by decide) (by decide) rfl rfl rfl
  · exact q _ 22 rfl (by decide) (by decide) 21 rfl (by decide) (by decide) rfl rfl rfl

theorem last : (conclude s).raw 0 = (select (test (call s))).raw 0 := by
  have pos : (smallOrder.drop 150).zipIdx = [(0x0a130000,0),(0x9400064b,1),(0x72001c1f,2),
    (0x1a9f07e0,3),(0x910ac3ff,4),(0xa9427bfd,5),(0xa9414ff4,6),(0xa8c357f6,7),
    (0xd65f03c0,8)] := by decide +kernel
  have a (pc : Nat) (t : State) : next fields pc 0x0a130000 t = mask t := by rfl
  have b (pc : Nat) (t : State) : next fields pc 0x72001c1f t = test t := by rfl
  have c (pc : Nat) (t : State) : next fields pc 0x1a9f07e0 t = select t := by rfl
  have d (pc : Nat) (t : State) : (next fields pc 0x910ac3ff t).raw 0 = t.raw 0 :=
    other t 31 0 (t.sp+688) (by decide)
  have e (pc : Nat) (t : State) : next fields pc 0xd65f03c0 t = t := by rfl
  simp only [conclude,block,pos,List.foldl_cons,List.foldl_nil,e,
    zero _ 0xa8c357f6 (by decide),zero _ 0xa9414ff4 (by decide),
    zero _ 0xa9427bfd (by decide),d,c,b,a]
  rfl


private theorem width (h : s.g.size = 32) : (roundTrip s).g.size = 32 := by
  simp only [roundTrip,access,State.put,show ¬0 = 31 by decide,show ¬1 = 16 by decide,
    sized,h,ite_false,ite_true,Bool.false_eq_true,State.check]

private theorem short (x y : Nat) :
    (((x &&& y)%half%size).toUInt8).toNat = (y.toUInt32 &&& x.toUInt32).toUInt8.toNat := by
  rw [UInt32.toNat_toUInt8,UInt32.toNat_and,Nat.and_comm x]
  change (y &&& x)%2^32%2^64%2^8 = (y%2^32 &&& x%2^32)%2^8
  rw [← Nat.and_mod_two_pow,Nat.mod_mod_of_dvd _ (show 2^8 ∣ 2^64 by decide)]

private theorem linkSize (h : s.g.size = 32) : (links s).g.size = 32 := by
  simp only [links,mask,sized,h]

private theorem stored (h : s.g.size = 32) (sp : s.sp = 1440) (m : s.mem.size = 2560) :
    (call s).raw 0 = ((s.x 19).toUInt32 &&& (s.x 0).toUInt32).toUInt8.toNat := by
  have sl : (links s).sp = 1440 := by
    simp only [links,mask,State.sp,other _ 30 31 _ (by decide),other _ 0 31 _ (by decide)]
    exact sp
  rw [route]
  have check (u : State) (b : Bool) : (u.check b).raw 0 = u.raw 0 := rfl
  have ml : (links s).mem.size = 2560 := m
  rw [check,byte _ (linkSize s h) sl ml,links,other _ _ _ _ (by decide),mask,
    changed _ _ _ (by omega),short]

private theorem checked (x y : UInt32) (h : s.g.size = 32)
    (e : s.raw 0 = (x &&& y).toUInt8.toNat) :
    ((select (test s)).raw 0).toUInt32 = result x y := by
  rw [select,changed _ _ _ (by change 0 < s.g.size;omega),test]
  simp only [e,Nat.mod_eq_of_lt (UInt8.toNat_lt _),result]
  generalize x &&& y = a
  by_cases z : a.toUInt8 = 0
  · rw [z];rfl
  · have nz : a.toUInt8.toNat ≠ 0 := fun eq => z (UInt8.toNat_inj.mp eq)
    simp only [beq_eq_false_iff_ne.mpr nz,z,ite_false]
    rfl

theorem projected (h : s.g.size = 32) (sp : s.sp = 1440) (m : s.mem.size = 2560) :
    ((conclude s).x 0).toUInt32 = result (s.x 19).toUInt32 (s.x 0).toUInt32 := by
  have hc : (call s).g.size = 32 := by
    have check (u : State) (b : Bool) : (u.check b).g.size = u.g.size := rfl
    rw [route,check,width _ (linkSize s h)]
  have raw (u : State) : u.x 0 = u.raw 0 := rfl
  rw [raw (conclude s),last]
  exact checked _ _ _ hc (stored s h sp m)

#print axioms projected
end Fastpq.Security.DeployDalekReturn
