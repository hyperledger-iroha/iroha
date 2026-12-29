import FastpqGuardChildFrame

/-! The arm64 product and repeated-square helpers save X20 and X19 in
a single 16-byte frame. The product restores them at word 128, the
square at word 95. Neither spills LR. All SP arguments below denote
the caller's SP before the pre-indexed store. -/
namespace Fastpq.Security.GuardLeafFrame
open WideStack (Stack get put)
open GuardSave (Bank CPU set)
open GuardKeyFrame (Op decode)
open GuardChildFrame (localize)
open ReturnSave (store load)
open DecoderRefinement (writeLE)
set_option maxRecDepth 16384
set_option maxHeartbeats 250000

inductive Helper where
  | product
  | squareN
  deriving Repr, DecidableEq

def words : Helper → List Nat
  | .product => GuardText.product
  | .squareN => GuardText.squareN

def entry : Helper → Nat
  | .product => GuardText.productEntry
  | .squareN => GuardText.squareNEntry

def restoreAt : Helper → Nat
  | .product => 128
  | .squareN => 95

def opening : List Op := [.pre 20 19 16]
def closing : List Op := [.post 20 19 16,.plain (.ret 30)]

def Linked (k : Helper) : Prop :=
  ((words k).take 1).mapM decode = some opening ∧
    ((words k).drop (restoreAt k)).mapM decode = some closing

theorem sites (k : Helper) : Linked k := by cases k <;> exact ⟨rfl,rfl⟩

private theorem pre (w : Nat) (eq : decode w = some (.pre 20 19 16)) : w = 0xa9bf4ff4 := by
  simp only [GuardKeyFrame.decode] at eq
  split at eq
  · simp only [Option.some.injEq,GuardKeyFrame.Op.pre.injEq] at eq
    omega
  split at eq
  · simp at eq
  cases h : GuardSave.decode w <;> simp [h] at eq

private theorem post (w : Nat) (eq : decode w = some (.post 20 19 16)) : w = 0xa8c14ff4 := by
  simp only [GuardKeyFrame.decode] at eq
  split at eq
  · simp at eq
  split at eq
  · simp only [Option.some.injEq,GuardKeyFrame.Op.post.injEq] at eq
    omega
  cases h : GuardSave.decode w <;> simp [h] at eq

private theorem ret (w : Nat) (eq : decode w = some (.plain (.ret 30))) : w = 0xd65f03c0 := by
  simp only [GuardKeyFrame.decode] at eq
  split at eq
  · simp at eq
  split at eq
  · simp at eq
  have base : GuardSave.decode w = some (.ret 30) := by
    cases h : GuardSave.decode w <;> simp [h] at eq
    rw [eq]
  simp only [GuardSave.decode] at base
  repeat' split at base
  all_goals simp at base
  all_goals omega

/-- The decoder selects these exact words, including the indexed forms,
the adjustment magnitude, both register numbers and RET's operand. -/
theorem unique (a b c : Nat) :
    (decode a = some (.pre 20 19 16) ∧ decode b = some (.post 20 19 16) ∧
      decode c = some (.plain (.ret 30))) ↔
    (a = 0xa9bf4ff4 ∧ b = 0xa8c14ff4 ∧ c = 0xd65f03c0) := by
  constructor
  · rintro ⟨x,y,z⟩
    exact ⟨pre a x,post b y,ret c z⟩
  · rintro ⟨rfl,rfl,rfl⟩
    exact ⟨rfl,rfl,rfl⟩

def save (s : Stack) (sp : Nat) (r : Bank) : Stack := store s (sp-16) (r 20,r 19)

def reload (last r : Bank) : Bank := set (set last 20 (r 20)) 19 (r 19)

def enter (k : Helper) (s : Stack) (sp slide : Nat) (r : Bank) :=
  GuardKeyFrame.run ⟨sp,slide+entry k,r,s⟩ ((words k).take 1)

def leave (k : Helper) (m : Stack) (sp slide : Nat) (last : Bank) :=
  GuardKeyFrame.run ⟨sp-16,slide+entry k+4*restoreAt k,last,m⟩
    ((words k).drop (restoreAt k))

