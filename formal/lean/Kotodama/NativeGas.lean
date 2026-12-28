import Std

/-!
# Oracle native queues and reserved SCALL accounting

The model starts after SCALL's instruction cost. It covers the native price shapes in
`ivm/src/gas/native.rs` and the reserve-available native queues. It assumes a faithful
choice of the row, lengths, queue prices and error class by the Rust implementation.
The balance changes here are VM gas units. A later rollback discards pending effects,
while transaction pricing and any debit of a fee asset are separate ledger operations.
-/
namespace Kotodama.NativeGas

/-- Upper bound of the VM gas counter. -/
def ceiling : Nat := 2^64 - 1

/-- Saturating addition after saturating multiplication in a document quote. -/
def withDocument (base rate bytes : Nat) : Nat :=
  min ceiling (base + min ceiling (rate * bytes))

/-- Native price classes. Flat documents include absent optional arguments at zero
bytes. Metadata lengths count UTF-8 bytes of the canonical JSON and the full encoded
payload, respectively. A TLV has a u32 payload length. -/
inductive Call where
  | flat (base bytes : Nat) (fits : base ≤ ceiling)
  | metadata (stored payload : Nat) (encoded : stored ≤ payload) (fits : payload < 2^32)
  | toggle (enabled : Bool)
  | mintNft (transfer : Bool)

/-- Meter each actual instruction. Only minting for another owner queues two. -/
def prices : Call → List Nat
  | .flat base _ _ => [base]
  | .metadata stored _ _ _ => [64 + stored]
  | .toggle enabled => [64 + if enabled then 4 else 5]
  | .mintNft transfer => if transfer then [200, 180] else [200]

/-- Maximum native debit plus the charge reserved for document decoding. -/
def quote : Call → Nat
  | .flat base bytes _ => withDocument base 64 bytes
  | .metadata _ payload _ _ => withDocument 64 1 payload
  | .toggle _ => 69
  | .mintNft _ => 380

theorem covers (call : Call) : (prices call).sum ≤ quote call ∧ quote call ≤ ceiling := by
  cases call with
  | flat base bytes fits =>
    simp only [prices, quote, List.sum_cons, List.sum_nil, Nat.add_zero, withDocument]
    omega
  | metadata stored payload encoded fits =>
    simp only [prices, quote, List.sum_cons, List.sum_nil, Nat.add_zero, withDocument,
      Nat.one_mul, ceiling]
    omega
  | toggle enabled => cases enabled <;> decide
  | mintNft transfer => cases transfer <;> decide

/-- Outcome before the ledger chooses whether to retain the transaction's effects. -/
inductive Outcome where
  | success | trap | quoteExceeded
  deriving DecidableEq, Repr

structure Result where
  balance : Nat
  outcome : Outcome
  deriving DecidableEq, Repr

/-- `execute_reserved_syscall` after preparation. Insufficient gas fails the initial
debit. A host overrun is a local refusal. An unmetered host error passes the full
reserve as `actual`. A metered one passes its explicit debit. -/
def settle (limit available reserved actual : Nat) (successful : Bool) : Result :=
  if available < reserved then ⟨available, .trap⟩
  else if reserved < actual then ⟨0, .quoteExceeded⟩
  else ⟨min (min ceiling (available - reserved + (reserved - actual))) limit,
        if successful then .success else .trap⟩

variable {limit available reserved actual : Nat}

/-- Exact refund, including the VM's saturation and limit clamp. The host has no
independent debit of the spendable balance during these native calls. -/
theorem refund (inLimit : available ≤ limit) (valid : limit ≤ ceiling)
    (funded : reserved ≤ available) (bound : actual ≤ reserved) (ok : Bool) :
    settle limit available reserved actual ok =
      ⟨available - actual, if ok then .success else .trap⟩ := by
  simp only [settle, if_neg (Nat.not_lt.mpr funded), if_neg (Nat.not_lt.mpr bound)]
  congr 1
  omega

theorem native_exact (call : Call) (inLimit : available ≤ limit) (valid : limit ≤ ceiling)
    (funded : quote call ≤ available) :
    settle limit available (quote call) (prices call).sum true =
      ⟨available - (prices call).sum, .success⟩ :=
  refund inLimit valid funded (covers call).1 true

