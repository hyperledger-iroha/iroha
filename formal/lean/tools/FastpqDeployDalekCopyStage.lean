import FastpqDeployDalekCopySites

/-! Validator words 27–31. The LDP takes both source vectors before
the STP writes the indirect input. The proof permits source/destination
overlap whenever the source is readable in this machine's memory. -/
namespace Fastpq.Security.DeployDalekCopy
open DeployDalekMachine (State Mem load store write access bytes size sext)
open DeployDalekMemory (Ready ready)
open DeployDalekCalls (top block next noneLeft)
open DeployDalekReturn (sized other changed)
open DeployDalekDecode (reg decode)
open DeployWords (validate decompressEntry)
set_option maxHeartbeats 300000
set_option maxRecDepth 14000

def readKey (s : State) :=
  let p := (s.raw 19+0)%size
  access (access s true p 16 0) true (p+16) 16 1

def saveKey (s : State) :=
  let p := (s.raw 29+(size-3)*16)%size
  access (access s false p 16 0) false (p+16) 16 1

def keyBody (s : State) := saveKey (readKey s)
def keyEntry (s : State) := link 31 (block noneLeft (site 27) ((validate.drop 27).take 4) s)

theorem keyWord : decode validate[31]! = .bl ∧ validate[31]! >>> 26 = 37 ∧
    GuardControl.target (site 31) validate[31]! = decompressEntry := ⟨rfl,rfl,rfl⟩

theorem keyFlow (s : State) :
    let t := keyBody s
    keyEntry s = ((t.base 8 (t.sp+168)).base 0 ((t.base 8 (t.sp+168)).raw 29+size-48)).put 30
      (site 32) := by
  have pair (pc w n k : Nat) (ld : Bool) (t : State)
      (d : decode w = .pair 16) (dir : w.testBit 22 = ld) (rn : reg w 5 = n)
      (a : reg w 0 = 0) (b : reg w 10 = 1) (mode : (w >>> 23)%4 = 2)
      (off : sext ((w >>> 15)%128) 7 * 16 = k) :
      let p := (t.raw n+k)%size
      next noneLeft pc w t = access (access t ld p 16 0) ld (p+16) 16 1 := by
    rw [next,d]
    simp only [DeployDalekMachine.op,DeployDalekMachine.double,dir,rn,a,b,mode,off,
      show (2:Nat) ≠ 1 by decide,↓reduceIte]
  have fetch (pc : Nat) (t : State) : next noneLeft pc 0xad400660 t = readKey t :=
    pair pc 0xad400660 19 0 true t rfl rfl rfl rfl rfl rfl rfl
  have spill (pc : Nat) (t : State) : next noneLeft pc 0xad3e87a0 t = saveKey t :=
    pair pc 0xad3e87a0 29 ((size-3)*16) false t rfl rfl rfl rfl rfl rfl rfl
  have add (pc : Nat) (t : State) : next noneLeft pc 0x9102a3e8 t = t.base 8 (t.sp+168) := rfl
  have sub (pc : Nat) (t : State) : next noneLeft pc 0xd100c3a0 t =
      t.base 0 (t.raw 29+size-48) := rfl
  have words : ((validate.drop 27).take 4).zipIdx =
      [(0xad400660,0),(0xad3e87a0,1),(0x9102a3e8,2),(0xd100c3a0,3)] := by rfl
  simp only [keyEntry,link,keyWord.2.1,beq_self_eq_true,↓reduceIte,
    show site 31+4 = site 32 from rfl,block,words,List.foldl_cons,List.foldl_nil,
    fetch,spill,add,sub,keyBody]

structure KeySource (s : State) : Prop where
  g : s.g.size = 32
  q : s.q.size = 32
  sp : s.sp = top
  fp : s.raw 29 = top+384
  m : s.mem.size = 2560
  safe : s.raw 19+32 ≤ size
  ready : Ready s.mem (s.raw 19) 32

structure KeyVectors (s t : State) : Prop where
  g : t.g = s.g
  q : t.q.size = 32
  mem : t.mem = s.mem
  ok : t.ok = s.ok
  c : t.c = s.c
  z : t.z = s.z
  lo : t.v 0 = (load s.mem (s.raw 19) 16).1
  hi : t.v 1 = (load s.mem (s.raw 19+16) 16).1

theorem keyVectors (s : State) (h : KeySource s) : KeyVectors s (readKey s) := by
  have first : load s.mem (s.raw 19) 16 = ((load s.mem (s.raw 19) 16).1,true) :=
    Prod.ext rfl ((ready ..).mpr (h.ready.slice 0 16 (by decide)))
  have second : load s.mem (s.raw 19+16) 16 = ((load s.mem (s.raw 19+16) 16).1,true) :=
    Prod.ext rfl ((ready ..).mpr (h.ready.slice 16 16 (by decide)))
  have safe := h.safe
  rw [readKey,Nat.add_zero,Nat.mod_eq_of_lt (by omega : s.raw 19 < size),loadQ _ _ _ _ first]
  have upper (x : Nat) : access (s.vec 0 x) true (s.raw 19+16) 16 1 =
      (s.vec 0 x).vec 1 (load s.mem (s.raw 19+16) 16).1 :=
    loadQ (s.vec 0 x) _ _ _ second
  rw [upper]
  refine KeyVectors.mk rfl ?_ rfl rfl rfl rfl ?_ ?_ <;>
    simp only [State.vec,State.v,↓reduceIte,Array.size_setIfInBounds,h.q,
      Array.getElem?_setIfInBounds_ne (by decide : 1 ≠ 0),
      Array.getElem?_setIfInBounds_self,show 0 < 32 by decide,show 1 < 32 by decide,
      Option.getD_some,Nat.mod_eq_of_lt (word s.mem (s.raw 19)).2,
      Nat.mod_eq_of_lt (word s.mem (s.raw 19+16)).2]