theorem entered (k : Helper) (s : Stack) (sp slide : Nat) (r : Bank) :
    enter k s sp slide r = some ⟨sp-16,slide+entry k+4,r,save s sp r⟩ := by
  rw [enter,GuardKeyFrame.run,(sites k).1]
  rfl

theorem left (k : Helper) (m : Stack) (sp slide : Nat) (last : Bank) (hsp : 16 ≤ sp) :
    let pair := load m (sp-16)
    leave k m sp slide last =
      some ⟨sp,(last 30).toNat,set (set last 20 pair.1) 19 pair.2,m⟩ := by
  rw [leave,GuardKeyFrame.run,(sites k).2]
  simp only [Option.map_some,closing,List.foldl_cons,List.foldl_nil,GuardKeyFrame.step,
    GuardSave.step,Nat.sub_add_cancel hsp]
  rfl

theorem bytes (s : Stack) (sp : Nat) (r : Bank) :
    get (save s sp r) (sp-16) 16 =
      writeLE 8 (r 20).toNat ++ writeLE 8 (r 19).toNat := by
  have pair := (KeyStoreOps.adjacent s (sp-16) (writeLE 8 (r 20).toNat)
    (writeLE 8 (r 19).toNat)).1
  rw [CompactFields.width] at pair
  rw [save,ReturnSave.store,ChallengeStack.pair,pair]
  exact AffineFrame.read _ _ _ _ (by simp only [List.length_append,CompactFields.width])

theorem outside (s : Stack) (sp : Nat) (r : Bank) (p n : Nat) (hsp : 16 ≤ sp)
    (h : p+n ≤ sp-16 ∨ sp ≤ p) : get (save s sp r) p n = get s p n :=
  ReturnSave.elsewhere _ _ _ _ _ (by omega)

theorem outside_byte (s : Stack) (sp : Nat) (r : Bank) (i : Nat) (hsp : 16 ≤ sp)
    (h : i < sp-16 ∨ sp ≤ i) : save s sp r i = s i :=
  (List.cons.inj (outside s sp r i 1 hsp (by omega))).1

private theorem localize_put (origin : Nat) (s : Stack) (p : Nat) (bs : NoritoProof.Bytes) :
    localize origin (put s (origin+p) bs) = put (localize origin s) p bs := by
  funext i
  simp only [GuardChildFrame.localize,WideStack.put,Nat.add_le_add_iff_left,Nat.add_sub_add_left]

theorem localize_save (origin sp : Nat) (s : Stack) (r : Bank) (h : 16 ≤ sp) :
    localize origin (save s (origin+sp) r) = save (localize origin s) sp r := by
  simp only [save,ReturnSave.store,ChallengeStack.pair,show origin+sp-16 = origin+(sp-16) by omega,
    Nat.add_assoc,localize_put]

theorem localize_load (origin sp : Nat) (s : Stack) (h : 16 ≤ sp) :
    load s (origin+sp-16) = load (localize origin s) (sp-16) := by
  simp only [ReturnSave.load,ChallengeStack.word,WideStack.get,GuardChildFrame.localize,
    show origin+sp-16 = origin+(sp-16) by omega,Nat.add_assoc]

/-- Resolve the exact two little-endian words at caller-relative offsets
sp-16 and sp-8 even when all the surrounding bytes may change. -/
theorem local_bytes (origin sp : Nat) (s : Stack) (r : Bank) (h : 16 ≤ sp) :
    get (localize origin (save s (origin+sp) r)) (sp-16) 16 =
      writeLE 8 (r 20).toNat ++ writeLE 8 (r 19).toNat := by
  rw [localize_save _ _ _ _ h,bytes]

theorem recovered (s m : Stack) (sp : Nat) (r : Bank) (hsp : 16 ≤ sp)
    (intact : ∀ i, sp-16 ≤ i → i < sp → m i = save s sp r i) :
    load m (sp-16) = (r 20,r 19) := by
  have one (a : Nat) (lo : sp-16 ≤ a) (hi : a+8 ≤ sp) :
      get m a 8 = get (save s sp r) a 8 := by
    apply List.map_congr_left
    intro j hj
    have bound := List.mem_range.mp hj
    exact intact _ (by omega) (by omega)
  have both : load m (sp-16) = load (save s sp r) (sp-16) := by
    simp (disch := omega) only [ReturnSave.load,ChallengeStack.word,one]
  exact both.trans (ReturnSave.stored ..)