theorem unmetered_trap (inLimit : available ≤ limit) (valid : limit ≤ ceiling)
    (funded : reserved ≤ available) :
    settle limit available reserved reserved false = ⟨available - reserved, .trap⟩ :=
  refund inLimit valid funded (Nat.le_refl reserved) false

theorem insufficient_reserve (short : available < reserved) (ok : Bool) :
    settle limit available reserved actual ok = ⟨available, .trap⟩ := by
  simp [settle, short]

/-- Failed preparation has no reservation. It debits an explicitly metered
error only when that debit itself fits. -/
def prepareError (available : Nat) (cost : Option Nat) : Result :=
  let debit := cost.getD 0
  ⟨if available < debit then available else available - debit, .trap⟩

theorem prepare_refused (cost : Option Nat) :
    (prepareError available cost).outcome = .trap ∧
    available - (prepareError available cost).balance =
      if available < cost.getD 0 then 0 else cost.getD 0 := by
  simp only [prepareError, true_and]
  split <;> omega

/-- After checking any public descriptors, preparation reserves the entire
available balance once the syscall-specific minimum is met. -/
inductive Floor where
  | nonempty | batchOrLock | event | subscription

def minimum : Floor → Nat
  | .nonempty => 1
  | .batchOrLock => 16
  | .event => 32
  | .subscription => 4096

def reserve (floor : Floor) (available : Nat) : Option Nat :=
  if available < minimum floor then none else some available

theorem reserve_exact (floor : Floor) :
    (reserve floor available = some reserved ↔
      minimum floor ≤ available ∧ reserved = available) ∧
    (reserve floor available = none ↔ available < minimum floor) := by
  unfold reserve
  split <;> simp_all <;> omega

/-- Batch, custody-return, asset-control and account-recovery native queues.
The custody return includes tag, version, length and digest. Recovery finalization
adds a bounded Kaigi record read before any transaction-level controller write. -/
inductive Dynamic where
  | batch (entries : Nat)
  | lockOpen (payload : Nat)
  | control (finalizeRecovery : Bool)

def measured : Dynamic → Nat
  | .batch entries => min ceiling (180 * entries)
  | .lockOpen payload => 128 + (2 + 1 + 4 + payload + 32)
  | .control finalizeRecovery => 128 + if finalizeRecovery then 32768 else 0

/-- Successful queueing requires both sufficient reserve and all other host checks.
This models the path on which those other checks succeed. -/
def preflight (available : Nat) (call : Dynamic) : Nat × Bool :=
  if available < measured call then (available, false) else (measured call, true)

/-- Installed C10 and lifecycle use the conservative envelope. Each canonical
entry contains two account identifiers and an asset definition, so even a lower
bound of three payload bytes per entry suffices. The carrier denies this call. -/
theorem installed_batch (entries payload : Nat) (encoded : 3 * entries ≤ payload) :
    let envelope := min ceiling (4096 + 64 * payload + 4 * (65536 + 32768))
    preflight envelope (.batch entries) = (measured (.batch entries), true) := by
  simp only [preflight, measured]
  split
  · omega
  · rfl

def runDynamic (limit available : Nat) (call : Dynamic) : Result :=
  let (cost, queued) := preflight available call
  settle limit available available cost queued

theorem preflight_exact (call : Dynamic) (inLimit : available ≤ limit) (valid : limit ≤ ceiling) :
    runDynamic limit available call =
      ⟨available - measured call, if available < measured call then .trap else .success⟩ ∧
    ((preflight available call).2 = true ↔ measured call ≤ available) := by
  by_cases short : available < measured call
  · have error := unmetered_trap inLimit valid (Nat.le_refl available)
    simp [runDynamic, preflight, short, error, Nat.sub_eq_zero_of_le (Nat.le_of_lt short),
      Nat.not_le.mpr short]
  · have priced := refund inLimit valid (Nat.le_refl available) (Nat.le_of_not_lt short) true
    simp [runDynamic, preflight, short, priced, Nat.le_of_not_lt short]

