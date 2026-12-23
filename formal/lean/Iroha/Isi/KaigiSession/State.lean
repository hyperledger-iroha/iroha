import Iroha.Isi.KaigiSession.Types

/-! Tables of typed Kaigi calls, the lineage reads of their handlers, and the only two ways in which a
handler writes: `edit` for membership and header changes, `storeRoom` for a header with its rows.

The four Rust tables are keyed by call and account or page. Here each is a function of the call whose
value holds that call's rows in key order. A handler reads and writes the rows of one call only, so it
works on a `Room`, the four parts of that call. A roster page without a row is an empty page: the
handlers remove a page row when its last seat goes and read a missing row as an empty page. -/

namespace Iroha.Isi.KaigiSession
open Iroha.Isi.Kaigi (CallId Hop Manifest Artifacts AuthContext Action ProofBytes Lineage active
  sharesFresh need need_eq)

variable {A : Type}

/-! ## The asset kernel below the usage capability -/

/-- `KaigiUsagePurpose`. -/
inductive Purpose where
  | fund | claim | refund
  deriving DecidableEq, Repr

/-- `PreparedNumericAssetMovementBatch` for one leg. The tables of the asset family are one opaque
value whose admission and successor functions are arbitrary. The movement itself stays explicit. -/
structure Kernel (A : Type) where
  /-- Lazy maintenance charges collected from the touched balances, and the resulting tables. -/
  settle : A → Ledger → Move → List Move × A
  /-- Transfer controls, holding limits, UID, usage, privacy and reserve policies. -/
  admit : Purpose → A → Ledger → Move → Bool
  /-- Successor of the asset tables after the movement. -/
  apply : Purpose → A → Move → A

/-- `KaigiUsageVoucherV1`. -/
structure Voucher where
  network : Nat
  inst : Nat
  payer : AccountId
  serial : Nat
  cumulative : Nat
  signature : Nat
  deriving DecidableEq, Repr

/-- Block context and fixed functions. -/
structure Ctx (A : Type) where
  /-- Network, height, block time and proof checks, shared with the baseline handlers. -/
  base : Kaigi.Ctx
  /-- `kaigi_instance_v1` on this network. -/
  instanceOf : CallId → AccountId → Nat → Nat
  /-- Bytes of the application's title, description and metadata. -/
  profileOf : Nat → Nat
  /-- `Hash::new` of a relay's HPKE key. -/
  keyHash : Nat → Nat
  /-- `kaigi_usage_custody_account_id` of this network. -/
  custody : AccountId
  /-- `kaigi_voucher_key_v1` accepts the key. -/
  voucherKeyOk : Nat → Bool
  /-- `KaigiUsageVoucherV1::verify` under a key. -/
  voucherOk : Nat → Voucher → Bool
  kernel : Kernel A

def Ctx.now (ctx : Ctx A) : Nat := ctx.base.now

/-! ## Tables -/

structure State (A : Type) where
  /-- Domains, relays, lineage, verifiers and the calls that metadata still holds. -/
  base : Kaigi.State
  /-- The root selects the complete addition. -/
  selected : Bool
  /-- `kaigi_calls`. -/
  calls : CallId → Option Call
  /-- `kaigi_roster_pages`. -/
  roster : CallId → Nat → Rows Presence
  /-- `kaigi_seats`. -/
  seats : CallId → Rows Seat
  /-- `kaigi_deposits`. -/
  deposits : CallId → Rows Deposit
  /-- Entries of kind `KAIGI_DEPENDENCY_TYPED_CALL` in `kaigi_account_dependencies`. -/
  deps : AccountId → CallId → Bool
  /-- `KaigiRekeyHistory::TooLong` or `Ambiguous`: the well-formed history of the account is longer than
  one request reads, or gives one ID two successors. `base.lineage.graphOk` is then false. -/
  unfollowable : AccountId → Bool
  /-- `balance_scope_policy() == Global`. -/
  globalScoped : AssetDefId → Bool
  /-- Tables of the asset family. -/
  asset : A

