# Kotodama native verification

Kotodama contracts can state what they guarantee, and the compiler proves it before an artifact
exists. Developers write Kotodama only. The proof kernel is part of the toolchain, needs no external
program, and its certificates can be re-checked independently by Lean.

This document is normative for the specification syntax, its meaning, the obligations the compiler
generates and the trust boundary. [`kotodama_grammar.md`](kotodama_grammar.md) remains normative for
everything else in the language.

## 1. The rule

**A specification that is not proved never reaches an artifact.** A source unit that contains a
contract clause, an `invariant`, a `prove` statement or a `#[verified]` function is *specified*.
`koto build` discharges every obligation of a specified unit and fails when one is refuted, unknown
or unsupported. There is no flag that builds a specified unit without proving it.

Verification happens on the developer's machine and in CI. Nodes, the IVM, artifacts and consensus
are unchanged: a specified unit compiles to exactly the bytes it would compile to without its
specification, except that a public `requires` clause compiles to the runtime check it names.

## 2. Syntax

```ebnf
function        = attribute* "fn" identifier parameters return-type? clause* block ;
kotoage         = attribute* kotoage-keyword "fn" identifier parameters authorization
                  return-type? clause* block ;
view            = attribute* "view" "fn" identifier parameters authorization
                  return-type? clause* block ;
hajimari        = attribute* hajimari-keyword parameters clause* block ;
kaizen          = attribute* kaizen-keyword parameters clause* block ;
attribute       = "#[" "verified" "]" ;
clause          = "requires" "(" spec ("," expression)? ","? ")"
                | "ensures" "(" spec ","? ")" ;
for-statement   = "for" for-header ("invariant" "(" spec ","? ")")* block ;
invariant-item  = "invariant" identifier "(" spec ","? ")" ";" ;
prove-statement = "prove" "(" spec ","? ")" ";" ;
spec            = expression | quantified ;
quantified      = ("forall" | "exists") "(" type identifier ("," type identifier)* ":" spec ")" ;
```

`requires`, `ensures`, `invariant`, `prove`, `forall`, `exists`, `old`, `result`, `sum` and
`implies` are contextual: they have their specification meaning only in the positions above and
inside a `spec`, and remain ordinary identifiers elsewhere. A clause follows the return type (or the
parameters and authorization when there is none) and precedes the block.

```kotodama
seiyaku Savings {
    permission Operator;
    error enum SavingsError { NotPositive = 1, Insufficient = 2 }

    state StateMap<AccountId, quantity> balances;
    state quantity total;

    invariant backed(sum(balances) == total);

    hajimari() {
        total = 0;
    }

    kotoage fn deposit(AccountId owner, quantity amount) authorize(Operator)
        requires(amount > 0, SavingsError::NotPositive)
        ensures(balances.get(owner).unwrap_or(0) == old(balances.get(owner).unwrap_or(0)) + amount)
        ensures(total == old(total) + amount)
    {
        balances[owner] = balances.get(owner).unwrap_or(0) + amount;
        total = total + amount;
    }

    kotoage fn move_between(AccountId source, AccountId destination, quantity amount) authorize(Operator)
        requires(amount > 0, SavingsError::NotPositive)
        requires(balances.get(source).unwrap_or(0) >= amount, SavingsError::Insufficient)
        ensures(total == old(total))
    {
        balances[source] = balances.get(source).unwrap_or(0) - amount;
        balances[destination] = balances.get(destination).unwrap_or(0) + amount;
    }
}
```

### 2.1 `requires`

On a public entry (`kotoage`, `view`, `hajimari`, `kaizen`) the second argument, a nominal error
value, is mandatory. The clause compiles to `require(condition, error)` at function entry, in clause
order, before the body. The proof may assume the condition only because the artifact enforces it; a
caller can never violate it silently. On a private function the error argument is forbidden, no code
is emitted, the body assumes the condition and every call site must prove it.

A public `requires` condition must be executable: it may not use specification-only operations.

### 2.2 `ensures`

`ensures` must hold at every normal return. `result` denotes the returned value (not available for
Unit). `old(e)` evaluates `e` with durable state and ledger reads taken at function entry, after the
public `requires` checks and before the body; parameters, locals and bound variables inside it keep
their value. A public function that returns the outer type `Result<T, E>` rolls its effects back on
`Result::err`; at such a return the specification sees the entry state and an unchanged ledger.

### 2.3 `invariant`

A seiyaku `invariant` is established by `hajimari` from empty durable state (or by empty state when
the seiyaku declares no `hajimari`), established by `kaizen` from arbitrary typed durable state, and
preserved by every `kotoage`. Public functions may assume it at entry. It may mention durable state
and constants only. Because a contract address cannot be re-entered while it is executing, the
invariant need not hold at nested calls.

