import FastpqDispatchOriginWords
import FastpqDispatchOriginLayout

/-! The native origin getter and the two setter calls in the lifecycle
scope. The world pointer is reloaded after the callback. Its journal can
have changed, or disappeared altogether. The callback must preserve the
private saved origin and the frame slots holding the state and frame
pointer. The stack and the state are separate byte regions. The helper
frames have private spill slots and return normally. The projection
retains the origin copies and omits unrelated stack writes, including
the cleanup flags.

TODO: derive the field layout, mapped addresses, helper frame ownership
and callback preservation from the loaded node. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn with_trigger_lifecycle_origin<
-- Rust: crates/iroha_core/src/smartcontracts/isi/triggers/set_lifecycle_journal.rs::pub(crate) fn lifecycle_origin(
-- Rust: crates/iroha_core/src/smartcontracts/isi/triggers/set_lifecycle_journal.rs::pub(crate) fn set_lifecycle_origin(
namespace Fastpq.Security.DispatchJournal
open DispatchOriginWords
open DispatchOriginLayout
open DispatchScope (State Origin)
open DispatchCopy (Bytes word)
open DispatchNative (Data destination)
open DispatchCapture (branch target decision lifeCheckPC lifeDirectPC lifeCatchPC lifeResultPC)
set_option maxHeartbeats 700000
set_option maxRecDepth 12288

def world (m : Bytes) (state : Nat) := word m (state+0x2168)
def journal (m : Bytes) (state : Nat) := world m state + 0x4c0

def Valid (m : Bytes) (state : Nat) : Prop :=
  world m state % 8 = 0 ∧ world m state ≠ 0 ∧
  state+0x2170 ≤ 2^64 ∧ journal m state+348 ≤ 2^64 ∧
  (state+0x2170 ≤ journal m state+336 ∨ journal m state+348 ≤ state+0x2168)

variable {σ : Type}

/-- The journal option uses a full-word niche. This relation says nothing
about the tag byte that the getter will return. -/
def Represents (m : Bytes) (j : Nat) (s : State σ) : Prop :=
  (word m j = 2 ↔ s.journal = none) ∧
  ∀ o, s.origin = some o → Rep (read m (j+336)) o

/-- Successful branches around the null and misalignment handlers. -/
def skips (pc : Nat) (ws : List Nat) (i : Nat) := do
  let w ← ws[i]?
  let width ← if w / 2^24 = 0xb4 then some 19
               else if w / 2^24 = 0x36 then some 14 else none
  let imm := w/32 % 2^width
  guard (imm < 2^(width-1))
  return pc+4*i+4*imm

def Edges : Prop :=
  skips lifeFetchPC lifeFetch 8 = some lifeReadPC ∧
  target lifeReadPC lifeRead 3 getterPC = some getterPC ∧
  target getterPC getter 4 asRefPC = some asRefPC ∧
  target getterPC getter 6 mapOriginPC = some mapOriginPC ∧
  target mapOriginPC mapOrigin 12 originFieldPC = some originFieldPC ∧
  lifeRead[4]?.map (destination (lifeReadPC+16)) = some lifeCheckPC ∧
  skips lifeSavePC lifeSave 8 = some lifeNullPC ∧
  skips lifeNullPC lifeNull 3 = some lifeInstallPC ∧
  target lifeInstallPC lifeInstall 8 setterPC = some setterPC ∧
  lifeInstall[9]?.map (destination (lifeInstallPC+36)) = some lifeCatchPC ∧
  lifeAfterPC = lifeCatchPC+72 ∧
  skips lifeAfterPC lifeAfter 13 = some lifeRestorePC ∧
  target lifeRestorePC lifeRestore 7 setterPC = some setterPC ∧
  lifeRestore[8]?.map (destination (lifeRestorePC+32)) = some lifeResultPC

theorem edges : Edges := by unfold Edges; decide +kernel

/-- X0 is the address of the journal option. SUBS / CSET NE selects
the address itself or the zero reference. -/
def reference (m : Bytes) (x0 : Nat) : Option Nat := do
  guard (asRef == [0xd10043ff,0xf90003e0,0xf9400008,0xf1000908,0x9a9f07e8,
    0x37000048,0x14000004,0xf94003e8,0xf90007e8,0x14000003,0xf90007ff,
    0x14000001,0xf94007e0,0x910043ff,0xd65f03c0])
  let ip ← branch asRef 5 (if word m x0 = 2 then 0 else 1)
  if ip = 10 then return 0
  guard (ip = 7)
  return x0

/-- The map closure copies X and W from offsets 336 and 344 into the
12-byte local at FP-12. The None arm writes only one byte at the caller's
X8. Inactive bytes there retain their initial values. -/
def project (m stack : Bytes) (x0 x8 : Nat) : Option Bytes := do
  guard (mapOrigin == [0xd100c3ff,0xa9027bfd,0x910083fd,0xf90003e8,0xf90007e0,
    0xf94007e8,0xf1000108,0x9a9f07e8,0x37000048,0x1400000a,0xf94007e0,
    0xd10033a8,0x94000000,0xf94003e9,0xf85f43a8,0xf9000128,0xb85fc3a8,
    0xb9000928,0x14000005,0xf94003e9,0x52801fe8,0x39000128,0x14000001,
    0xa9427bfd,0x9100c3ff,0xd65f03c0])
  let ip ← branch mapOrigin 8 (if x0 = 0 then 0 else 1)
  if ip = 19 then
    let w8 := (mapOrigin[20]! / 32 % 65536).toUInt8
    return fun p => if p = x8 then w8 else stack p
  guard (ip == 10 && originField ==
    [0xaa0803e9,0xf940a808,0xf9000128,0xb9415808,0xb9000928,0xd65f03c0])
  let tmp := write (fun _ => 0) (32-12) (read m (x0+336))
  return write stack x8 (read tmp (32-12))

def get (m stack : Bytes) (x0 x8 : Nat) : Option Bytes := do
  guard (getter == [0xd10083ff,0xa9017bfd,0x910043fd,0xf90007e8,0x94000000,
    0xf94007e8,0x94000000,0xa9417bfd,0x910083ff,0xd65f03c0])
  let ref ← reference m x0
  project m stack ref x8

def loaded (m stack : Bytes) (j x8 : Nat) : Bytes :=
  if word m j = 2 then fun p => if p = x8 then 255 else stack p
  else write stack x8 (read m (j+336))

theorem get_ok (m stack : Bytes) (j x8 : Nat) (ptr : j ≠ 0) :
    get m stack j x8 = some (loaded m stack j x8) := by
  have ref : reference m j = some (if word m j = 2 then 0 else j) := by
    unfold reference
    split <;> rfl
  rw [get,ref,loaded]
  split
  · rfl
  · change project m stack j x8 = some (write stack x8 (read m (j+336)))
    unfold project
    simp only [ptr,↓reduceIte]
    change some (write stack x8 (read (write (fun _ => 0) (32-12) (read m (j+336))) (32-12))) =
      some (write stack x8 (read m (j+336)))
    rw [read_write (fits_read _ _)]

def fetch (l : Nat) (y : Data) (m stack : Bytes) : Option (Bytes × Nat) := do
  guard (lifeFetch == [0xf950b408,0xf90033e8,0x92400908,0xb4000048,0x14000006,
    0xf94033e8,0xf1000108,0x1a9f17e8,0x36000108,0x1400000c] &&
    lifeRead == [0xf94033e8,0x91130100,0x910273e8,0x94000000,0x14000004])
  let w := word m (y.reg 0+0x2168)
  guard (w % 8 = 0 ∧ w ≠ 0)
  let v ← get m stack (w+0x4c0) (l+156)
  return (v, ← decision (v (l+156)).toNat)

/-- The low tag byte is tested only after the getter has returned. -/
def Fetched (l : Nat) (y : Data) (m stack : Bytes) (s : State σ) (v : Bytes) : Prop :=
  fetch l y m stack = some (v,if s.wrapped then lifeSavePC else lifeDirectPC) ∧
  Opt (read v (l+156)) s.origin ∧
  ((v (l+156)).toNat % 256 = 255 ↔ s.journal = none) ∧
  (s.journal = none → ∀ p, p ≠ l+156 → v p = stack p) ∧
  (s.journal ≠ none → read v (l+156) = read m (journal m (y.slot 72)+336))

theorem guarded {p : Prop} [Decidable p] (hp : p) : guard (f := Option) p = some () := by
  simp [guard,hp]

theorem fetched (l : Nat) (y : Data) (m stack : Bytes) (s : State σ)
    (state : y.reg 0 = y.slot 72) (valid : Valid m (y.slot 72))
    (rep : Represents m (journal m (y.slot 72)) s) :
    ∃ v, Fetched l y m stack s v := by
  let j := journal m (y.slot 72)
  let v := loaded m stack j (l+156)
  have result : fetch l y m stack = some (v,if (v (l+156)).toNat % 256 = 255
      then lifeDirectPC else lifeSavePC) := by
    have ok := get_ok m stack j (l+156) (by unfold j journal; omega)
    have good : word m (y.slot 72+0x2168) % 8 = 0 ∧ word m (y.slot 72+0x2168) ≠ 0 :=
      ⟨valid.1,valid.2.1⟩
    change get m stack (word m (y.slot 72+0x2168)+0x4c0) (l+156) = some v at ok
    simp only [fetch,state,guarded good,ok,DispatchCapture.route]
    rfl
  refine ⟨v,?_⟩
  rcases s with ⟨(_|old),sealedState,req,rest⟩
  · have no : word m j = 2 := rep.1.mpr rfl
    have val : v (l+156) = 255 := by simp only [v,loaded,no,↓reduceIte]
    rw [val] at result
    refine ⟨result,?_,by rw [val]; exact iff_of_true rfl rfl,?_,fun h => (h rfl).elim⟩
    · change (read v (l+156)).tag = 255
      rw [tag_read,val]
      rfl
    · intro _ p ne
      simp only [v,loaded,no,ne,↓reduceIte]
  · have yes : word m j ≠ 2 := by intro h; cases rep.1.mp h
    have readback : read v (l+156) = read m (j+336) := by
      unfold v loaded
      simp only [yes,↓reduceIte,read_write (fits_read _ _)]
    have right : Rep (read v (l+156)) old.origin := readback.symm ▸ rep.2 old.origin rfl
    have neq := some_tag right
    rw [tag_read] at neq
    have eq : (v (l+156)).toNat % 256 ≠ 255 := by
      rw [Nat.mod_eq_of_lt (v (l+156)).toNat_lt]
      exact neq
    simp only [eq,↓reduceIte] at result
    exact ⟨result,right,iff_of_false eq (by simp),fun h => (by cases h),fun _ => readback⟩

/-- The setter skips the assignments when the same full-word test
selects None. The two stores cover precisely bytes 336 through 347. -/
def set (m stack : Bytes) (x0 x1 : Nat) : Option Bytes := do
  guard (setter == [0xd10043ff,0xf90003e0,0xf90007e1,0xf9400008,0xf1000908,
    0x9a9f07e8,0x37000048,0x14000008,0xf94003e9,0xf94007e8,0xf940010a,
    0xf900a92a,0xb9400908,0xb9015928,0x14000001,0x910043ff,0xd65f03c0])
  let ip ← branch setter 6 (if word m x0 = 2 then 0 else 1)
  if ip = 15 then return m
  guard (ip = 8)
  return write m (x0+336) (read stack x1)

def changeOrigin (m : Bytes) (j : Nat) (a : Raw) :=
  if word m j = 2 then m else write m (j+336) a

theorem set_ok (m stack : Bytes) (x0 x1 : Nat) :
    set m stack x0 x1 = some (changeOrigin m x0 (read stack x1)) := by
  unfold set changeOrigin
  split <;> rfl

structure Updated (m n : Bytes) (state : Nat) (s : State σ) (a : Raw) (o : Origin) : Prop where
  worldPtr : world n state = world m state
  correct : Represents n (journal n state) (s.setOrigin o)
  absent : s.journal = none → n = m
  present : s.journal ≠ none → read n (journal n state+336) = a
  same : ∀ p, p < journal m state+336 ∨ journal m state+348 ≤ p → n p = m p

theorem update (m : Bytes) (state : Nat) (s : State σ) {a : Raw} {o : Origin}
    (valid : Valid m state) (rep : Represents m (journal m state) s)
    (fit : Fits a) (value : Rep a o) :
    Updated m (changeOrigin m (journal m state) a) state s a o := by
  let j := journal m state
  rcases s with ⟨(_|old),sealedState,req,rest⟩
  · simp only [changeOrigin,rep.1.mpr rfl,↓reduceIte]
    exact ⟨rfl,rep,fun _ => rfl,fun h => (h rfl).elim,fun _ _ => rfl⟩
  · have yes : word m (journal m state) ≠ 2 := by intro h; cases rep.1.mp h
    simp only [changeOrigin,yes,↓reduceIte]
    let n := write m (j+336) a
    have ptr : world n state = world m state :=
      word_write_other _ _ _ _ valid.2.2.2.2
    have addr : journal n state = j := congrArg (· + 0x4c0) ptr
    have tag : word n j ≠ 2 := by
      unfold n
      rw [word_write_other _ _ _ _ (by omega)]
      exact yes
    have ok : read n (journal n state+336) = a := by
      rw [addr]
      exact read_write fit _ _
    refine ⟨ptr,⟨?_,?_⟩,fun h => (by cases h),fun _ => ok,
      fun p outside => byte_write_other _ _ _ p outside⟩
    · rw [show journal (write m (journal m state+336) a) state = j from addr]
      exact iff_of_false tag (by simp [DispatchScope.State.setOrigin])
    · intro z hz
      have eq : o = z := Option.some.inj hz
      subst z
      exact ok.symm ▸ value

/-- On the guarded branch, save the getter's result at SP+144 and pass
the new origin at FP-64 to the first setter. -/
def install (l : Nat) (y : Data) (m v : Bytes) : Option (Bytes × Bytes) := do
  guard (lifeSave == [0xf94027e8,0xf849c3e9,0xf9004be9,0xb940a7e9,0xb9009be9,
    0xf950b508,0xf9001fe8,0x92400908,0xb40001c8,0x14000012] &&
    lifeNull == [0xf9401fe8,0xf1000108,0x1a9f17e8,0x36000108,0x14000011] &&
    lifeInstall == [0xf9402be8,0xf9401fe9,0x91130120,0xf9400109,0xd10103a1,
    0xf81c03a9,0xb9400908,0xb81c83a8,0x94000000,0x14000004])
  let save := write v (l+144) (read v (l+156))
  let w := word m (y.slot 72+0x2168)
  guard (w % 8 = 0 ∧ w ≠ 0)
  let x1 := y.reg 29 - 64
  let frame := write save x1 (read m (y.slot 80))
  return (← set m frame (w+0x4c0) x1,frame)

/-- Catch returns to the same private slots, but the world and journal
are reloaded. The setter receives the saved origin at FP-48. -/
def restore (l : Nat) (y : Data) (m v : Bytes) : Option Bytes := do
  guard (lifeAfter == [0x14000001,0xf94027e8,0x52800029,0x381bd3a9,0x381be3a9,
    0xf950b508,0xf9000fe8,0x92400908,0xb4000048,0x14000006,0xf9400fe8,
    0xf1000108,0x1a9f17e8,0x36000108,0x14000010] &&
    lifeRestore == [0xf9400fe8,0x91130100,0xf9404be8,0xd100c3a1,0xf81d03a8,
    0xb9409be8,0xb81d83a8,0x94000000,0x1400000e])
  let w := word m (y.slot 72+0x2168)
  guard (w % 8 = 0 ∧ w ≠ 0)
  let x1 := y.reg 29 - 48
  let frame := write v x1 (read v (l+144))
  set m frame (w+0x4c0) x1

theorem install_ok (l : Nat) (y : Data) (m v : Bytes) (s : State σ) (o : Origin)
    (fp : y.reg 29 = l+592) (valid : Valid m (y.slot 72))
    (rep : Represents m (journal m (y.slot 72)) s) (arg : Rep (read m (y.slot 80)) o) :
    ∃ n frame, install l y m v = some (n,frame) ∧
      Updated m n (y.slot 72) s (read m (y.slot 80)) o ∧
      read frame (l+528) = read m (y.slot 80) ∧ read frame (l+144) = read v (l+156) := by
  let save := write v (l+144) (read v (l+156))
  let frame := write save (l+528) (read m (y.slot 80))
  have new : read frame (l+528) = read m (y.slot 80) := read_write (fits_read _ _) _ _
  have old : read frame (l+144) = read v (l+156) := by
    unfold frame save
    rw [read_write_other _ _ _ _ (by omega),read_write (fits_read _ _)]
  refine ⟨_,frame,?_,update m _ s valid rep (fits_read _ _) arg,new,old⟩
  have good : word m (y.slot 72+0x2168) % 8 = 0 ∧ word m (y.slot 72+0x2168) ≠ 0 :=
    ⟨valid.1,valid.2.1⟩
  have addr : y.reg 29 - 64 = l+528 := by omega
  have call := set_ok m frame (word m (y.slot 72+0x2168)+0x4c0) (l+528)
  rw [new] at call
  unfold frame save at call
  simp only [install,addr,guarded good,call]
  rfl

theorem restore_ok (l : Nat) (y : Data) (post v : Bytes) (s : State σ) (previous : Origin)
    (fp : y.reg 29 = l+592) (valid : Valid post (y.slot 72))
    (rep : Represents post (journal post (y.slot 72)) s)
    (arg : Rep (read v (l+144)) previous) :
    ∃ n, restore l y post v = some n ∧ Updated post n (y.slot 72) s (read v (l+144)) previous := by
  have good : word post (y.slot 72+0x2168) % 8 = 0 ∧ word post (y.slot 72+0x2168) ≠ 0 :=
    ⟨valid.1,valid.2.1⟩
  refine ⟨_,?_,update post _ s valid rep (fits_read _ _) arg⟩
  have addr : y.reg 29 - 48 = l+544 := by omega
  simp only [restore,addr,guarded good,set_ok,read_write (fits_read _ _)]
  rfl

/-- The post-callback state can replace or remove the journal. The prior
origin is read from the preserved private spill, never from that journal. -/
def Wrapped (l : Nat) (y : Data) (m v : Bytes) (s : State σ) : Prop :=
  ∀ previous o, s.origin = some previous → Rep (read m (y.slot 80)) o →
    ∃ n frame, install l y m v = some (n,frame) ∧
      Updated m n (y.slot 72) s (read m (y.slot 80)) o ∧
      read frame (l+528) = read m (y.slot 80) ∧ read frame (l+144) = read v (l+156) ∧
      ∀ (post t : Bytes) (after : State σ), Valid post (y.slot 72) →
        Represents post (journal post (y.slot 72)) after →
        read t (l+144) = read frame (l+144) →
          ∃ z, restore l y post t = some z ∧
            Updated post z (y.slot 72) after (read v (l+156)) previous

def Verified : Prop :=
  Edges ∧ ∀ {σ : Type} (l : Nat) (y : Data) (m stack : Bytes) (s : State σ),
    y.reg 0 = y.slot 72 → y.reg 29 = l+592 → Valid m (y.slot 72) →
    Represents m (journal m (y.slot 72)) s →
    ∃ v, Fetched l y m stack s v ∧ Wrapped l y m v s

theorem verified : Verified := by
  refine ⟨edges,?_⟩
  intro σ l y m stack s state fp valid rep
  obtain ⟨v,result⟩ := fetched l y m stack s state valid rep
  refine ⟨v,result,?_⟩
  intro previous o present arg
  obtain ⟨n,frame,ran,ok,new,old⟩ := install_ok l y m v s o fp valid rep arg
  refine ⟨n,frame,ran,ok,new,old,?_⟩
  intro post t after good model saved
  have repr := result.2.1
  rw [present] at repr
  have same := saved.trans old
  have prior : Rep (read t (l+144)) previous := by rw [same]; exact repr
  obtain ⟨z,run,right⟩ := restore_ok l y post t after previous fp good model prior
  rw [same] at right
  exact ⟨z,run,right⟩

#print axioms edges
#print axioms get_ok
#print axioms guarded
#print axioms fetched
#print axioms set_ok
#print axioms update
#print axioms install_ok
#print axioms restore_ok
#print axioms verified

end Fastpq.Security.DispatchJournal
