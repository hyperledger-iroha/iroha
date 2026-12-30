import FastpqDeployTapeLoop

/-! The first 152 bytes of the 232-byte tape include the effects Vec,
the original entry and its source. The same embedded entry is also an
88-byte standalone array element. Only the active route bytes are read.
The last 80 bytes of the tape belong to the charge and custody ledger.

TODO: derive the nested Vec allocation and ownership metadata from the
original PendingFastpqEffectsDecodeV1 and refine all typed operation
borrows to the concrete Rust representation. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::pub struct FastpqExecutionEffectsV1 {
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read.rs::fn verify_record(
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::pub fn execution_effects_digest_v1(
namespace Fastpq.Security.DeployTapeHeader
open DeployResult (Image)
open DeployContext (read read64 encode readWritten)
open DeployTapeStorage (Memory Region same view)
open DeployTapeLoop (hash loaded)
open SourceAdmission (Entry Source Hash)
open DeployArchiveRead (Tape)
set_option maxHeartbeats 650000
set_option maxRecDepth 16384

def entry (e : Entry) : Image := fun i =>
  if i < 4 then encode (if e.route.isSome then 1 else 0) i
  else if i < 40 then
    match e.route with
    | none => none
    | some (id,h) => if i < 36 then h.toList[i-4]? else encode id.toNat (i-36)
  else if i < 72 then e.hash.toList[i-40]?
  else if i < 80 then encode e.dataSpace.toNat (i-72)
  else if i = 80 then encode (ManifestCodec.kind e.kind) 0 else none

def source (s : Source) : Image := fun i =>
  if i < 32 then s.network.toList[i]? else encode s.height.toNat (i-32)

/-- Fixed-width source context. The effects allocation has a separate
address and length. A nonempty source fixes the initialized prefix. -/
def tape (ptr : Nat) (t : Tape) : Image := fun i =>
  if i < 8 then encode t.effects.length i
  else if i < 16 then encode ptr (i-8)
  else if i < 24 then encode t.effects.length (i-16)
  else if i < 112 then entry t.entry (i-24)
  else if i < 152 then source t.source (i-112)
  else none

def atByte (x : Image) (offset : Nat) : Image := fun i => x (offset+i)

theorem shift (x : Image) (a off n : Nat) :
    read (atByte x a) off n = read x (a+off) n := by
  apply DeployCustody.sameRead
  intro i _
  simp [atByte,Nat.add_assoc]

theorem shiftHash (x : Image) (a off : Nat) :
    hash (atByte x a) off = hash x (a+off) := by
  apply Vector.ext
  intro i hi
  simp [DeployTapeLoop.hash,atByte,Nat.add_assoc]

def getEntry (x : Image) : Entry :=
  ⟨hash x 40,if read x 80 1 = 0 then .executionCall else .protocolPurpose,
   if read x 0 4 = 0 then none else some ((read x 36 4).toUInt32,hash x 4),
   (read64 x 72).toUInt64⟩

def getSource (x : Image) : Source := ⟨hash x 0,(read64 x 32).toUInt64⟩

theorem routeTag {x : Image} {e : Entry} (ok : same x (entry e) 88) :
    read x 0 4 = if e.route.isSome then 1 else 0 := by
  apply readWritten _ _ _ _ _ (by split <;> decide)
  intro i lt
  rw [ok _ (by omega)]
  simp only [entry,Nat.zero_add,lt,↓reduceIte]

theorem lane {x : Image} {e : Entry} (ok : same x (entry e) 88)
    {id h} (present : e.route = some (id,h)) :
    read x 36 4 = id.toNat ∧ hash x 4 = h := by
  refine ⟨readWritten _ _ _ _ ?_ id.toNat_lt,loaded ?_⟩
  all_goals
    intro i hi
    rw [ok _ (by omega)]
    simp only [entry,present,Nat.add_sub_cancel_left]
    repeat' first | rfl | omega | split

theorem fields {x : Image} {e : Entry} (ok : same x (entry e) 88) :
    hash x 40 = e.hash ∧ read64 x 72 = e.dataSpace.toNat ∧
    read x 80 1 = ManifestCodec.kind e.kind := by
  have fits : ManifestCodec.kind e.kind < 256^1 := by cases e.kind <;> decide
  refine ⟨loaded ?_,readWritten _ _ _ _ ?_ e.dataSpace.toNat_lt,readWritten _ _ _ _ ?_ fits⟩
  · intro i hi
    rw [ok _ (by omega)]
    simp only [entry,Nat.add_sub_cancel_left]
    repeat' first | rfl | omega | split
  · intro i hi
    rw [ok _ (by omega)]
    simp only [entry,Nat.add_sub_cancel_left]
    repeat' first | rfl | omega | split
  · intro i hi
    have : i = 0 := by omega
    subst i
    rw [ok _ (by decide)]
    rfl

theorem decodedEntry {x : Image} {e : Entry} (ok : same x (entry e) 88) :
    getEntry x = e := by
  obtain ⟨h,d,k⟩ := fields ok
  have route :
      (if read x 0 4 = 0 then none else some ((read x 36 4).toUInt32,hash x 4)) = e.route := by
    rw [routeTag ok]
    cases eq : e.route with
    | none => rfl
    | some pair =>
      obtain ⟨id,inc⟩ := pair
      obtain ⟨laneId,identity⟩ := lane ok eq
      simp [laneId,identity]
  have kind : (if read x 80 1 = 0 then SourceAdmission.Kind.executionCall
      else .protocolPurpose) = e.kind := by
    rw [k]
    cases e.kind <;> rfl
  rw [getEntry,route,kind,d,h]
  simp

theorem identity {x : Image} {s : Source} (ok : same x (source s) 40) :
    hash x 0 = s.network ∧ read64 x 32 = s.height.toNat := by
  refine ⟨loaded ?_,readWritten _ _ _ _ ?_ s.height.toNat_lt⟩
  · intro i hi
    rw [ok _ (by omega)]
    simp [source,hi]
  · intro i hi
    rw [ok _ (by omega)]
    simp [source,show ¬ 32+i < 32 by omega]

theorem decodedSource {x : Image} {s : Source} (ok : same x (source s) 40) :
    getSource x = s := by
  obtain ⟨network,height⟩ := identity ok
  simp [getSource,network,height]

theorem header {x : Image} {ptr : Nat} {t : Tape}
    (ok : same x (tape ptr t) 152) (base : ptr < 2^64) (len : t.effects.length < 2^64) :
    read64 x 8 = ptr ∧ read64 x 16 = t.effects.length ∧
    same (atByte x 24) (entry t.entry) 88 ∧ same (atByte x 112) (source t.source) 40 := by
  refine ⟨readWritten _ _ _ _ ?_ base,readWritten _ _ _ _ ?_ len,?_,?_⟩
  all_goals
    intro i hi
    try simp only [atByte]
    rw [ok _ (by omega)]
    simp only [tape,Nat.add_sub_cancel_left]
    repeat' first | rfl | omega | split

/-- Build the journal from the Vec at the selected pointer. The context
and array bounds come from byte loads, independently of manifest claims. -/
def digest (m : Memory) (p : Nat) : Option Hash :=
  let x := view m p
  let ctx := (getSource (atByte x 112),getEntry (atByte x 24))
  let j := EffectJournal.new (EffectContext.frame ctx)
  (DeployTapeLoop.scan m (read64 x 8) (read64 x 16) 0 j).map EffectJournal.digest

theorem computed {rs : List Region} {p ptr : Nat} {t : Tape} {m : Memory}
    (ok : DeployTapeStorage.Separate rs)
    (head : same (view (DeployTapeStorage.store rs m) p) (tape ptr t) 152)
    (effects : DeployTapeLoop.buffer ptr t.effects ∈ rs) :
    digest (DeployTapeStorage.store rs m) p = DeployArchiveRecord.hashTape t := by
  obtain ⟨_,_,fits,short⟩ := ok.2 _ effects
  simp only [DeployTapeLoop.buffer,DeployTapeStorage.array] at fits short
  by_cases nonempty : 0 < t.effects.length
  · obtain ⟨base,len,e,s⟩ := header head (by omega) (by omega)
    simp only [digest,base,len,decodedSource s,decodedEntry e,DeployTapeLoop.iterate ok m effects]
    rfl
  · have empty : t.effects = [] := List.eq_nil_of_length_eq_zero (by omega)
    have n : read64 (view (DeployTapeStorage.store rs m) p) 16 = 0 := by
      apply readWritten _ _ _ _ _ (by decide)
      intro i hi
      rw [head _ (by omega)]
      simp only [tape,empty,List.length_nil,Nat.add_sub_cancel_left]
      repeat' first | rfl | omega | split
    have entryEq : same (atByte (view (DeployTapeStorage.store rs m) p) 24) (entry t.entry) 88 := by
      intro i hi
      rw [atByte,head _ (by omega)]
      simp only [tape,Nat.add_sub_cancel_left]
      repeat' first | rfl | omega | split
    have src : same (atByte (view (DeployTapeStorage.store rs m) p) 112) (source t.source) 40 := by
      intro i hi
      rw [atByte,head _ (by omega)]
      simp only [tape,Nat.add_sub_cancel_left]
      repeat' first | rfl | omega | split
    simp only [digest,n,decodedEntry entryEq,decodedSource src,DeployTapeLoop.scan]
    unfold DeployArchiveRecord.hashTape DeployArchiveRecord.data EffectTape.digest
    simp only [empty]
    rfl

def result (m : Memory) (p : Nat) : Image :=
  match digest m p with
  | none => fun _ => none
  | some h => fun i => if i = 0 then some 255 else h.toList[i-1]?

theorem success {m : Memory} {p : Nat} {h : Hash} (ok : digest m p = some h) :
    read (result m p) 0 1 = 255 ∧ hash (result m p) 1 = h := by
  rw [result,ok]
  refine ⟨rfl,loaded ?_⟩
  intro i _
  simp

#print axioms shift
#print axioms shiftHash
#print axioms routeTag
#print axioms lane
#print axioms fields
#print axioms decodedEntry
#print axioms identity
#print axioms decodedSource
#print axioms header
#print axioms computed
#print axioms success
end Fastpq.Security.DeployTapeHeader