A loop `invariant` must hold when the loop starts and after every iteration. Without one, the
verifier unrolls the loop completely when its bound is at most 64 iterations. A traversal of a
`List` is always unrolled to the list's static capacity and takes no invariant. A loop with an
invariant starts an arbitrary iteration with arbitrary contents for every list its body may change
through a binding of the enclosing code (every list the enclosing code reaches when a change goes
through a call or a binding of the body); rebinding a `List` binding of the enclosing code in such
a loop, or changing a list of lists there, is `unsupported`.

### 2.4 `prove`

`prove(e);` must hold whenever execution reaches it, so its proof uses path facts only (section 3).
It emits no code and is available as a path fact afterwards.

### 2.5 `#[verified]`

Contract clauses speak about executions that succeed. `#[verified]` adds Level 1 safety for one
function: no reachable implicit fault. Implicit faults are out-of-domain or inexact arithmetic,
division by zero, `quantity` underflow, an out-of-range list operation and reading absent durable
state. Explicit rejections (`require`, `expect`, public `requires`, returned `Result::err`) are
intended behaviour and are not faults. Exhausting gas, memory or a host size limit is outside Level 1.
An operation that may fault for a reason the logic cannot express (an inexact decimal product or
quotient, a partial decoder) is an obligation that stays unproved.

### 2.6 Specification expressions

A `spec` uses the pure fragment of the language: literals, parameters, locals, constants, durable
state reads, `map.get`, `map.contains`, field access, arithmetic, comparison, Boolean operators,
conditionals, `match`, `Option`/`Result` construction and inspection, list `len`, `get` and
`contains`, immutable `context::` values and effect-free private functions (which are unfolded). It
adds:

| Form | Meaning |
| --- | --- |
| `old(e)` | `e` in the entry state; a list that existed at entry has its entry contents |
| `result` | the returned value |
| `implies(a, b)` | `b` whenever `a`; `b` is only meaningful under `a` |
| `forall(T x: p)`, `exists(T x: p)` | quantification over every value of `T` |
| `sum(m)` | the sum of the values of a `StateMap<K, int>`, `StateMap<K, decimal>` or `StateMap<K, quantity>` |
| `ledger::asset::balance(account:, asset_definition:, dataspace:)` | the balance after the effects queued so far (entry ledger under `old`) |
| `ledger::asset::total_supply(asset_definition:)` | the definition total after the effects queued so far |
| `ledger::nft::owner(nft:)` | the NFT owner after the effects queued so far |

Specification arithmetic is mathematical: integers and exact decimals without a domain bound, and
division is not available. It never faults.

## 3. Execution model

An entry point runs to completion and then its queued ledger instructions are applied; any failure
rejects the whole transaction. The verifier therefore keeps three things apart:

- **path facts**, established by the program itself (branch conditions, explicit rejections, checked
  arithmetic that did not fault). Every obligation may use them;
- **commit facts**, true only if the queued effects also apply: a transferred or minted amount was
  positive, a transferred NFT belonged to its source. Only `ensures` and invariants may use them,
  because they speak about executions whose effects apply. `prove`, preconditions of private
  functions and Level 1 obligations never use them;
- **the observed ledger**, what `ledger::…` reads return *during* execution: the snapshot the
  invocation started from. Queued effects, its own and those of its callers, are not visible to it.
  It is therefore unrelated to the effect ledger, which is what `ledger::…` denotes in a
  specification (a public `requires` is executable and reads the observed ledger).

The effect ledger is a projection: the ledger at the point where this invocation's effects start to
apply, changed by the principal movements this invocation queues and by nothing else. Transaction
fees, fee-sponsor charges, account-admission fees (which can debit, credit or burn), retail
maintenance and payment fees, and the effects of triggers are applied by the network and are not part
of it. Nothing says that a source held enough: the transfer itself establishes that, against a
balance the projection does not contain. A governed callback whose artifacts are discarded applies
neither state nor effects, and no statement is made about it.

`balance` is the global-scope balance. A transfer, mint or burn of a definition that keeps one
partition per data space does not change it.

A call to another seiyaku leaves this contract's durable state unchanged (it cannot be re-entered)
and makes the effect ledger arbitrary from that point, because the callee may queue anything its own
authority admits. `old(…)` still denotes the entry ledger. Its result is an arbitrary value of the
declared type, unless the callee's source is given (`koto verify --callee`): the host enters an
imported seiyaku only when the destination's active code hash equals the imported artifact's, so
when the callee's source compiles to that artifact and its specification is proved, each call that
returns satisfies the callee's `ensures` that mention only parameters, `result`, the ledger, bound
variables, literals and pure operations on them. They are commit facts of the caller.

