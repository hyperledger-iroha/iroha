import Sumeragi.CertifiedApply

/-! Configuration checks at BlockApplied. The exact write set is derived from
the supplied window, epoch fields and native height-validation outcomes.
The two computed indices are used only after proving both fit in UInt64. -/
namespace Sumeragi.AppliedWindow
open AppliedNotice CertifiedApply

def nextHeight (h : UInt64) := UInt64.ofNat (h.toNat + 1)
def laterHeight (h : UInt64) := UInt64.ofNat (h.toNat + 2)

def writes (h : UInt64) : Update → List (UInt64 × Slot)
  | .continuation slot => [(laterHeight h,slot)]
  | .boundary n l => [(nextHeight h,.ready n),(laterHeight h,.ready l)]

def Covers (e : Epoch) (i : UInt64) : Prop :=
  e.first ≤ i ∧ i ≤ e.last ∧ e.first < e.last

def Same (a b : Config) : Prop := a.epoch = b.epoch ∧ a.committee = b.committee

def Successor (a b : Config) : Prop :=
  b.epoch.id.number.toNat + 1 = a.epoch.id.number.toNat ∧
  b.epoch.last.toNat + 1 = a.epoch.first.toNat ∧
  a.epoch.first < a.epoch.last ∧ a.epoch.id.context ≠ b.epoch.id.context ∧
  a.epoch.layout = b.epoch.layout ∧
  (a.epoch.generation ≠ b.epoch.generation ∨ a.committee = b.committee)

/-- A ready configuration may replace a pending slot owned by this height.
Every other occupied slot must be unchanged, including its lagged parameters. -/
def Compatible (h : UInt64) (old : Option Slot) (fresh : Slot) : Prop :=
  match old, fresh with
  | none, _ => True
  | some (.pending boundary _), .ready _ => boundary = h
  | some prior, slot => prior = slot

def Schedule (valid : Config → Bool) (slots : Window) (h : UInt64) (current : Config) : Update → Prop
  | .continuation (.ready c) =>
    h ≠ current.epoch.last ∧ Covers current.epoch (laterHeight h) ∧ Same c current ∧
    valid c = true ∧ Compatible h (slots (laterHeight h)) (.ready c)
  | .continuation (.pending boundary predecessor) =>
    h ≠ current.epoch.last ∧ current.epoch.last.toNat + 1 = (laterHeight h).toNat ∧
    boundary = current.epoch.last ∧ predecessor = current.epoch.id ∧
    Compatible h (slots (laterHeight h)) (.pending boundary predecessor)
  | .boundary n l =>
    h = current.epoch.last ∧ Successor n current ∧ Covers n.epoch (nextHeight h) ∧
    Same l n ∧ Covers l.epoch (laterHeight h) ∧
    slots (nextHeight h) = some (.pending h current.epoch.id) ∧
    valid n = true ∧ valid l = true ∧ Compatible h (slots (laterHeight h)) (.ready l)

def Plan (valid : Config → Bool) (slots : Window) (h : UInt64) (epoch : EpochId) (out : Update) : Prop :=
  h.toNat + 2 < 2^64 ∧ ∃ current, slots h = some (.ready current) ∧ epoch = current.epoch.id ∧
    Covers current.epoch h ∧ Schedule valid slots h current out