structure KeyStored (s t : State) : Prop where
  g : t.g = s.g
  q : t.q.size = 32
  mem : t.mem = write s.mem (top+336) (bytes s.mem (s.raw 19) 32)
  ok : t.ok = s.ok
  c : t.c = s.c
  z : t.z = s.z

theorem keyStored (s t : State) (h : KeySource s) (k : KeyVectors s t) :
    KeyStored s (saveKey t) := by
  have fp : t.raw 29 = top+384 := by rw [State.raw,k.g];exact h.fp
  have room : top+336+32 ≤ s.mem.size := by rw [h.m];decide
  have image := Image.start s.mem (s.raw 19) (top+336) 32
  have a := image.add h.ready room 0 (by decide)
  have b := a.add h.ready room 16 (by decide)
  have full := b.finish h.ready room (by
    intro j hj
    by_cases lo : j < 16
    · exact ⟨0,by simp,by omega⟩
    · exact ⟨16,by simp,by omega⟩)
  rw [saveKey,fp,show (top+384+(size-3)*16)%size = top+336 from rfl,
    storePair _ _ _ _ (by rw [k.mem];exact room),k.lo,k.hi]
  refine ⟨k.g,k.q,?_,k.ok,k.c,k.z⟩
  simp only [k.mem]
  exact full

structure Key (s t : State) : Prop where
  ok : t.ok = s.ok
  sp : t.sp = top
  g : t.g.size = 32
  q : t.q.size = 32
  mem : t.mem = write s.mem (top+336) (bytes s.mem (s.raw 19) 32)
  x0 : t.x 0 = top+336
  x8 : t.x 8 = top+168
  lr : t.x 30 = site 32
  same : ∀ i, i ≠ 0 → i ≠ 8 → i ≠ 30 → t.raw i = s.raw i
  c : t.c = s.c
  z : t.z = s.z
  bounded : Bounded s → Bounded t

theorem keyArgs (s t : State) (h : KeySource s) (k : KeyStored s t) :
    Key s (((t.base 8 (t.sp+168)).base 0 ((t.base 8 (t.sp+168)).raw 29+size-48)).put 30
      (site 32)) := by
  have same (i : Nat) : t.raw i = s.raw i := by rw [State.raw,k.g];rfl
  have sp : t.sp = top := (same 31).trans h.sp
  have fp : t.raw 29 = top+384 := (same 29).trans h.fp
  rw [other t 8 29 _ (by decide),fp,sp]
  let a := t.base 8 (top+168)
  let b := a.base 0 (top+384+size-48)
  have gt : t.g.size = 32 := k.g ▸ h.g
  have ga : a.g.size = 32 := (sized t 8 _).trans gt
  have gb : b.g.size = 32 := (sized a 0 _).trans ga
  have keep (i : Nat) (x : i ≠ 0) (y : i ≠ 8) (z : i ≠ 30) :
      (b.put 30 (site 32)).raw i = s.raw i :=
    (other b 30 i (site 32) (Ne.symm z)).trans
      ((other a 0 i (top+384+size-48) (Ne.symm x)).trans
        ((other t 8 i (top+168) (Ne.symm y)).trans (same i)))
  refine ⟨k.ok,(keep 31 (by decide) (by decide) (by decide)).trans h.sp,
    (sized b 30 (site 32)).trans gb,k.q,k.mem,?_,?_,?_,keep,k.c,k.z,?_⟩
  · exact (other b 30 0 (site 32) (by decide)).trans
      ((changed a 0 (top+384+size-48) (by omega)).trans (by rfl))
  · exact (other b 30 8 (site 32) (by decide)).trans
      ((other a 0 8 (top+384+size-48) (by decide)).trans
        ((changed t 8 (top+168) (by omega)).trans (by rfl)))
  · exact (changed b 30 (site 32) (by omega)).trans (by rfl)
  · intro bound
    have bt : Bounded t := fun i hi => by rw [same i];exact bound i hi
    exact ((bt.base _ _).base _ _).put _ _

theorem staged (s : State) (h : KeySource s) : Key s (keyEntry s) := by
  rw [keyFlow]
  exact keyArgs s (keyBody s) h (keyStored s (readKey s) h (keyVectors s h))

#print axioms keyFlow
#print axioms keyVectors
#print axioms keyStored
#print axioms staged
end Fastpq.Security.DeployDalekCopy