- A list parameter is the callee's copy, which it may change; it is used only under `old`, where it
  is the caller's argument. A returned list is the caller's decoded copy.
- A clause that reads the ledger reads, under `old`, the caller's ledger before the call. It holds
  when that ledger had no negative balance or total, as the callee's proof assumed of its entry
  ledger; the fact is that implication. At an outer `Err` the callee's specification already sees
  the ledger its rollback restores (section 2). Code never reads a balance, so no callee proof
  ties a run-time read to its entry ledger.

The callee's public `requires` are not used, because evaluating a check's error argument can return
before the check, and neither are clauses about its durable state. A callee that compiles to no
artifact this seiyaku calls, or whose specification is not proved, is reported as `unsupported`.

A quantifier over an opaque type ranges over the codes of that type's values, and one over a numeric
type over that type's domain.

A `List` is a handle to a list, as in the engine: a binding, a field, a payload, an element and an
argument or result of exact capacity copy the handle, so `set`, `push`, `pop` and their `try_`
forms through one copy are visible through every other, including the caller's copy of a list a
private function received. A literal, a comprehension, `take`, `enumerate` and a widening make a
new outer list whose elements keep their handles. Durable state, encoded arguments and results,
events and calls to another seiyaku hold the contents a list has when they are stored or encoded;
each read of durable state and each decoded value has lists of its own. A traversal or a
comprehension takes its list and length once and reads each element when it reaches it. Equality
and `contains` compare active contents. Checked `set` and `push` reject with
`kotodama::ListError` (`IndexOutOfBounds = 1`, `CapacityExceeded = 2`); under `#[verified]` each is
a `bounds` obligation. A private function used through its clauses may change every list its
arguments reach, which the caller then knows only through `ensures`; one that receives a list and
returns a value holding a list is `unsupported`, because its clauses do not say whether it returns
a list it received. A traversal or comprehension whose body may `pop` is `unsupported`: the
removed slot holds zero words, which need not be a value of the element type.

`map.page(after:, limit:)` and `map.take(limit)` return at most `limit` items, each a distinct key
that is present in the map when the scan runs, with its value then. The host examines the map's
positions in key order, from the first one or from the one after the cursor's, removed entries
included, and gives a page a continuation (`next`) exactly when it stopped at `limit` items or at
64 positions; the continuation records the last position examined. Key order is the order of
canonical key encodings, an uninterpreted rank per map, and a continuation's position is an
uninterpreted function of it. So a page's items are in increasing order and above the cursor it
started from; every present key above that cursor (or every one, from `after: Option::none`) and
up to the position its continuation records is an item, or every one above it when there is no
continuation, in which case the page is shorter than `limit`; and a continuation is above the
cursor the page started from. Consecutive pages therefore share no key and, when the last has no
continuation, hold every present key between them. Which keys come first is not modelled; `take`
returns no continuation, so nothing follows from its length. Executed exactly (section 9.1), a page's keys,
length and continuation are uninterpreted functions of the map's positions (those at entry, then
every key the invocation set or removed while present, in order; values are not part of them), the
continuation and the limit, so equal positions give the same keys; each item's value is the map's
value at its key when the scan runs. A scan faults unless its continuation is one that this map's scans accept;
the map's own continuations are accepted.

Values are modelled as follows. `int` is an integer in `-2^511 ..= 2^511 - 1`; `decimal` and
`quantity` are rationals that are whole multiples of `10^-28` with `quantity ≥ 0`. Checked arithmetic
is exact; its result is in the domain on every path that continues. `AccountId`, `Name`, `string`,
`bytes`, `Json` and the other scalar types are opaque values with equality, where distinct canonical
literals are distinct. Cryptography, encodings and other host reads are uninterpreted functions of
their arguments: equal arguments give equal results and nothing else is assumed.

A block in expression position (`if`, `if let` and `match` values, and `match` statements) assigns
the variables of the enclosing function like a statement block does. A source function called in a
specification may not: there, a block that assigns an outer variable or returns is `unsupported`.
Also `unsupported` are a `json` object key containing U+001F, and an invariant that names an account
by an alias, which can be rebound between calls.

A construct the verifier does not model inside a specified unit is reported as `unsupported` with
its source range. It is never skipped.

## 4. Obligations