/-- Only a successful call in an accepted transaction contributes pending effects.
Atomic publication of that transaction is an explicit assumption of this projection. -/
def publish (result : Result) (accepted : Bool) (pending : List Nat) : List Nat :=
  if result.outcome = .success ∧ accepted = true then pending else []

theorem rollback (result : Result) (pending : List Nat) :
    publish result false pending = [] := by
  simp [publish]

theorem rejected (result : Result) (accepted : Bool) (pending : List Nat)
    (failure : result.outcome ≠ .success) : publish result accepted pending = [] := by
  simp [publish, failure]

/-- The peak of a sequence reserves each row after earlier net charges. -/
def peak : List Call → Nat
  | [] => 0
  | head :: tail => max (quote head) ((prices head).sum + peak tail)

def net (calls : List Call) : Nat := (calls.map (fun call => (prices call).sum)).sum

/-- A trace that returns at every native SCALL, with each reservation funded. -/
inductive Returns (limit : Nat) : List Call → Nat → Nat → Prop where
  | done (balance : Nat) : Returns limit [] balance balance
  | step {head tail before after last}
      (ok : settle limit before (quote head) (prices head).sum true = ⟨after, .success⟩)
      (rest : Returns limit tail after last) : Returns limit (head :: tail) before last

/-- The peak suffices for the whole sequence, with exact net cost. The proof
relies on the local refund theorem at every step, including zero-refund cases. -/
theorem trace_exact (calls : List Call) (valid : limit ≤ ceiling) (inLimit : available ≤ limit)
    (funded : peak calls ≤ available) :
    net calls ≤ available ∧ Returns limit calls available (available - net calls) := by
  induction calls generalizing available with
  | nil => simp [net, Returns.done]
  | cons head tail ih =>
    simp only [peak, Nat.max_le] at funded
    have sufficient : peak tail ≤ available - (prices head).sum := by omega
    have tailProof := ih (available := available - (prices head).sum) (by omega) sufficient
    have headProof := native_exact head inLimit valid funded.1
    have total : net (head :: tail) = (prices head).sum + net tail := by simp [net]
    rw [total, ← Nat.sub_sub]
    exact ⟨by omega, .step headProof tailProof.2⟩

/-- Paying only the net amount can fail. Every successful trace must also
cover each intermediate reservation. -/
theorem peak_necessary {calls : List Call} {last : Nat}
    (success : Returns limit calls available last)
    (valid : limit ≤ ceiling) (inLimit : available ≤ limit) :
    peak calls ≤ available ∧ last + net calls = available := by
  induction success with
  | done => simp [peak, net]
  | @step head tail before after last ok _ ih =>
    have funded : quote head ≤ before := by
      apply Nat.le_of_not_lt
      intro short
      rw [insufficient_reserve short] at ok
      cases ok
    rw [native_exact head inLimit valid funded] at ok
    have equal : before - (prices head).sum = after := (Result.mk.inj ok).1
    have cost := (covers head).1
    have rest := ih (by omega)
    have total : net (head :: tail) = (prices head).sum + net tail := by simp [net]
    rw [total, peak, Nat.max_le]
    omega

/- Counterexamples to charging only a mint, dropping the custody envelope and
publishing a transfer batch before the reserve check, respectively. -/
example : 200 < (prices (.mintNft true)).sum := by decide
example : net [.mintNft false, .toggle true] < peak [.mintNft false, .toggle true] := by decide
example : 128 + 96 < measured (.lockOpen 96) := by decide
example : reserve .nonempty 1 = some 1 ∧ reserve .batchOrLock 15 = none ∧
    reserve .event 31 = none ∧ reserve .event 32 = some 32 ∧ reserve .subscription 4095 = none := by decide
example : runDynamic 32896 32895 (.control true) = ⟨0, .trap⟩ ∧
    runDynamic 32896 32896 (.control true) = ⟨0, .success⟩ ∧
    runDynamic 32896 32896 (.control false) = ⟨32768, .success⟩ := by decide
example : settle 359 359 359 (measured (.batch 2)) true = ⟨0, .quoteExceeded⟩ ∧
    runDynamic 359 359 (.batch 2) = ⟨0, .trap⟩ ∧ (preflight 359 (.batch 2)).2 = false := by
  decide

end Kotodama.NativeGas
