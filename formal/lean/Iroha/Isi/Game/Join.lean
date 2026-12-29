import Iroha.Isi.Game.OpenSession

/-! `JoinGameSessionV1` and `game_resources::{prepare_admission, apply_admission}`. The signed terms
must equal the retained session before any funding. -/

namespace Iroha.Isi.Game
variable {A : Type}

structure JoinArgs where
  id : Nat
  manifestHash : Nat
  asset : AssetDefId
  stake : Nat
  key : Key
  data : Bytes
  invitation : Option Sig
  clauses : List Clause
  deriving DecidableEq

def joiner (who : AccountId) (a : JoinArgs) : Participant := ⟨who, a.key, a.data, none⟩

/-- The custody records of the authorized equipment. -/
def joinRecords (ctx : Ctx A) (s : Session) (who : AccountId) (a : JoinArgs) : List NftRecord :=
  a.clauses.map fun c => reservation ctx s.id .gameResource who (c.nft, c.metadata)

def joinResources (ctx : Ctx A) (s : Session) (who : AccountId) (a : JoinArgs) : List Resource :=
  a.clauses.map fun c =>
    ⟨s.players.length, c.nft, c.metadata, c.role, who,
      ctx.crypto.nftCustody ctx.network s.id .gameResource c.nft, ctx.height, none⟩

/-- The session after admission, before it is sealed. -/
def joined (ctx : Ctx A) (s : Session) (who : AccountId) (a : JoinArgs) : Session :=
  { s with
    liability := s.liability + s.stake
    players := s.players ++ [joiner who a]
    resources := s.resources ++ joinResources ctx s who a }

def invitationOk (ctx : Ctx A) (s : Session) (who : AccountId) (a : JoinArgs) : Bool :=
  match s.manifest.access, a.invitation with
  | .anyone, none => true
  | .invite k, some g =>
    ctx.crypto.signed s.profile k g (ctx.crypto.invitationHash s.network s.id who a.key a.data)
  | _, _ => false

/-- The projection with every resource returned at the largest height. -/
def returnedProjection (s : Session) : Session :=
  { s with resources := s.resources.map fun r => { r with releasedAt := some u64Max } }

/-- The complete-replay path is confined to the exact Stock profile. The
    prospective roster is checked before custody receives the stake. -/
def stockEntry (ctx : Ctx A) (s : Session) (who : AccountId) (a : JoinArgs) : Bool :=
  s.network == ctx.network && s.profile == s.manifest.profile && a.clauses.isEmpty &&
  stockAssetOk ctx s.manifest s.asset s.stake && ctx.crypto.validManifest s.manifest &&
  s.manifestHash == ctx.crypto.manifestHash s.network s.manifest &&
  s.custody == ctx.crypto.custody s.network s.id s.asset && s.claims.isEmpty &&
  s.liability == s.stake * s.players.length &&
  ctx.crypto.admitted (joined ctx s who a) &&
  (joined ctx s who a).players.all (fun p => (ctx.crypto.requirements s.manifest p.data).isSome) &&
  ctx.policy.stock == .admitting

def joinFunding (ctx : Ctx A) (s : Session) (who : AccountId) (a : JoinArgs) : Bool :=
  if s.profile = ctx.crypto.stockProfile then stockEntry ctx s who a
  else (s.stake == 0 && a.clauses.isEmpty) || (ctx.crypto.compiled s.profile).any (·.qualified)

def joinGuards (ctx : Ctx A) (f : State A) (l : Ledger) (s : Session) (who : AccountId)
    (a : JoinArgs) : Guards :=
  [ (a.manifestHash == s.manifestHash && a.asset == s.asset && a.stake == s.stake, .unauthorized),
    (s.stake == 0 || f.globalScoped s.asset, .policy),
    ((ctx.crypto.compiled s.profile).isSome, .policy),
    (joinFunding ctx s who a, .policy),
    (s.phase == .lobby, .policy),
    (who != s.custody, .policy),
    (decide (ctx.height ≤ s.deadline.height), .policy),
    (decide (s.players.length < s.manifest.maxPlayers), .policy),
    (decide (a.data.length ≤ s.manifest.maxData), .policy),
    (a.key.suite == ctx.crypto.suite s.profile && ctx.crypto.authority s.profile who, .policy),
    (!s.players.any (fun p => p.account == who || p.key == a.key), .policy),
    (l.account who, .notFound),
    (invitationOk ctx s who a, .verification),
    ((ctx.crypto.requirements s.manifest a.data).any (clausesMatch ctx.crypto.sizes a.clauses),
      .policy) ] ++
  reserveGuards ctx l f.nft who s.id .gameResource (a.clauses.map fun c => (c.nft, c.metadata)) ++
  [ (decide (s.players.length ≤ 255), .arithmetic),
    (ctx.crypto.admitted (joined ctx s who a), .policy),
    (geometry ctx.crypto.sizes (joined ctx s who a), .policy),
    (geometry ctx.crypto.sizes (returnedProjection (joined ctx s who a)), .policy),
    (representable (s.liability + s.stake), .arithmetic) ]