| Kind | Obligation |
| --- | --- |
| `ensures` | the clause holds at each normal return |
| `invariant` | the seiyaku invariant is established or preserved |
| `precondition` | a private callee's `requires` holds at the call |
| `loop-entry`, `loop-step` | a loop invariant holds initially and is preserved |
| `prove` | the stated fact holds |
| `arithmetic` | Level 1: a checked operation stays in its domain |
| `division` | Level 1: a divisor is nonzero and an exact quotient exists |
| `bounds` | Level 1: a checked list `set` or `push` is in range |
| `presence` | Level 1: a durable scalar has been initialized; in a `kaizen`, one it has not written may predate the migration |
| `bytecode` | Level 3: the emitted bytecode implements the source (section 9) |

Private functions with clauses are verified once against their clauses and used through them: the
caller proves `requires`, forgets the state the callee may write and assumes `ensures`. Private
functions without clauses are unfolded at the call. Recursion does not exist in Kotodama, so
unfolding terminates.

## 5. Logic and certificates

Every obligation is a closed implication `assumptions ⟹ goal` over

- Boolean structure,
- linear constraints `c₀ + Σ cᵢ·tᵢ ⋈ 0` with `⋈` one of `≤`, `<`, `=`, rational coefficients and
  terms of sort `Int` or `Rat`,
- uninterpreted functions and predicates, finite maps with `select`, `store` and `sum`, and
  universally quantified assumptions.

Opaque values are numbers too: a sort with equality embeds in the integers, so equality of accounts
is an ordinary linear equality and distinct literals get distinct codes.

The **kernel** (`kotodama_verify::kernel`) accepts an obligation only with a *certificate*: a finite
tree whose nodes are

| Node | Meaning |
| --- | --- |
| `split a` | case distinction on an atom |
| `lemma l` | add one instance of a fixed, valid axiom schema |
| `conflict f` | a listed formula is false under the atoms decided so far |
| `farkas [(a, λ)…]` | a nonnegative combination of decided linear atoms is `0 < 0` |

The axiom schemas are: trichotomy of a linear term, the definition of a conditional, congruence of
functions, predicates and `select`, `select` over `store`, `sum` over `store` and the empty map,
`sum` bounds for nonnegative maps, products of two linear constraints, products of an equation with a
term, the definition of truncated division and remainder, instantiation of a universal formula at
ground values of its sort, and the witness of a universal formula that fails. Integer atoms are tightened when they are
read (`t < 0` over integers is `t + 1 ≤ 0` after clearing denominators and dividing by the common
factor), so cutting planes are splits.

The search for certificates is not trusted. A wrong certificate is rejected by the kernel; a missing
one leaves the obligation `unknown`. When the search instead finds a concrete assignment, it is
evaluated against the obligation; only an assignment under which every assumption is true and the
goal is false is reported as a counterexample. An assignment that gives a chosen value to an
uninterpreted function, to the result of a summarized loop or helper, or to an operation the logic
cannot judge need not correspond to an execution: the obligation is then `unknown`, with the reason.
A `loop-step` obligation starts from an arbitrary state of its own and may be refuted there.

`formal/lean/Kotodama` contains the same logic in Lean, the same certificate checker as a Lean
function, and the theorem that a checked certificate implies the obligation in every model
(`Kotodama.check_sound`). `koto verify --emit-lean` writes each obligation with its certificate as a
Lean file; `koto verify --lean` runs the pinned Lean on them. The native kernel and the Lean
checker are separate implementations of one specification.

The exporter may remove path premises unused by a certificate. It collects the formulas
named at conflict leaves and checks the same certificate against the reduced premises in
the native kernel before exporting the stronger implication. The goal is unchanged. Every
retained premise came from the original obligation. Bytecode comparisons can reuse an
identical checked implication across paths. No premise is removed for counterexample search.

## 6. Commands

| Command | Behaviour |
| --- | --- |
| `koto verify <source>` | prove every obligation, print the table, exit nonzero unless all are proved |
| `koto verify --report <file.json>` | also write the `iroha.proof_report.v1` report |
| `koto verify --emit-lean <dir>` | write every proved obligation with its certificate as Lean theorems |
| `koto verify --lean <project>` | check every certificate with the pinned Lean of the `formal/lean` project and record it as a checker |
| `koto verify --bytecode` | also compile the unit with the ordinary pipeline and compare every public function with its bytecode (section 9); exit nonzero unless all are proved |
| `koto verify --callee <source>` | verify the source of an imported seiyaku first and use its clauses at the calls to the artifact it compiles to (section 3); repeatable; with `--bytecode` the callee's bytecode is compared too |
| `koto build` | proves a specified unit first; see section 1. It does not compare bytecode |
| `koto check` | type-checks specifications without proving them |

The search has deterministic limits (case splits, lemma instances, terms), never wall-clock limits,
so the same source gives the same verdict on every machine.

