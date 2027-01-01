import Sumeragi.WitnessBase

/-! Native worker inputs for the shared view-zero CommitQC: the joint worker
witness of `NativeApply.Controls`, restated for this certificate and the
committee's keys, and an invertible action identity. -/
namespace Sumeragi.WitnessSession

open WitnessBase NativeApply KuraAppend CertifiedStore

def kcfg : Config := ⟨9,epochNat,1,10,[0,1,2,3]⟩
def qc0 : VotePool.QC := WitnessBase.qc 0
def body : Body :=
  ⟨⟨⟨instanceNat,2,value.blockHash,kcfg⟩,⟨501,value.blockHash,instanceNat,epochNat,2⟩,[4],[1,8,9,10]⟩,
    601,some 1,some 1⟩
def job : CommitApply.Head := body.head qc0
def cert : Certificate := ⟨some 1,[2],[3],[4],[5]⟩
def live : ExecutorPrepare.Live :=
  ⟨body.header,body.availability,body.source,34,some 9,some 10,value.blockHash,value.result,[5],none,.executed⟩
def prep : ExecutorPrepare.Inputs :=
  { pool := 1, origin := false, authority := .ok (instanceNat,kcfg), admittedKeys := true, verifiedQC := true
    applied := (1,17), parentHash := 17, execute := ⟨.ok (some value.result),some live,false⟩
    verifiedWitness := true, encoding := ⟨.ok [2],.ok [3],.ok [4]⟩
    journalError := none, reserveError := none, certificateError := none
    attach := fun id c =>
      ⟨id,2,57,[1,6,7],some 1,true,some c,⟨true,true,true,true⟩,true,true,true,40,some (9,18),25,50,some [[8],[],[9,10]],false⟩ }
def store : Env :=
  { pool := 1, instanceId := instanceNat, rootScope := 0, tip := 1, config := fun _ => .ok (some kcfg)
    bitmapOk := fun _ q => q.signers == qc0.signers, verifyAggregate := fun _ q => q == qc0
    read := fun _ => .ok none, staging := none, store := fun _ => false
    canonicalHeader := fun h => if h == body.header then some [2] else none
    canonicalQC := fun q => if q == qc0 then some [3] else none
    canonicalAvailability := some, resultOf := fun bytes => if bytes == [5] then some value.result else none
    decodeResult := fun _ _ => .ok ⟨2,40,2,⟨9,18,25,50⟩⟩ }

/-- The first directory sync fails after rename; the resynchronized marker
is observed again (`NativeApply.Controls`). -/
def disk : Disk :=
  let marker : KuraDurability.Marker := ⟨1,2,some 57⟩
  let io : KuraDurability.MarkerIO :=
    ⟨true,⟨true,true,false,false,false⟩,true,true,some marker,some marker⟩
  ⟨List.length,100,fun _ => ⟨some ⟨[17]⟩,some ⟨[17]⟩,true,none,
    ⟨true,false,fun _ => true,io,true,true,true⟩⟩⟩

def session : Session :=
  ⟨fun _ => body,prep,⟨false,none,none⟩,live,cert,store,disk,
    ⟨1,none,true,.published,⟨some (2,57),false,none,none,none⟩⟩,7⟩

theorem ready : Ready session job := by
  have fresh : ExecutorPrepare.Fresh prep session.initial body qc0 live cert :=
    ⟨⟨⟨rfl,rfl⟩,rfl,rfl,rfl,rfl,rfl,rfl,Or.inr ⟨rfl,rfl,rfl,rfl,rfl⟩,
       rfl,rfl,rfl,rfl,rfl,rfl⟩,rfl,by decide,by decide,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl⟩
  have inputs : FrameInputs session job :=
    ⟨rfl,rfl,rfl,rfl,fun _ eq => congrArg some (Except.ok.inj eq),
      fun _ eq => congrArg some (Except.ok.inj eq),
      fun _ eq => congrArg some (Except.ok.inj eq),rfl,
      ⟨⟨2,40,2,⟨9,18,25,50⟩⟩,9,18,rfl,rfl,rfl,rfl,rfl,rfl⟩,⟨[[8],[],[9,10]],rfl,rfl⟩⟩
  exact ⟨rfl,fresh,rfl,rfl,rfl,inputs,rfl,rfl,rfl,⟨rfl,rfl,fun _ => rfl,rfl⟩⟩

