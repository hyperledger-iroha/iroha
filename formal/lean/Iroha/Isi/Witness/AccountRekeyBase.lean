import Iroha.Isi.Witness.RegistryPermBase
import Iroha.Isi.Account.ControllerReplaceCatalog

/-! Base world of the witnesses that change an account's controller
(`Iroha.Isi.Account.Rekey.Whole.State`). `blank` has every table empty; `codec` makes the opaque
functions concrete; `base` adds what every controller change reads: an admission policy with one key
algorithm, an installed services profile without SoraFS authority, a governance source reservation
and the neutral permission tables of `RegistryPermBase`. -/

namespace Iroha.Isi.Witness.AccountRekey
open Iroha Iroha.Isi.Account Iroha.Isi.Account.Rekey

/-- All-empty values: `none`, `[]`, successful empty reads, zeros and constant functions. -/
macro "fill_empty" : tactic => `(tactic| repeat' first
  | exact none | exact [] | exact .ok none | exact .ok [] | exact .ok default | exact (0 : Nat)
  | exact "" | exact false | intro _ | constructor | exact default)

def alice : AccountId := ⟨1⟩
def bob : AccountId := ⟨2⟩
def carol : AccountId := ⟨3⟩

/-! ### Opaque functions -/

/-- Unary prefix code of a list of numbers. -/
def code : List Nat → Nat
  | [] => 0
  | a :: l => 2 ^ a * (2 * code l + 1)

theorem odd_power {a b m n : Nat} (h : 2 ^ a * (2 * m + 1) = 2 ^ b * (2 * n + 1)) : a = b ∧ m = n := by
  induction a generalizing b with
  | zero =>
    cases b with
    | zero => simp only [Nat.pow_zero, Nat.one_mul] at h; omega
    | succ b => rw [Nat.pow_succ, Nat.mul_assoc, Nat.mul_left_comm] at h; omega
  | succ a ih =>
    cases b with
    | zero => rw [Nat.pow_succ, Nat.mul_assoc, Nat.mul_left_comm] at h; omega
    | succ b =>
      rw [Nat.pow_succ, Nat.pow_succ, Nat.mul_assoc, Nat.mul_assoc, Nat.mul_left_comm,
        Nat.mul_left_comm (2 ^ b)] at h
      have := ih (Nat.eq_of_mul_eq_mul_left (by decide) h)
      omega

theorem code_inj : ∀ {l k : List Nat}, code l = code k → l = k
  | [], [], _ => rfl
  | [], b :: k, h => by
    have : 0 < 2 ^ b := Nat.two_pow_pos b
    simp only [code] at h
    have := Nat.mul_pos this (Nat.succ_pos (2 * code k))
    simp only [Nat.succ_eq_add_one] at this
    omega
  | a :: l, [], h => by
    have : 0 < 2 ^ a := Nat.two_pow_pos a
    simp only [code] at h
    have := Nat.mul_pos this (Nat.succ_pos (2 * code l))
    simp only [Nat.succ_eq_add_one] at this
    omega
  | a :: l, b :: k, h => by
    obtain ⟨e, r⟩ := odd_power h
    rw [e, code_inj r]

def chars (s : String) : List Nat := s.toList.map Char.toNat

theorem chars_inj {s t : String} (h : chars s = chars t) : s = t := by
  refine String.toList_inj.1 (List.map_inj_right (f := Char.toNat) ?_ |>.1 h)
  intro a b e
  exact Char.ext (UInt32.toNat_inj.1 e)

/-- Interning of a structured label: space, domain flag, length of the name, name and domain. -/
def label (l : Alias.Label) : Nat :=
  code (l.space.id :: (l.domain.map fun _ => 1).getD 0 :: (chars l.name).length ::
    (chars l.name ++ chars (l.domain.getD "")))

theorem label_inj (a b : Alias.Label) (h : label a = label b) : a = b := by
  obtain ⟨n, d, ⟨s⟩⟩ := a
  obtain ⟨m, e, ⟨t⟩⟩ := b
  have h := code_inj h
  simp only [List.cons.injEq] at h
  obtain ⟨rfl, hd, hl, happ⟩ := h
  obtain ⟨hn, hdom⟩ := List.append_inj happ hl
  cases chars_inj hn
  cases d <;> cases e <;> simp at hd
  · rfl
  · simp only [Option.getD_some] at hdom
    rw [chars_inj hdom]

/-- A single key `k` controls account `k`. The multisig policies of the witnesses have distinct
decimal codes, all of them at least 1000. -/
def account : Admission.Controller → AccountId
  | .single k => ⟨k⟩
  | .multisig q ms => ⟨ms.foldl (fun n m => 100 * n + 10 * m.1 + m.2.toNat) (10 + q.toNat)⟩

def single (a : AccountId) : Option Nat := if a.id < 1000 then some a.id else none

def roleName (home : Option Nat) (a : AccountId) : RoleId :=
  ⟨100 * a.id + (home.map Nat.succ).getD 0⟩

def membersCodec : Members.Codec :=
  { account := account, livePrefix := fun _ => "live", algorithm := fun _ => some 1,
    single := single, keyOrdering := some, role := roleName, rank := AccountId.id,
    recordEncodes := fun _ => true, membershipsEncode := fun _ => true }

/-- The only alias name of the witnesses is `alice@wonder.dsp`. -/
def leaseCodec : Leases.Codec :=
  ⟨fun s => if s = "alice@wonder.dsp" then some ("alice", some "wonder", "dsp") else none,
   fun a => some a.id, fun s => if s.suffix = Alias.acct then 77 else 88⟩

def proposalCodec : Iroha.Isi.Registry.Multisig.Codec :=
  ⟨fun a => a.id, fun i => toString i, fun _ _ _ => 77, fun _ => none, fun _ => some 99,
   fun _ => some [5], fun _ _ _ _ => some [6]⟩

def codec : Whole.Codec where
  pre := ⟨leaseCodec, roleName, label, label_inj⟩
  members := membersCodec
  retail := ⟨fun _ => true, fun _ => true, fun _ => true, fun _ => true, true⟩
  rewards := by fill_empty
  evidence := ⟨fun _ _ _ => none, fun _ => none, fun _ => none, fun _ => none, fun _ => none, 0,
    fun _ _ => 0, fun _ _ _ _ => some [1], fun _ _ _ _ _ => some [2]⟩
  fastpq := ⟨⟨fun a => a.id, fun _ _ => 0, fun _ => some 1, fun _ _ => some 1⟩, fun _ => some 1,
    fun _ => some 1, 0⟩
  filters := ⟨fun _ _ => false, fun _ _ _ => none⟩
  order := ⟨fun a b => a.id ≤ b.id, fun a b => a.2.id ≤ b.2.id, fun a b => a.2.1.id ≤ b.2.1.id,
    fun a b => a.account.id ≤ b.account.id⟩
  decoder := ⟨fun _ => none, fun _ => none⟩
  multisig := proposalCodec

/-! ### State -/

def blank : Whole.State := by fill_empty

/-- Every key uses algorithm 1, which the policy committed before the block admits. -/
def admission : Admission.State := {blank.admission with beforeBlock := some ⟨7, [1]⟩}

def reservation : Fastpq.Profile := ⟨⟨1, 1, 1, 1000, 1000, 1000⟩, 8⟩

def base : Whole.State :=
  {blank with
    admission := admission
    parliament := {blank.parliament with economic := EconomicRetention.vacant}
    sorafs := ⟨some [], 0, ⟨0⟩⟩
    fastpq := ⟨reservation, reservation, []⟩
    roles := Iroha.Isi.Witness.Registry.permState
    dir := {blank.dir with slotLength := 1}
    signers := {blank.signers with beforePolicy := some [1], accountClass := fun _ => .singleKey (some 1)}}

/-- Alice, bob and any account in `more` exist; alice holds 50 units of definition 10. -/
def ledgerOf (more : List AccountId) (holder : AccountId) : Ledger where
  spec d := if d = ⟨10⟩ then some ⟨some 0⟩ else none
  bal k := if k = ⟨holder, ⟨10⟩, .global⟩ then some 50 else none
  supply d := if d = ⟨10⟩ then 50 else 0
  account a := [alice, bob].contains a || more.contains a

def key (a : AccountId) : AssetKey := ⟨a, ⟨10⟩, .global⟩

def noAuthz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩

/-! ### A registered multisig account

Its identity is derived from its specification; it holds the 50 units, a native record with matching
metadata copies, a posting for each signatory, and the multisig and signatory roles. -/

def specOf (signers : List AccountId) (quorum : UInt16) : Native.Spec :=
  ⟨signers.map fun a => (a, 1), quorum, 3600⟩

def idOf (s : Native.Spec) : AccountId :=
  account (.multisig s.quorum (s.signatories.map fun m => (m.1.id, m.2.toUInt16)))

def signersOf (s : Native.Spec) : List AccountId := s.signatories.map Prod.fst

def msAuthz (s : Native.Spec) : Authz where
  direct _ := []
  roles a :=
    if (signersOf s).contains a then [roleName none (idOf s), roleName none a]
    else if a = idOf s then roleName none (idOf s) :: (signersOf s).map (roleName none) else []
  rolePerms r :=
    if r = roleName none (idOf s) || (signersOf s).any (fun a => r = roleName none a) then some []
    else none

def msState (s : Native.Spec) : Whole.State :=
  {base with
    assetKeys := [key (idOf s)]
    data := fun a => if a = idOf s then some ⟨[("k", "v")], []⟩ else none
    native := ⟨fun a => if a = idOf s then some (some ⟨idOf s, none, s⟩) else none,
      fun a => if a = idOf s then some (some s) else none,
      fun a => if a = idOf s then some (some none) else none⟩
    memberships := fun a => if (signersOf s).contains a then some (some [idOf s]) else none
    dir := {base.dir with accounts := (ledgerOf [idOf s] (idOf s)).account}}

end Iroha.Isi.Witness.AccountRekey