Diagnostics carry stable codes: `E_VERIFY_REFUTED` (with the counterexample),
`E_VERIFY_UNKNOWN`, `E_VERIFY_UNSUPPORTED`, `E_SPEC_POSITION`,
`E_SPEC_IMPURE`, `E_REQUIRES_ERROR_MISSING`, `E_REQUIRES_ERROR_PRIVATE`,
`E_RESULT_OUTSIDE_ENSURES`, `E_OLD_OUTSIDE_POST` and `E_SPEC_TYPE`.

## 7. Report format

`iroha.proof_report.v1` is the one format for contract verification and for the instruction catalog;
Mochi renders both.

```json
{
  "schema": "iroha.proof_report.v1",
  "subject": { "kind": "seiyaku", "name": "Savings", "source": "savings.ko", "source_hash": "…" },
  "checkers": [ { "name": "kotodama-kernel", "version": "1", "status": "checked" },
                { "name": "ivm-bytecode", "version": "1", "status": "partial",
                  "functions": { "validated": 2, "total": 3 } },
                { "name": "lean", "version": "4.30.0", "status": "checked" } ],
  "totals": { "proved": 12, "refuted": 0, "unknown": 0, "unsupported": 0 },
  "units": [
    { "name": "deposit", "kind": "kotoage",
      "obligations": [
        { "id": "Savings::deposit/ensures/0", "kind": "ensures", "status": "proved",
          "title": "total == old(total) + amount",
          "location": { "file": "savings.ko", "line": 18, "column": 17 },
          "certificate": { "digest": "…", "nodes": 9 },
          "counterexample": null } ] } ],
  "assumptions": [ "…" ]
}
```

`subject.kind` is `seiyaku` or `isi_catalog`. In the catalog a unit is one instruction (or variant),
`kind` is its family, an obligation is one theorem, `title` is its statement and `certificate` is
replaced by `axioms`. `status` is one of `proved`, `refuted`, `unknown`, `unsupported`.

`lean` is listed when `--lean` ran, with the version the project pins. `ivm-bytecode` is the Level 3 checker. Its status is `not_run` without `--bytecode`, `checked` when
the bytecode of every public function was proved to implement its source and `partial` otherwise;
`functions` counts the proved ones. Each compared function is a unit of kind `bytecode` with
obligations of kind `bytecode`, in addition to the unit of its specification. A function that is not
compared has one `unsupported` obligation whose title is the reason.

## 8. Ledger operations

The principal effects the verifier gives to `ledger::…` operations are those of the corresponding
instruction models in `formal/lean/Iroha/Isi`: a transfer moves exactly its amount between two
balances of one definition and leaves every other balance and every total unchanged; a mint adds its
amount to one balance and to the total; a burn removes it from both; an NFT transfer changes one
owner; metadata, role, permission, transfer-control and trigger-enablement operations move no value.
Every other operation makes the effect ledger arbitrary.

The conformance vectors of `formal/lean/vectors` (`formal/lean/README.md`) also replay these models
against their Rust handlers:
- numeric mint, burn and transfer, and NFT transfer;
- asset and NFT metadata;
- transfer availability, blacklist, outbound limits and holding limit;
- direct permission grants and revocations, and role grants and revocations.

On each listed world, the handler executed through the executor either refuses with the model's
class or leaves exactly the model's balances, totals, accounts, owners, metadata, controls,
permissions and memberships, and changes no other balance or total. Vectors test those inputs; they
do not prove that a handler refines its model.

## 9. Trust boundary

A contract's invariants hold for an instance that was first deployed with this code, or that was
upgraded by a `kaizen` proved to establish them. Code can be replaced without a `kaizen` when the
new code declares none; the report lists that as an assumption of every seiyaku with invariants and
no `kaizen`.

A proved report means: the kernel accepted a certificate for every obligation generated from this
source. It relies on the obligation generator (`kotodama_lang::verify`), on the kernel, on the
ledger-operation effects of section 8 describing the deployed executor, and on the compiler
producing bytecode that implements the source. It does not rely on the search, on Lean, or on
anything a contract author wrote. It says nothing about fees, availability, key custody, the
soundness of cryptography, or properties nobody specified.

The use of a callee's clauses also relies on the callee's own proof and trust boundary, which the
report lists as an assumption: its instances were deployed with the code its source compiles to or
upgraded by a proved `kaizen`, and, unless its bytecode was compared, its compiler output
implements its source.

### 9.1 Bytecode correspondence (Level 3)

`koto verify --bytecode` replaces the trust in the compiler by a check of its output: translation
validation of the admitted artifact against the typed source. It is listed as a separate checker and
never implied by the others; a specification proved without it is a statement about the source.