theorem ahead_iff (h i : UInt64) (offset : Nat) :
    ahead h offset = some i ↔ h.toNat + offset = i.toNat := by
  unfold ahead
  split
  · rename_i fits
    rw [Option.some.injEq,← UInt64.toNat_inj,UInt64.toNat_ofNat',Nat.mod_eq_of_lt fits]
  · rename_i tooHigh
    have bound := i.toNat_lt
    constructor
    · intro impossible; cases impossible
    · omega

theorem indices {h : UInt64} (fits : h.toNat + 2 < 2^64) :
    (nextHeight h).toNat = h.toNat + 1 ∧ (laterHeight h).toNat = h.toNat + 2 := by
  simp only [nextHeight,laterHeight,UInt64.toNat_ofNat']
  exact ⟨Nat.mod_eq_of_lt (by omega),Nat.mod_eq_of_lt fits⟩

private theorem follows_iff (a b : Config) : a.follows b = true ↔ Successor a b := by
  simp [Config.follows,Epoch.contains,Successor,ahead_iff,and_assoc]
  intro _ _ lt _ _ _
  exact UInt64.le_iff_toNat_le.mpr (Nat.le_of_lt (UInt64.lt_iff_toNat_lt.mp lt))

private theorem compatible_iff (valid : Config → Bool) (slots : Window) (h i : UInt64) (slot : Slot) :
    admissible valid slots h (i,slot) = true ↔
      (match slot with | .ready c => valid c = true | .pending .. => True) ∧
      Compatible h (slots i) slot := by
  cases old : slots i with
  | none => cases slot <;> simp [Compatible,admissible,old]
  | some prior => cases prior <;> cases slot <;> simp [Compatible,admissible,old]

private theorem guard_filter {α : Type} (p : Prop) [Decidable p]
    (f : Unit → Option α) (ok : α → Bool) (x : α) :
    ((guard p : Option Unit).bind f).filter ok = some x ↔ p ∧ (f ()).filter ok = some x := by
  by_cases h : p
  · simp [guard,h]
  · simp [guard,h,show (failure : Option Unit) = none from rfl]

private theorem pure_filter {α : Type} (ok : α → Bool) (x y : α) :
    (some y).filter ok = some x ↔ ok y = true ∧ x = y := by
  rw [Option.filter_some]
  split
  · rename_i yes
    simp [yes,eq_comm]
  · rename_i no
    simp [no]

private theorem schedule_iff (valid : Config → Bool) (slots : Window) (h : UInt64)
    (current : Config) (out : Update) (xs : List (UInt64 × Slot)) :
    ((planned current slots h (nextHeight h) (laterHeight h) out).filter
      (fun ys => ys.all (admissible valid slots h))) = some xs ↔
    Schedule valid slots h current out ∧ xs = writes h out := by
  have bridge (slot : Slot) := compatible_iff valid slots h (laterHeight h) slot
  cases out with
  | continuation slot =>
    cases slot <;>
      simp only [planned,Option.bind_eq_bind,Option.pure_def,guard_filter,pure_filter,
        List.all_cons,List.all_nil,Bool.and_true,Bool.and_eq_true,bridge] <;>
      simp [Schedule,writes,Same,Config.authority,Covers,Epoch.contains,ahead_iff,and_assoc]
  | boundary n l =>
    simp only [planned,Option.bind_eq_bind,Option.pure_def,guard_filter,pure_filter,
      List.all_cons,List.all_nil,Bool.and_true,Bool.and_eq_true,compatible_iff]
    by_cases supplied : slots (nextHeight h) = some (.pending h current.epoch.id)
    · simp [Schedule,writes,Same,Config.authority,Covers,Epoch.contains,follows_iff,supplied,and_assoc,
        Compatible]
    · simp [Schedule,writes,supplied]

theorem updates_iff {valid slots h epoch out xs} :
    updates valid slots h h epoch out = some xs ↔ Plan valid slots h epoch out ∧ xs = writes h out := by
  by_cases fits : h.toNat + 2 < 2^64
  · obtain ⟨n,l⟩ := indices fits
    have one := (ahead_iff h _ 1).mpr n.symm
    have two := (ahead_iff h _ 2).mpr l.symm
    cases current : slots h with
    | none => simp [updates,proposed,current,Plan]
    | some slot =>
      cases slot with
      | pending => simp [updates,proposed,current,Plan]
      | ready c =>
        simp only [updates,proposed,current,Option.bind_eq_bind,guard_filter,one,two,Option.bind_some,
          schedule_iff]
        simp [Plan,fits,current,Covers,Epoch.contains,and_assoc]
  · have two : ahead h 2 = none := by simp [ahead,fits]
    simp [updates,proposed,Plan,fits,two]
    split <;> simp <;> split <;> simp

theorem Plan.allowed {valid slots h epoch out} (p : Plan valid slots h epoch out) :
    updates valid slots h h epoch out = some (writes h out) := updates_iff.mpr ⟨p,rfl⟩

def nextSlot (slots : Window) (h : UInt64) : Update → Option Slot
  | .continuation _ => slots (nextHeight h)
  | .boundary n _ => some (.ready n)

def laterSlot : Update → Slot
  | .continuation slot => slot
  | .boundary _ l => .ready l

/-- Exact lookup, including pruning at the tip's predecessor. An ordinary
continuation leaves the next entry unchanged. A boundary installs both. -/
theorem lookup (tip : UInt64) (slots : Window) (h : UInt64) (out : Update) (i : UInt64) :
    install tip slots (writes h out) i =
      if tip.toNat - 1 ≤ i.toNat then
        if i = laterHeight h then some (laterSlot out)
        else if i = nextHeight h then nextSlot slots h out
        else slots i
      else none := by
  cases out <;> simp [install,writes,nextSlot,laterSlot] <;> grind

variable {valid : Config → Bool} {slots : Window} {h tip : UInt64} {epoch : EpochId} {out : Update}

theorem Plan.next (p : Plan valid slots h epoch out) (live : tip.toNat ≤ h.toNat + 1) :
    install tip slots (writes h out) (nextHeight h) = nextSlot slots h out := by
  obtain ⟨n,l⟩ := indices p.1
  have diff : nextHeight h ≠ laterHeight h := fun eq => by rw [eq] at n; omega
  rw [lookup,if_pos (by omega),if_neg diff,if_pos rfl]

theorem Plan.later (p : Plan valid slots h epoch out) (live : tip.toNat ≤ h.toNat + 1) :
    install tip slots (writes h out) (laterHeight h) = some (laterSlot out) := by
  have l := (indices p.1).2
  rw [lookup,if_pos (by omega),if_pos rfl]

theorem Plan.current (p : Plan valid slots h epoch out) (live : tip.toNat ≤ h.toNat + 1) :
    install tip slots (writes h out) h = slots h := by
  obtain ⟨n,l⟩ := indices p.1
  have hn : h ≠ nextHeight h := fun eq => by rw [← eq] at n; omega
  have hl : h ≠ laterHeight h := fun eq => by rw [← eq] at l; omega
  rw [lookup,if_pos (by omega),if_neg hl,if_neg hn]

/-- A ready configuration above the pruning floor is immutable, including
all lagged parameters. This also covers publication against a prefilled slot. -/
theorem Plan.preserveReady (p : Plan valid slots h epoch out) {i : UInt64} {cfg : Config}
    (above : tip.toNat - 1 ≤ i.toNat) (old : slots i = some (.ready cfg)) :
    install tip slots (writes h out) i = some (.ready cfg) := by
  have compatible : Compatible h (slots (laterHeight h)) (laterSlot out) := by
    obtain ⟨_,c,_,_,_,ok⟩ := p
    cases out with
    | continuation slot =>
      cases slot with
      | ready => exact ok.2.2.2.2
      | pending => exact ok.2.2.2.2
    | boundary => exact ok.2.2.2.2.2.2.2.2
  rw [lookup,if_pos above]
  split
  · rename_i hit
    rw [← hit,old] at compatible
    have same : Slot.ready cfg = laterSlot out := by
      cases slot : laterSlot out <;> simp_all [Compatible]
    exact congrArg some same.symm
  split
  · rename_i hit
    cases out with
    | continuation => simpa only [nextSlot,← hit] using old
    | boundary =>
      obtain ⟨_,c,_,_,_,ok⟩ := p
      have pending := ok.2.2.2.2.2.1
      rw [← hit,old] at pending
      cases pending
  exact old

/-- No variant can install a wrapped slot. Even the last representable
height rejects when either of the two required successors is unavailable. -/
theorem noWrap (overflow : 2^64 ≤ h.toNat + 2) :
    updates valid slots h h epoch out = none := by
  cases observed : updates valid slots h h epoch out with
  | none => rfl
  | some xs => exact False.elim ((Nat.not_lt.mpr overflow) (updates_iff.mp observed).1.1)

/-- Every successor epoch covers the first two heights after the boundary.
This follows from contiguous intervals of at least two heights. -/
theorem Successor.coversPair {a b : Config} (succ : Successor a b)
    (last : h = b.epoch.last) (fits : h.toNat + 2 < 2^64) :
    Covers a.epoch (nextHeight h) ∧ Covers a.epoch (laterHeight h) := by
  obtain ⟨n,l⟩ := indices fits
  obtain ⟨_,start,length,_⟩ := succ
  rw [← last] at start
  have lt := UInt64.lt_iff_toNat_lt.mp length
  simp only [Covers,UInt64.le_iff_toNat_le,length,and_true]
  omega

/-- The penultimate application reserves the very pending slot consumed by
the boundary application. No second observation of that slot is needed.
The original next-height configuration is already scheduled in the old
epoch and the later slot must accept the second new configuration. -/
theorem Plan.handoff {boundary : UInt64} {predecessor : EpochId} {old last n l : Config}
    (p : Plan valid slots h epoch (.continuation (.pending boundary predecessor)))
    (live : tip.toNat ≤ h.toNat + 1)
    (here : slots h = some (.ready old)) (there : slots (nextHeight h) = some (.ready last))
    (sameEpoch : last.epoch = old.epoch)
    (room : h.toNat + 3 < 2^64)
    (succ : Successor n last) (authority : Same l n)
    (validNext : valid n = true) (validLater : valid l = true)
    (compatible : Compatible (nextHeight h) (slots (laterHeight (nextHeight h))) (.ready l)) :
    Plan valid (install tip slots (writes h (.continuation (.pending boundary predecessor))))
      (nextHeight h) last.epoch.id (.boundary n l) := by
  obtain ⟨one,two⟩ := indices p.1
  have fits : (nextHeight h).toNat + 2 < 2^64 := by omega
  obtain ⟨two',three⟩ := indices fits
  have common : nextHeight (nextHeight h) = laterHeight h := UInt64.toNat_inj.mp (by omega)
  have original := p.next live
  have reserved := p.later live
  obtain ⟨_,c,slot,_,covers,_,edge,bound,pred,_⟩ := p
  have eq : c = old := by simpa [here] using slot.symm
  subst c
  have endHeight : nextHeight h = old.epoch.last := UInt64.toNat_inj.mp (by omega)
  have atEnd := endHeight.trans (congrArg Epoch.last sameEpoch.symm)
  have previous : Covers last.epoch (nextHeight h) := by
    rw [sameEpoch,endHeight]
    exact ⟨UInt64.le_iff_toNat_le.mpr (Nat.le_of_lt (UInt64.lt_iff_toNat_lt.mp covers.2.2)),
      UInt64.le_refl _,covers.2.2⟩
  obtain ⟨first,second⟩ := succ.coversPair atEnd fits
  refine ⟨fits,last,original.trans there,rfl,previous,atEnd,succ,first,authority,
    authority.1.symm ▸ second,?_,validNext,validLater,?_⟩
  · rw [common,reserved,bound,pred,endHeight,sameEpoch]
    rfl
  · have above : tip.toNat - 1 ≤ (laterHeight (nextHeight h)).toNat := by omega
    have diff : laterHeight (nextHeight h) ≠ laterHeight h := by
      intro eq
      rw [eq] at three
      omega
    have distinct : laterHeight (nextHeight h) ≠ nextHeight h := by
      intro eq
      rw [eq] at three
      omega
    rw [lookup,if_pos above,if_neg diff,if_neg distinct]
    exact compatible

variable {c : Committee} {history : History c} {d : VotePoolAgreement.Domain}
  {f : VoteAuthentication.Formation history d} {s : Site f}

def delivery (a : Available s) (configId : Nat) (decode : Nat → Option Update) (update : Update)
    (config : decode configId = some update) (headers : Headers)
    (headerHeight : headers.height a.body.headerId = a.body.height)
    (headerHash : headers.hash a.body.headerId = a.body.hash)
    (valid : Config → Bool) (live : State) (tip : LiveTip s.installed.tip live.tip)
    (next : a.body.height.toNat = live.applied.toNat + 1)
    (plan : Plan valid live.slots a.body.height (headers.epoch a.body.headerId) update) : Delivery a :=
  ⟨configId,decode,update,config,headers,headerHeight,headerHash,valid,live,tip,next,
    writes a.body.height update,plan.allowed⟩

/-- At height four the old epoch reserves the slot for height six. At five
the new committee takes that slot and the following height can change its
parameters. Refusal of the second configuration leaves both slots untouched. -/
private def old : Config := ⟨⟨⟨7,30⟩,4,2,2,5,90⟩,[0,1,2,3],1⟩
private def fresh : Config := ⟨⟨⟨8,40⟩,4,3,6,7,91⟩,[4,5,6,7],2⟩
private def initial : Window := fun i =>
  if i == 4 || i == 5 then some (.ready old) else none
private def reserve : Update := .continuation (.pending 5 old.epoch.id)
private def reserved := install 5 initial (writes 4 reserve)
private def rotate := Update.boundary fresh {fresh with params := 3}

private theorem reservePlan : Plan (fun _ => true) initial 4 old.epoch.id reserve :=
  ⟨by decide,old,rfl,rfl,by unfold Covers; decide,by
    simp [reserve,Schedule,Compatible,old,laterHeight,initial]⟩

example : updates (fun _ => true) reserved 5 5 old.epoch.id rotate = some (writes 5 rotate) := by
  have pending : Plan (fun _ => true) initial 4 old.epoch.id
      (.continuation (.pending 5 old.epoch.id)) := reservePlan
  have transition := pending.handoff (tip := 5) (old := old) (last := old)
    (n := fresh) (l := {fresh with params := 3}) (by decide) rfl rfl rfl (by decide)
    (by unfold Successor; decide) ⟨rfl,rfl⟩ rfl rfl (by exact True.intro)
  exact transition.allowed
example : install 5 reserved (writes 5 rotate) 6 = some (.ready fresh) := rfl
example : install 5 reserved (writes 5 rotate) 7 = some (.ready {fresh with params := 3}) := rfl
example : updates (·.params != 3) reserved 5 5 old.epoch.id rotate = none := rfl
example : updates (fun _ => true) reserved 5 5 old.epoch.id
    (.boundary {fresh with epoch.generation := 2} {fresh with epoch.generation := 2}) = none := rfl
example : updates (fun _ => true) initial 4 4 old.epoch.id
    (.continuation (.pending 5 fresh.epoch.id)) = none := rfl
example : updates (fun _ => true) initial 4 4 old.epoch.id
    (.continuation (.ready fresh)) = none := rfl

example : updates (fun _ => true) (fun _ => some (.ready old)) 3 3 old.epoch.id
    (.continuation (.ready old)) = some [(5,.ready old)] := rfl
example : updates (fun _ => true) (fun _ => some (.ready old)) 3 3 old.epoch.id
    (.continuation (.ready {old with params := 2})) = none := rfl
example : updates valid slots 18446744073709551614 18446744073709551614 epoch out = none := by
  apply noWrap
  decide +kernel

end Sumeragi.AppliedWindow