def journal : JournalReady session.disk session.frame :=
  ⟨⟨[17]⟩,⟨[17]⟩,rfl,rfl,by decide,rfl,rfl,by decide,rfl,fun _ => rfl,
    fun _ => rfl,rfl,fun _ => ⟨rfl,rfl⟩,rfl,rfl⟩

theorem historical : StoreAuthority.Historical session.store (session.bodyOf 601) qc0 [0,1,2,3] :=
  ⟨rfl,rfl,rfl,by decide,by decide,by decide,rfl,rfl,rfl,rfl,rfl,rfl⟩

/-! An invertible identity for complete actions. -/

def pair : Nat → Nat → Nat
  | 0,b => 2*b
  | a+1,b => 2*pair a b + 1

def unpair (n : Nat) : Nat × Nat :=
  if n % 2 = 0 then (0,n/2)
  else let (a,b) := unpair (n/2); (a+1,b)
termination_by n
decreasing_by omega

theorem unpack (a b : Nat) : unpair (pair a b) = (a,b) := by
  induction a with
  | zero => rw [pair,unpair]; simp
  | succ a ih =>
    rw [pair,unpair]
    have half : (2*pair a b+1)/2 = pair a b := by omega
    simp [half,ih]

theorem pair_ge (a b : Nat) : b ≤ pair a b := by
  induction a with
  | zero => simp [pair]; omega
  | succ a ih => simp only [pair]; omega

def listCode : List Nat → Nat
  | [] => 0
  | x :: xs => pair x (listCode xs) + 1

theorem listCode_ge : ∀ xs : List Nat, xs.length ≤ listCode xs
  | [] => Nat.le_refl _
  | x :: xs => by
    have := listCode_ge xs
    have := pair_ge x (listCode xs)
    simp only [listCode, List.length_cons]
    omega

def listDecode : Nat → Nat → List Nat
  | 0, _ => []
  | _+1, 0 => []
  | fuel+1, n+1 => (unpair n).1 :: listDecode fuel (unpair n).2

theorem listDecode_code : ∀ (xs : List Nat) (fuel : Nat), xs.length ≤ fuel → listDecode fuel (listCode xs) = xs
  | [], fuel, _ => by cases fuel <;> rfl
  | x :: xs, fuel, bound => by
    cases fuel with
    | zero => simp at bound
    | succ fuel =>
      simp only [listCode, listDecode, unpack]
      rw [listDecode_code xs fuel (by simp at bound; omega)]

def decodeList (n : Nat) : List Nat := listDecode n n

theorem decodeList_code (xs : List Nat) : decodeList (listCode xs) = xs :=
  listDecode_code xs _ (listCode_ge xs)

def kindCode : VotePool.Kind → Nat | .prepare => 0 | .commit => 1
def kindOf : Nat → VotePool.Kind | 0 => .prepare | _ => .commit

open CommitInstall (Applied) in
def appliedCode (a : Applied) : Nat :=
  listCode [a.body.hash,a.body.headerId,a.body.bodyId,a.body.height.toNat,a.body.parent.blockHash,
    a.body.parent.result,kindCode a.qc.fields.kind,a.qc.fields.instanceId,a.qc.fields.epoch,
    a.qc.fields.height.toNat,a.qc.fields.view.toNat,a.qc.fields.value.blockHash,a.qc.fields.value.result,
    a.qc.signature,listCode a.qc.signers]

open CommitInstall (Applied) in
def appliedOf (n : Nat) : Option Applied :=
  match decodeList n with
  | [h,hd,bd,ht,pb,pr,k,i,e,qh,v,vb,vr,s,sg] =>
    some ⟨⟨h,hd,bd,UInt64.ofNat ht,⟨pb,pr⟩⟩,⟨⟨kindOf k,i,e,UInt64.ofNat qh,UInt64.ofNat v,⟨vb,vr⟩⟩,decodeList sg,s⟩⟩
  | _ => none

open CommitInstall (Applied) in
theorem appliedOf_code (a : Applied) : appliedOf (appliedCode a) = some a := by
  obtain ⟨⟨h,hd,bd,ht,⟨pb,pr⟩⟩,⟨⟨k,i,e,qh,v,⟨vb,vr⟩⟩,sg,s⟩⟩ := a
  cases k <;> simp [appliedOf,appliedCode,decodeList_code,kindCode,kindOf]

def objects : CertifiedApply.Actions :=
  ⟨appliedCode,appliedOf,appliedOf_code,fun _ => 64,fun _ => 32⟩

end Sumeragi.WitnessSession