The artifact is decoded after the ordinary admission check; nothing of the compiler's own
bookkeeping is used. Starting at the root of each public function, its bytecode is executed
symbolically with the same symbolic arguments and durable state as the source, laid out as the
authenticated callable schemas say. Addresses are concrete offsets inside separate regions (frames,
argument and result tables, allocations, literals); a typed pointer denotes the same symbolic value
as in the source execution. Calls, frames, result tables and return addresses follow the protected
calling convention, including its checks. Every path is followed to a return, a nominal rejection or
a trap. The source is executed exactly: private functions are unfolded, loops unrolled, and their
clauses and invariants are not used. Then the kernel proves, for every path:

| Title | Meaning |
| --- | --- |
| the bytecode returns wherever the source returns | no trap, rejection or conditional fault of the bytecode is reachable where the source succeeds |
| the bytecode returns only where the source returns | where the bytecode returns, no `require`, `expect` or checked operation of the source fails |
| the bytecode rejects with the error of the source | nominal rejections have the same error type and code, and a fault stands for a fault |
| the result is the source result | the decoded result table is the returned value |
| `x` is left as the source leaves it | equality of every durable scalar, each map's membership and values at an arbitrary key, and its scan positions at return |
| the queued ledger effects are those of the source | the same sequence of instructions and events, with the same arguments |
| every number the bytecode uses as a machine word is enumerated | no input reaches the path a split on a number leaves out (only when there is one) |

Kind, authorization, triggers, argument and result schemas, permissions, error types, events and
durable state declared by the artifact must be those of the source. Refutations carry a counterexample; a difference that rests
on a value the logic knows nothing about (an uninterpreted function, or which arguments the host
accepts) is `unknown`. A construct outside the model makes its function `unsupported` with the
instruction and the reason; no path is skipped, so a `checked` function has been compared completely.

Covered: both engines (the frozen baseline encoding and C10); `int`, `decimal` and `quantity`
arithmetic, comparison, conversion and rounding; branches, counted loops that unroll to constant
bounds, private calls; products, `Option`, `Result`, enums and nominal errors as values, arguments,
results and stored values; durable scalars and `StateMap` read, write, removal and membership;
identifier, text and number literals; context values; asset and NFT transfer, mint and burn, account
and NFT metadata, role grants, domain and asset registration, permission grants and revocations,
trigger enablement (name and nonzero flag),
events, JSON construction, hashes and lengths,
lists a function allocates, read, changed, copied and traversed, including through shared handles;
lists, including nested ones, as public arguments and results, inside products and sums, and as
durable scalars; cursors as arguments, results and stored values; `StateMap` pages (`page` and
`take`). A list crossing the public boundary or durable state is the allocation
`[len][capacity][elements]` of `ivm_abi::list`: the argument record and a state decode allocate one
per list with its active elements written, and the result table and a state encode are read back
with the machine's checks (on the heap, the declared capacity, a length within it, active slots
only) and compared by contents, as the source compares them. Each symbolic list length, like each
sum tag, is decided before such a list is laid out: one path per length up to the capacity.

In exact source execution a private scalar helper with two exits may combine its results
when the final path decisions are complementary and the states after removing those
decisions are identical. This includes all other facts, local values, durable writes and
queued effects. Checks retain their own prefixes. Removing a key known to be absent
preserves the original map, including its scan positions.

If path enumeration exceeds the limit before comparison, execution restarts at the public
entry and may join the two outcomes of a StateMap read. All attempts share one budget of
two million instructions. The executor follows both arms for at most 96 instructions each, through
local operations, state decoding, map deletion, allocation and pointer publication. Joins require
a common instruction, unchanged facts and agreement on non-map state, caller frames, frame
metadata, result tables, initialized slots and existing heap memory. The arms use disjoint new
allocations. For a conditional removal the source selects between the deleted and original
maps. The executor selects between the actual maps left by the two instruction traces.
Both selections include membership, all payload leaves and the positions used by subsequent
scans. The deletion key need not be the lookup key. The verifier compares scan positions even
if the invocation never reads a page. Positions start from the input map's position state and
record the keys set and deleted in order. A deleted key can affect paging until the block ends.
The model is conservative. Different write histories can leave equal host positions without the
verifier being able to establish their equality.
Registers and initialized slots in the current frame can select between numeric envelopes
of the same type using the membership formula. A slot initialized on just one path prevents
the join. Registers and local stack spills may retain both representations
through word copies. Consuming a conditional word, including in an argument or syscall table,
forces the corresponding decision. A private getter may join just before both paths write
the same result slot. The store runs on the joined path with its original validation and
forces any unresolved choice. Heap writes also resolve the word immediately.
A trap, additional check or fork during speculation preserves the
original split for a read.