/-- One call with its rows. -/
structure Room where
  call : Call
  pages : Nat → Rows Presence
  seats : Rows Seat
  deposits : Rows Deposit

def State.room (f : State A) (c : Call) : Room := ⟨c, f.roster c.id, f.seats c.id, f.deposits c.id⟩

def State.save (f : State A) (r : Room) : State A :=
  { f with
    calls := put f.calls r.call.id (some r.call)
    roster := put f.roster r.call.id r.pages
    seats := put f.seats r.call.id r.seats
    deposits := put f.deposits r.call.id r.deposits }

/-- `rows::depends_on`. -/
def Room.needs (r : Room) (a : AccountId) : Bool :=
  (a == r.call.host && (!r.call.ended || decide (0 < r.call.openDeposits))) ||
  (!r.call.ended && (Rows.get r.seats a).any (·.page.isSome)) ||
  (Rows.get r.deposits a).isSome ||
  r.call.route.any fun m => m.hops.any (·.relay == a)

/-- `rows::sync_dependency` for every listed account. -/
def State.sync (f : State A) (r : Room) (xs : List AccountId) : State A :=
  { f with deps := fun a i => if i = r.call.id ∧ a ∈ xs then r.needs a else f.deps a i }

/-- `KaigiCallV1::check`. -/
def storable (ctx : Ctx A) (c : Call) : Bool :=
  c.inst == ctx.instanceOf c.id c.host c.createdAt && c.check

/-- `store_call` with the rows and index entries of the same instruction. -/
def storeRoom (ctx : Ctx A) (r : Room) (touched : List AccountId) : Prog (State A) Unit := do
  let w ← view
  require (storable ctx r.call) .policy
  setFam ((w.fam.save r).sync r touched)

