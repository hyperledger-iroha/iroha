import Iroha.Core.Catalog

/-! Retained SCCP and participant committee obligations read by staking. Table scans use
the Rust map's iteration order. Hashes, keys and canonical account encodings are atoms. -/
namespace Iroha.Isi.Finance.Staking

abbrev Lane := Nat
abbrev VKey := Lane × AccountId
abbrev ShareKey := Lane × AccountId × AccountId
def u64max : Nat := 2^64-1
def sat64 (x : Nat) := min x u64max

def check (p : Bool) (e : Err := .policy) : Except Err Unit :=
  if p then .ok () else .error e

def get (x : Option α) (e : Err := .notFound) : Except Err α :=
  match x with | some a => .ok a | none => .error e

structure Tenure where
  key : VKey
  activation : Nat
  deriving DecidableEq, Inhabited

structure EndRecord where
  height : Nat
  timeMs : Nat
  nextRoot : Nat
  validity : Nat

structure CustodyDates where
  cleared : Option Nat
  ending : Option EndRecord

structure Generation where
  number : Nat
  root : Nat
  keys : List Nat
  members : List (Option Tenure)
  genesis : Bool
  height : Nat
  clock : Nat
  timeMs : Nat
  validity : Nat
  grace : Nat
  cap : Nat
  deadline : Nat
  liableUntil : Nat
  original : CustodyDates
  retained : CustodyDates

def CustodyDates.valid (d : CustodyDates) (g : Generation) : Bool :=
  d.cleared.all (fun c => d.ending.isSome && c >= g.clock) &&
  d.ending.all (fun e => e.height >= g.height && e.timeMs >= g.timeMs &&
    e.nextRoot != 0 && e.validity >= 1 && e.validity <= 2592000000)

def committeeSize (n : Nat) := n >= 4 && n <= 31 && n % 3 == 1

def Generation.valid (g : Generation) (keyValid : Nat → Bool)
    (committeeHash : List Nat → Option Nat) : Bool :=
  g.number != 0 && g.height != 0 && (g.genesis == (g.number == 1)) &&
  (g.number != 1 || (g.height == 1 && g.clock == g.timeMs)) &&
  (g.number == 1 || g.height > 1) && g.clock <= g.timeMs &&
  committeeSize g.keys.length && decide (g.keys.Pairwise (· < ·)) &&
  g.keys.length == g.members.length &&
  g.members.all (·.all (fun t => t.key.1 == 0 && t.activation <= g.height)) &&
  decide ((g.members.filterMap id |>.map (·.key.2)).Nodup) &&
  g.keys.all keyValid && g.root != 0 && committeeHash g.keys == some g.root &&
  g.validity >= 1 && g.validity <= 2592000000 &&
  g.grace >= 86400000 && g.grace <= 2592000000 && g.cap <= 2592000000 &&
  g.deadline == sat64 (g.timeMs + g.validity) &&
  g.liableUntil == sat64 (g.clock + g.validity + g.grace) &&
  g.original.valid g && g.retained.valid g

def Generation.liable (g : Generation) (current clock : Nat) : Bool :=
  g.number == current || clock <= g.liableUntil ||
    clock <= (g.retained.cleared.elim (sat64 (g.liableUntil + g.cap)) (fun c => sat64 (c+g.grace)))

structure Forgery where
  /-- Recomputed canonical SCCP evidence id. -/
  idHash : Option Nat
  attributedGeneration : Option Nat
  attributedHeight : Nat
  authorityRoot : Nat
  generation : Nat
  startHeight : Nat
  offenders : List (Nat × Tenure)
  pending : Bool

structure Liability where
  currentGeneration : Nat
  clock : Nat
  generations : List (Nat × Generation)
  offence : Nat → VKey → Option Nat
  /-- A missing row or an evidence record belonging to another variant both fail the join. -/
  forgery : Nat → Option Forgery
  keyValid : Nat → Bool
  committeeHash : List Nat → Option Nat

def Liability.pending (s : Liability) (g : Generation) (t : Tenure) : Except Err Bool := do
  let some eid := s.offence g.number t.key | return false
  let f ← get (s.forgery eid) .malformed
  check (f.idHash == some eid && f.attributedGeneration == some g.number &&
    f.attributedHeight == g.height && f.authorityRoot == g.root &&
    f.generation == g.number && f.startHeight == g.height &&
    f.offenders.any (fun (i, t') => t == t' && g.members[i]? == some (some t))) .malformed
  return f.pending

/-- Early return matters: later malformed joins are skipped after the first hold. -/
def Liability.blocked (s : Liability) (t : Tenure) (window : Option (Nat × Nat)) :
    Except Err Bool :=
  s.generations.anyM fun (key,g) => do
    if !g.members.contains (some t) then return false
    check (key == g.number && g.valid s.keyValid s.committeeHash) .malformed
    if window.any (fun (start,stop) => g.height < start || g.height > stop) then return false
    if g.liable s.currentGeneration s.clock then return true
    s.pending g t

structure LaneSigner where
  index : Nat
  ownerLane : Lane
  validatorHash : Nat
  activation : Nat

structure LaneCustody where
  lane : Lane
  incarnation : Nat
  instanceId : Nat
  createdAt : Nat
  signerCount : Nat
  signers : List LaneSigner
  horizon : Nat
  delay : Nat
  retiredAt : Option Nat

def LaneCustody.valid (c : LaneCustody) : Bool :=
  c.lane != 0 && c.incarnation != 0 && c.instanceId != 0 && c.createdAt != 0 &&
  c.signerCount >= 1 && c.signerCount <= 1024 && c.signers.length <= 1024 &&
  decide ((c.signers.map (·.index)).Pairwise (· < ·)) &&
  c.signers.all (fun s => s.index < c.signerCount && s.activation != 0 && s.activation <= c.createdAt) &&
  c.horizon != 0 && c.delay != 0 &&
  c.retiredAt.all (fun r => r > c.createdAt && r+c.horizon+c.delay <= u64max)

def LaneCustody.retains (c : LaneCustody) (height horizon delay : Nat)
    (evidence : List (Nat × Bool)) (accountHash : AccountId → Option Nat) (t : Tenure) : Bool :=
  (!c.valid || c.retiredAt.all (fun r =>
    let endHeight := r + max horizon c.horizon + max delay c.delay
    endHeight > u64max || height < endHeight) ||
    evidence.any (fun (inst, terminal) => inst == c.instanceId && !terminal)) &&
  c.signers.any (fun s => s.activation == t.activation && s.ownerLane == t.key.1 &&
    (accountHash t.key.2).all (· == s.validatorHash))

end Iroha.Isi.Finance.Staking