If enumeration still exceeds the path limit, the next attempt can also join
short branches containing copies or guarded arithmetic. A static walk of at
most 48 instructions per side proposes a common instruction. Both sides must
reach it by executing the actual code. Stores, calls, divergent memory, traps
and unsupported operations prevent a join. At a nested guard the second
path re-enters the work queue at the original instruction. Its end, including
any rejection code and identity, is checked in the usual way. Arithmetic
checks retain their path prefixes. Subsequent facts from either side are
conditional on its guard. The prover may first try a guarded disjunction
and the premises excluding its other alternatives. Every successful
implication still needs a kernel proof. No restart follows a failed proof or
a counterexample.

After another path overflow, the next attempt can join a conditional state
update. A test among the next seven instructions or the instruction after
a nearby state write (112-instruction window) proposes a meeting point.
Both arms must reach it under opposite assumptions. This search allows
five levels of splits and charges up to 400 local steps per proposal,
including abandoned arms. Nested read joins retain their own 96-step
limits. All of these steps count against the shared instruction budget.
Calls, ledger operations, result writes, traps, new fault checks and
incompatible frames or memory force ordinary exploration. The join keeps
the actual state of each arm under its guard, including map keys, values,
scan positions and path facts. Initialized local spills and registers
retain both alternatives. Only actual Boolean words and constants zero
or one can combine as a Boolean at the next test. When a true guard has
the form `(¬g ∨ b) ∧ g`, the path also decides `b`. Neither clause alone
is sufficient.

The final retry can also join a group of conditional writes at the
destination of the jump around them, with the same restrictions. For
private calls returning one word it can instead follow both arms through
the actual return instructions, including nested calls. This search has
eight levels and 4,096 direct steps per attempt. All steps, including
nested read and store searches, still count toward the entry's instruction
budget. Only numeric, state, encoding, allocation and input publication
syscalls are eligible. Each path independently checks the return address,
frame, result table, value and restored stack pointer. Both must reach the
same caller instruction. A differing result must be a numeric envelope of
the same type. The remaining caller frames, existing regions, scalar presence
and pending query must agree. The ledger and commit conditions must be
unchanged. Registers and durable state retain the guarded alternatives.
Every arithmetic check keeps the path decisions preceding its instruction.
An abandoned attempt discards its deferred checks and alternate paths.
Ordinary splitting re-executes the branch.

For this retry the exact source comparison may combine up to 32 private
exits pairwise. Their first different path facts must be complementary,
with equal handles, commit conditions and queued ledger state. The returned
value and state are conditional on that fact. Subsequent facts are guarded
and each check still uses its original prefix. This does not relax the
source outcome bound or bypass the initial source execution.

If the short arithmetic pass overflows the path limit after at least half
of the instruction budget is spent, the verifier goes directly to the final
retry. In this case it may use the block height and checked word-to-integer
conversions in a state update. It keeps distinct value-returning paths with
different durable updates separate. An apparent error stub inside a private
return join schedules the alternate for execution from the original branch.
The alternate must be compared even if it returns successfully. A short
arithmetic block with a deferred guard instead splits normally.

On that retry a comparison against a bound can follow from an earlier
signed comparison of the same polynomial, including with its sides reversed.
The verifier records the decision in the path used for source replay. Every
such decision requires a separate implication from the single earlier fact,
including proposals made during an abandoned join. The first 32 instructions
of a value-returning private function keep the ordinary branching rule to
allow short selectors to retain the same conditional result across calls.
Where two guarded clauses differ by complementary alternatives, the prover
can try their original premises together. The kernel still checks the
implication before it counts toward comparison.

On each retry the 1,024 path budget counts unfinished paths, returns, traps
and unreachable endpoints. Completed nominal rejections are retained separately
with their full path, code and identity for comparison. At most 4,096 paths,
including rejections, are permitted.

Address arithmetic checks offsets against the allocation or active stack. A temporary
base beyond the stack top has no nonzero guarantee. A load or store using that base needs
a displacement back into the live stack. End pointers are permitted, but each memory access
still requires a valid word. Allocation rounding is checked for overflow.