theorem storeRoom_ok {ctx : Ctx A} {r : Room} {xs : List AccountId} {w w' : World (State A)} {u : Unit} :
    (storeRoom ctx r xs).run w = .ok (u, w') ↔
      storable ctx r.call = true ∧ w' = { w with fam := (w.fam.save r).sync r xs } := by
  isi_ok [storeRoom]

theorem storeRoom_within {c : Effects} (hc : c.fam = true) (ctx : Ctx A) (r : Room)
    (xs : List AccountId) : (storeRoom ctx r xs).Within c :=
  .bind .view fun _ => .bind (.require _ _) fun _ => .setFam hc _

attribute [irreducible] storeRoom

/-- `require_selected` and `load_call`. -/
def load (id : CallId) : Prog (State A) Room := do
  let w ← view
  require w.fam.selected .policy
  let c ← expect (w.fam.calls id) .notFound
  pure (w.fam.room c)

/-- The addition is selected and `id` names a typed call. -/
def Loaded (w : World (State A)) (id : CallId) (c : Call) : Prop :=
  w.fam.selected = true ∧ w.fam.calls id = some c

theorem load_ok {id : CallId} {w w' : World (State A)} {r : Room} :
    (load id).run w = .ok (r, w') ↔ ∃ c, Loaded w id c ∧ r = w.fam.room c ∧ w' = w := by
  isi_ok [load, Loaded]

theorem load_within {c : Effects} (id : CallId) : (load (A := A) id).Within c :=
  .bind .view fun _ => .bind (.require _ _) fun _ => .bind (.expect _ _) fun _ => .pure _

attribute [irreducible] load

/-! ## Membership edits -/

/-- What an accepted instruction writes. -/
structure Edit where
  /-- The call's new header and rows, or no write. -/
  room : Option Room := none
  /-- Accounts whose index entry is brought in line. -/
  touched : List AccountId := []
  /-- Proof charges and relay feedback. -/
  base : Kaigi.State → Kaigi.State := id

abbrev Body (A : Type) := World (State A) → Room → Option Edit

def Edit.effect (e : Edit) (f : State A) : State A :=
  let g := { f with base := e.base f.base }
  match e.room with
  | none => g
  | some r => (g.save r).sync r e.touched

def edit (ctx : Ctx A) (id : CallId) (body : Body A) : Prog (State A) Unit := do
  let r ← load id
  let w ← view
  let e ← expect (body w r) .policy
  require (e.room.all fun r => storable ctx r.call) .policy
  modifyFam e.effect

/-- Complete result of an accepted edit. -/
structure Edited (ctx : Ctx A) (id : CallId) (body : Body A) (w w' : World (State A)) (c : Call)
    (e : Edit) : Prop where
  loaded : Loaded w id c
  action : body w (w.fam.room c) = some e
  stored : ∀ r, e.room = some r → storable ctx r.call = true
  result : w' = { w with fam := e.effect w.fam }

theorem edit_ok {ctx : Ctx A} {id : CallId} {body : Body A} {w w' : World (State A)} {u : Unit} :
    (edit ctx id body).run w = .ok (u, w') ↔ ∃ c e, Edited ctx id body w w' c e := by
  unfold edit
  constructor
  · intro r0
    obtain ⟨r, m, a0, r1⟩ := bind_ok_iff.1 r0
    obtain ⟨c, h1, rfl, rfl⟩ := load_ok.1 a0
    obtain ⟨_, _, a1, r2⟩ := bind_ok_iff.1 r1
    obtain ⟨rfl, rfl⟩ := view_ok_iff.1 a1
    obtain ⟨e, _, a2, r3⟩ := bind_ok_iff.1 r2
    obtain ⟨h2, rfl⟩ := expect_ok_iff.1 a2
    obtain ⟨_, _, a3, r4⟩ := bind_ok_iff.1 r3
    obtain ⟨h3, rfl⟩ := require_ok_iff.1 a3
    exact ⟨c, e, h1, h2, by simpa [Option.all_eq_true] using h3, modifyFam_ok_iff.1 r4⟩
  · rintro ⟨c, e, h1, h2, h3, rfl⟩
    exact bind_ok_iff.2 ⟨_, w, load_ok.2 ⟨c, h1, rfl, rfl⟩, bind_ok_iff.2 ⟨w, w,
      view_ok_iff.2 ⟨rfl, rfl⟩, bind_ok_iff.2 ⟨e, w, expect_ok_iff.2 ⟨h2, rfl⟩, bind_ok_iff.2 ⟨(), w,
        require_ok_iff.2 ⟨by simpa [Option.all_eq_true] using h3, rfl⟩, modifyFam_ok_iff.2 rfl⟩⟩⟩⟩

theorem edit_within (ctx : Ctx A) (id : CallId) (body : Body A) :
    (edit ctx id body).Within Effects.tables :=
  .bind (load_within id) fun _ => .bind .view fun _ => .bind (.expect _ _) fun _ =>
    .bind (.require _ _) fun _ => .modifyFam rfl _

attribute [irreducible] edit

/-! ## Lineage -/

/-- `persisted_kaigi_rekey_component`: the search starts with the account itself. -/
def component (g : Lineage) (a : AccountId) : List AccountId := a :: g.component a

/-- `registered_kaigi_successor`: the end of the forward chain, if it is registered. Whether an earlier
ID is registered does not matter. -/
def successor (g : Lineage) (l : Ledger) (a : AccountId) : Option AccountId :=
  if l.account (g.terminal a) = true then some (g.terminal a) else none

/-- `current_lineage`: every ID of an account that is named by its current ID. -/
def currentLineage (g : Lineage) (l : Ledger) (a : AccountId) : Option (List AccountId) :=
  if g.graphOk [a] = true ∧ successor g l a = some a then some (component g a) else none

/-- `current_account`. An account whose history cannot be followed is taken to be current as long as it
is registered (`NoReturn`). -/
def currentAccount (f : State A) (l : Ledger) (a : AccountId) : Option AccountId :=
  if f.base.lineage.graphOk [a] = true then successor f.base.lineage l a
  else if f.unfollowable a = true ∧ l.account a = true then some a else none

theorem currentLineage_eq {g : Lineage} {l : Ledger} {a : AccountId} {xs : List AccountId} :
    currentLineage g l a = some xs ↔
      (g.graphOk [a] = true ∧ successor g l a = some a) ∧ xs = component g a := by
  unfold currentLineage
  split
  · rename_i h; exact ⟨fun e => ⟨h, (Option.some.inj e).symm⟩, fun e => by rw [e.2]⟩
  · rename_i h; exact ⟨fun e => (nomatch e), fun e => absurd e.1 h⟩

theorem mem_component (g : Lineage) (a : AccountId) : (component g a).contains a = true := by
  simp [component]

/-- `require_host`. -/
def isHost (w : World (State A)) (who host : AccountId) : Bool :=
  (currentLineage w.fam.base.lineage w.ledger who).any (·.contains host)

/-! ## Rows of one lineage -/

/-- The order in which `seats_in_lineage` lets rows decide. -/
def Seat.rank (s : Seat) : Nat :=
  if s.page.isSome then 0 else
    match s.admission with
    | .banned => 1
    | .invited => 2
    | .undecided => 3

def rankInsert (x : AccountId × Seat) : Rows Seat → Rows Seat
  | [] => [x]
  | y :: ys => if x.2.rank ≤ y.2.rank then x :: y :: ys else y :: rankInsert x ys

/-- `rows::seats_in_lineage`: a stable sort, refused when two rows are live. -/
def seatsInLineage (seats : Rows Seat) (lin : List AccountId) : Option (Rows Seat) :=
  let mine := seats.filter fun x => lin.contains x.1
  if Rows.sum Seat.present mine ≤ 1 then some (mine.foldr rankInsert []) else none

theorem rankInsert_perm (x : AccountId × Seat) (ys : Rows Seat) : (rankInsert x ys).Perm (x :: ys) := by
  induction ys with
  | nil => exact .refl _
  | cons y ys ih =>
    unfold rankInsert
    split
    · exact .refl _
    · exact (ih.cons y).trans (.swap x y ys)

theorem rankSort_perm (xs : Rows Seat) : (xs.foldr rankInsert []).Perm xs := by
  induction xs with
  | nil => exact .refl _
  | cons x xs ih => exact (rankInsert_perm x _).trans (ih.cons x)

theorem rankInsert_sorted {x : AccountId × Seat} {ys : Rows Seat}
    (h : ys.Pairwise fun a b => a.2.rank ≤ b.2.rank) :
    (rankInsert x ys).Pairwise fun a b => a.2.rank ≤ b.2.rank := by
  induction ys with
  | nil => simp [rankInsert]
  | cons y ys ih =>
    obtain ⟨hy, ht⟩ := List.pairwise_cons.1 h
    unfold rankInsert
    split
    · rename_i hxy
      refine List.pairwise_cons.2 ⟨fun z hz => ?_, h⟩
      rcases List.mem_cons.1 hz with rfl | hz
      · exact hxy
      · exact Nat.le_trans hxy (hy z hz)
    · rename_i hxy
      refine List.pairwise_cons.2 ⟨fun z hz => ?_, ih ht⟩
      rcases List.mem_cons.1 ((rankInsert_perm x ys).mem_iff.1 hz) with rfl | hz
      · omega
      · exact hy z hz

theorem rankSort_sorted (xs : Rows Seat) :
    (xs.foldr rankInsert []).Pairwise fun a b => a.2.rank ≤ b.2.rank := by
  induction xs with
  | nil => exact .nil
  | cons x xs ih => exact rankInsert_sorted ih

/-- What the handlers know about the rows of one lineage. -/
structure Ranked (seats : Rows Seat) (lin : List AccountId) (xs : Rows Seat) : Prop where
  mem : ∀ a s, (a, s) ∈ xs ↔ Rows.get seats a = some s ∧ lin.contains a = true
  distinct : (xs.map (·.1)).Nodup
  order : xs.Pairwise fun a b => a.2.rank ≤ b.2.rank

theorem seatsInLineage_ranked {seats : Rows Seat} (hs : Rows.Sorted seats) {lin : List AccountId}
    {xs : Rows Seat} (h : seatsInLineage seats lin = some xs) : Ranked seats lin xs := by
  unfold seatsInLineage at h
  dsimp only at h
  split at h
  · cases h
    have hp := rankSort_perm (seats.filter fun x => lin.contains x.1)
    refine ⟨fun a s => ?_, ?_, rankSort_sorted _⟩
    · rw [hp.mem_iff, List.mem_filter]
      exact ⟨fun ⟨h, k⟩ => ⟨Rows.get_of_mem hs h, k⟩, fun ⟨h, k⟩ => ⟨Rows.get_mem h, k⟩⟩
    · rw [(hp.map _).nodup_iff]
      have : (seats.map (·.1)).Nodup := by
        rw [List.Nodup, List.pairwise_map]
        exact hs.imp fun h e => by rw [e] at h; exact Nat.lt_irrefl _ h
      exact this.sublist (List.filter_sublist.map _)
  · cases h

/-- The first row decides. If it is not live, no row of the lineage is. -/
theorem Ranked.head {seats : Rows Seat} {lin : List AccountId} {x : AccountId × Seat} {xs : Rows Seat}
    (h : Ranked seats lin (x :: xs)) : ∀ y ∈ x :: xs, x.2.rank ≤ y.2.rank := by
  intro y hy
  rcases List.mem_cons.1 hy with rfl | hy
  · exact Nat.le_refl _
  · exact (List.pairwise_cons.1 h.order).1 y hy

theorem Ranked.empty {seats : Rows Seat} {lin : List AccountId} (h : Ranked seats lin [])
    {a : AccountId} (ha : lin.contains a = true) : Rows.get seats a = none := by
  cases hg : Rows.get seats a with
  | none => rfl
  | some s => exact absurd ((h.mem a s).2 ⟨hg, ha⟩) List.not_mem_nil

theorem Seat.rank_zero {s : Seat} : s.rank = 0 ↔ s.page.isSome = true := by
  unfold rank
  split
  · simp_all
  · cases s.admission <;> simp_all

/-- `live_row`: the live row of a lineage, if it has one. -/
def liveRow (xs : Rows Seat) : Option (AccountId × Seat) := xs.head?.filter (·.2.page.isSome)

theorem liveRow_none {seats : Rows Seat} {lin : List AccountId} {xs : Rows Seat}
    (h : Ranked seats lin xs) (hl : liveRow xs = none) :
    ∀ a s, Rows.get seats a = some s → lin.contains a = true → s.page = none := by
  intro a s hg ha
  have hm := (h.mem a s).2 ⟨hg, ha⟩
  cases xs with
  | nil => cases hm
  | cons x xs =>
    have := h.head _ hm
    simp only [liveRow, List.head?_cons, Option.filter_eq_none_iff, Option.some.injEq, forall_eq'] at hl
    cases hp : s.page with
    | none => rfl
    | some p =>
      have hz : s.rank = 0 := Seat.rank_zero.2 (by simp [hp])
      have hx : x.2.rank = 0 := by simpa [hz] using this
      exact absurd (Seat.rank_zero.1 hx) hl

theorem liveRow_some {seats : Rows Seat} {lin : List AccountId} {xs : Rows Seat}
    (h : Ranked seats lin xs) {a : AccountId} {s : Seat} (hl : liveRow xs = some (a, s)) :
    Rows.get seats a = some s ∧ lin.contains a = true ∧ ∃ p, s.page = some p := by
  simp only [liveRow, Option.filter_eq_some_iff] at hl
  obtain ⟨hh, hp⟩ := hl
  have := (h.mem a s).1 (List.mem_of_mem_head? hh)
  exact ⟨this.1, this.2, Option.isSome_iff_exists.1 hp⟩

end Iroha.Isi.KaigiSession