def fundingLeg (s : Session) (who : AccountId) : List Move :=
  [(walletKey who s, custodyKey s, s.stake)]

/-- Entry funding; a free session moves nothing. -/
def fund (ctx : Ctx A) (s : Session) (who : AccountId) : P A Unit :=
  if s.stake = 0 then pure ()
  else do
    let _ ← movement ctx .funding who s.id (fundingLeg s who)
    pure ()

def Funded (ctx : Ctx A) (s : Session) (who : AccountId) (w m : World (State A)) : Prop :=
  (s.stake = 0 ∧ m = w) ∨
  (s.stake ≠ 0 ∧ Movement ctx .funding who s.id (fundingLeg s who) w true m)

theorem fund_ok {ctx : Ctx A} {s : Session} {who : AccountId} {w m : World (State A)} {u : Unit} :
    (fund ctx s who).run w = .ok (u, m) ↔ Funded ctx s who w m := by
  unfold fund Funded
  by_cases h : s.stake = 0
  · simp [h, eq_comm]
  · simp only [h, if_false, bind_ok_iff, movement_ok, pure_ok_iff, false_and, false_or]
    constructor
    · rintro ⟨b, m', hm, _, rfl⟩
      have := hm.paid (by simp)
      subst this; exact ⟨h, hm⟩
    · rintro ⟨_, hm⟩; exact ⟨true, m, hm, trivial, rfl⟩

theorem fund_within (ctx : Ctx A) (s : Session) (who : AccountId) :
    (fund ctx s who).Within custodyEffects := by
  unfold fund; effects [movement_within]

/-- Equipment reservation: create the custody accounts and write the records. -/
def reserveNfts (rs : List NftRecord) : P A Unit := do
  ledgers (custodyAccounts rs)
  modifyFam fun f => { f with nft := f.nft.reserveAll rs }

def withAccounts (l : Ledger) (rs : List NftRecord) : Ledger :=
  { l with account := fun a => decide (a ∈ rs.map (·.custody)) || l.account a }

theorem replay_accounts (l : Ledger) (rs : List NftRecord) :
    replay (custodyAccounts rs) l = .ok (withAccounts l rs) := by
  induction rs generalizing l with
  | nil => simp [custodyAccounts, replay, withAccounts]
  | cons r rs ih =>
    have := ih { l with account := fun a' => if a' = r.custody then true else l.account a' }
    simp only [custodyAccounts] at this
    simp only [custodyAccounts, List.map_cons, replay, LedgerEvent.apply, this]
    unfold withAccounts
    simp only [Except.ok.injEq, Ledger.mk.injEq, true_and]
    funext a
    by_cases h : a = r.custody
    · simp [h]
    · by_cases h' : a ∈ rs.map (·.custody) <;> simp [h]

theorem reserveNfts_ok {rs : List NftRecord} {w m : World (State A)} {u : Unit} :
    (reserveNfts rs).run w = .ok (u, m) ↔
      m = ⟨withAccounts w.ledger rs, w.authz, { w.fam with nft := w.fam.nft.reserveAll rs }⟩ := by
  isi_ok [reserveNfts, ledgers_ok, replay_accounts, Except.ok.injEq, exists_eq_left']

theorem reserveNfts_within (rs : List NftRecord) :
    (reserveNfts (A := A) rs).Within custodyEffects := by
  unfold reserveNfts
  refine Prog.Within.bind (ledgers_within ?_) (fun _ => Prog.Within.modifyFam rfl _)
  intro e he
  obtain ⟨r, _, rfl⟩ := List.mem_map.1 he
  rfl

attribute [irreducible] fund reserveNfts

end Iroha.Isi.Game