def Returned (k : Helper) (m : Stack) (sp slide : Nat) (r last : Bank) : Prop :=
  leave k m sp slide last = some ⟨sp,(r 30).toNat,reload last r,m⟩ ∧
    reload last r 20 = r 20 ∧ reload last r 19 = r 19 ∧
    ∀ i, i ≠ 19 → i ≠ 20 → reload last r i = last i

theorem resumed (k : Helper) (s m : Stack) (sp slide : Nat) (r last : Bank)
    (hsp : 16 ≤ sp) (link : last 30 = r 30)
    (intact : ∀ i, sp-16 ≤ i → i < sp → m i = save s sp r i) :
    Returned k m sp slide r last := by
  refine ⟨?_,rfl,rfl,?_⟩
  · rw [left _ _ _ _ _ hsp,recovered s m sp r hsp intact,link]
    rfl
  · intro i a b
    simp [reload,GuardSave.set,a,b]

theorem from_bytes (k : Helper) (s m : Stack) (sp slide : Nat) (r last : Bank)
    (hsp : 16 ≤ sp) (link : last 30 = r 30)
    (intact : get m (sp-16) 16 = get (save s sp r) (sp-16) 16) :
    Returned k m sp slide r last := by
  apply resumed k s m sp slide r last hsp link
  intro i lo hi
  have j : i-(sp-16) < 16 := by omega
  have eq := congrArg (fun bs => bs[i-(sp-16)]?) intact
  simp only [WideStack.get,List.getElem?_map,List.getElem?_range,j,Option.map_some,
    Nat.add_sub_of_le lo,Option.some.injEq] at eq
  exact eq

theorem from_local (k : Helper) (s m : Stack) (origin sp slide : Nat) (r last : Bank)
    (hsp : 16 ≤ sp) (link : last 30 = r 30)
    (intact : ∀ i, sp-16 ≤ i → i < sp →
      localize origin m i = save (localize origin s) sp r i) :
    Returned k m (origin+sp) slide r last := by
  apply resumed k s m (origin+sp) slide r last (by omega) link
  intro i lo hi
  have eq := intact (i-origin) (by omega) (by omega)
  rw [← localize_save origin sp s r hsp] at eq
  simp only [GuardChildFrame.localize,show origin+(i-origin) = i by omega] at eq
  exact eq

structure Checked : Prop where
  instructions : ∀ k, Linked k
  encoding : ∀ a b c,
    (decode a = some (.pre 20 19 16) ∧ decode b = some (.post 20 19 16) ∧
      decode c = some (.plain (.ret 30))) ↔
    (a = 0xa9bf4ff4 ∧ b = 0xa8c14ff4 ∧ c = 0xd65f03c0)
  entryState : ∀ k s sp slide r, enter k s sp slide r =
    some ⟨sp-16,slide+entry k+4,r,save s sp r⟩
  contents : ∀ s sp r, get (save s sp r) (sp-16) 16 =
    writeLE 8 (r 20).toNat ++ writeLE 8 (r 19).toNat
  footprint : ∀ s sp r p n, 16 ≤ sp → p+n ≤ sp-16 ∨ sp ≤ p →
    get (save s sp r) p n = get s p n
  localized : ∀ origin sp s r, 16 ≤ sp →
    localize origin (save s (origin+sp) r) = save (localize origin s) sp r
  localWords : ∀ origin sp s r, 16 ≤ sp →
    get (localize origin (save s (origin+sp) r)) (sp-16) 16 =
      writeLE 8 (r 20).toNat ++ writeLE 8 (r 19).toNat
  registers : ∀ k s m sp slide (r last : Bank), 16 ≤ sp → last 30 = r 30 →
    (∀ i, sp-16 ≤ i → i < sp → m i = save s sp r i) → Returned k m sp slide r last
  caller : ∀ k s m origin sp slide (r last : Bank), 16 ≤ sp → last 30 = r 30 →
    (∀ i, sp-16 ≤ i → i < sp → localize origin m i = save (localize origin s) sp r i) →
    Returned k m (origin+sp) slide r last

theorem checked : Checked :=
  ⟨sites,unique,entered,bytes,outside,localize_save,local_bytes,resumed,from_local⟩

end Fastpq.Security.GuardLeafFrame