A cursor is a pointer to a `StateCursorV1` frame, checked against the key schema of its type at
every typed boundary, as the machine does. A scan is the host call of the source's page
(`SYSCALL_STATE_SCAN`): it checks the limit, the reserved registers, the map and the continuation's
key schema, and returns the page's keys, its continuation or null and its length, decided before it
returns (one path per length and continuation); the number of positions it examined is not
modelled. `SYSCALL_STATE_MAP_KEY_AT` returns the key at a position as a state record of the map's
key schema, or null after the last key.
A number that is not constant and becomes a machine word, such as a list position or length, is
split into one path per value in `0..=64`; the path where it is none of them is kept out only when
the kernel proves its facts contradictory, and that proof is reported as `every number the bytecode
uses as a machine word is enumerated`.

For asset registration the comparison checks the definition ID, display name, numeric-spec and
mintability words and owning domain. The bytecode words must decode as valid registration
parameters. The host may reject the display name. Permission instructions compare the account,
operation and exact token including its encoding (`Name` or `Json`). Decoding a JSON token may fail.
The comparison of queued instructions leaves ledger authorization and execution to the host.

The singular `ledger::query::asset_definition` read uses a fixed authority and query snapshot.
Refusal, absence and all seven view fields, including the optional description and numeric scale,
are modeled as functions of the typed definition ID. The checker compares the option layout
without assuming that a definition exists or that it has a particular precision.
For a present definition, each optional leaf has its own two-word allocation. Its
tag is symbolic until observed and its payload is the corresponding typed pointer
when present or zero when absent. Reading or decoding a conditional payload forces
the decision even when the code did not inspect its tag.
For `quantity::try_from_int` and `quantity::try_from_decimal`, canonical nonnegative inputs
convert exactly. Negative inputs return a null pointer and the `NegativeQuantity` status (8).
Decimal truncation and rounding to a whole number compare the value and, for explicit rounding,
the constant mode. The result is a deterministic integer for those inputs. The comparison does
not independently calculate the rounded integer.

The reserved literal `trigger_event_json` is the only supported public input. It may be unavailable.
The `Json` getters for `Name` and `int` compare both the JSON value and the field key. Each getter
can fault, return an absent option or return a typed payload. This compares how the invocation
uses the event. Trigger delivery, authentication and the contents of the JSON remain external.

The transfer syscall can trap before enqueueing. Exact execution compares the
synchronous scope lookup as an opaque predicate of the queued prefix, definition and
optional dataspace. This includes definitions changed by an earlier registration or
child invocation. Admission of a positive transfer and sufficient funds at settlement
are separate from the scope lookup.

The comparison supports imported views followed by at most one imported kotoage on
each execution path. Only ordinary four-argument asset transfers and rolled-back views
may precede a call in the effect trace. Caller-local storage can change before dispatch.
This requires distinct contract state namespaces, no child visibility of uncommitted
caller writes and no reentry. These assumptions correspond to the host's address-scoped
state and active-address guard. The caller's final maps and scalars are still compared. The comparison checks the exact
literal binding to the admitted code hash and entrypoint ordinal, destination address,
argument and result widths, parameter order and typed values. Arguments are absent or
occupy a heap table. The result must fit the current stack frame. The supported fields are
accounts, asset definitions, names, bytes, integers, decimals, quantities and Booleans.
A result may also be a nonempty tuple of those fields.

The child's acceptance and typed result are opaque functions of the complete ordered
transfer and view prefix, binding, receiver and arguments at a fixed invocation context. Even a
failed call must match all these inputs on the source failure path, so a local trap or
a call with different prefunding cannot stand in for a child error. A successful call
enters the effect trace at that position. A kotoage invalidates the projected principal
balances, totals and NFT owners. A view rolls back. Executable host reads still use the
invocation's query snapshot. This comparison assumes deterministic authenticated child
execution, no reentry, isolated caller storage and sufficient resources. It establishes
the caller's dispatch and ordering, without proving the child's behavior or successful
settlement.

Not covered, and reported as `unsupported`: lists in events, JSON values and `StateMap` values;
numbers that become machine words outside `0..=64`; other calls to another seiyaku;
other recoverable numeric operations; private (`Secret`)
values and the zero-knowledge host calls; other ledger operations and queries; other JSON readers
and generic encodings; raw state paths; bytes accessed as words; loops whose bound is not constant;
functions still exceeding the bytecode path budgets, 256 joined source outcomes or 4,096 iterations of one
loop.

The result relies on the symbolic executor (`kotodama_lang::verify::bytecode`) describing the
instructions, the host calls and the calling convention as the engine executes them, on the source
executor, and on the kernel. Both executors compute numeric, state and ledger operations with the
same functions, so they share their meaning: a misunderstanding of what an operation does is a
matter of sections 3 and 8, not of the comparison. Outside it are executions that run out of gas,
memory, stack or state size, entries at which a durable scalar does not exist (other than
`hajimari`), what the network does after the invocation, and access hints, which only schedule.
