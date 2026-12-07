# tx-engine

A toy, sharded transaction processor in Rust/Tokio.

It reads `type,client,tx,amount` CSV rows, validates them into typed
`Transaction`s, and reduces them into per-client `Account`s. The reducer state
is sharded by client through a generic, recursive map-reduce with explicit
resource accounting, freeze/thaw, disk spill, and promotion into a child
map-reduce.

## Run

```sh
cargo run -- --budget 10000 input.csv
cat input.csv | cargo run -- --budget 10000
```

`--budget 0` forces aggressive freezing and exercises the spill/promotion path.
Accounts are written to stdout; row-level and business errors go to stderr.

Example:

```csv
type, client, tx, amount
deposit, 1, 1, 1.0
deposit, 2, 2, 2.0
deposit, 1, 3, 2.0
withdrawal, 1, 4, 1.5
withdrawal, 2, 5, 3.0
```

The second withdrawal is larger than client 2's available balance, so it is
reported as an error; the account remains at 2. The account output uses minimal
decimal notation:

```csv
client,available,held,total,locked
1,1.5,0,1.5,false
2,2,0,2,false
```

### Golden example

`transactions.csv` is a valid end-to-end example covering deposits,
withdrawals, disputes, resolves, and a chargeback freeze. Its expected account
output is `accounts-golden.csv`.

```sh
cargo run -- transactions.csv > accounts.csv
diff -q accounts.csv accounts-golden.csv && echo "OK" || echo "FAILED"
```

`accounts.csv` is generated output and is ignored by git.

## Domain

```rust
struct Transaction {
    client: ClientId, // u16
    tx: TxId,         // u32
    operation: Operation,
}

enum Operation {
    Deposit(PositiveAmount4),
    Withdrawal(PositiveAmount4),
    Dispute,
    Resolve,
    Chargeback,
}

struct Account {
    client: ClientId,
    available: Amount4,
    held: Amount4,
    locked: bool,
}
```

`Amount4` and `PositiveAmount4` wrap `rust_decimal::Decimal` and enforce
non-negative/positive values with at most four fractional digits. Input accepts
up to four fractional digits; account output uses minimal decimal notation
(`2`, `1.5`, `0`).

A disputable deposit is kept as:

```rust
struct DepositRecord {
    client: ClientId,
    amount: PositiveAmount4,
    state: DepositState, // Deposited, Disputed, Resolved, ChargedBack
}
```

Transitions:

```text
Deposited --Dispute--> Disputed --Resolve--> Resolved
                           |
                           +--Chargeback--> ChargedBack + account locked
```

Deposits must be retained because a `dispute`, `resolve`, or `chargeback` row
carries only the client and tx id: the reducer needs the original deposit amount
and lifecycle state to move funds, reject wrong-state operations, and report
precise errors. Terminal records are kept too, so a later operation can say
“already resolved/charged back” rather than “unknown”, and so a reducer’s state
only grows. The number of retained deposit records is the dominant growing
memory cost, so one deposit record is one resource unit:
`used = deposits.len()`. This is why reducer state can grow and why the
map-reduce needs freeze/spill and promotion.

### Assumptions

- A deposit row is a **request to deposit**, and a withdrawal row is a
  **request to withdraw**. A reported balance reflects only accepted requests;
  a failed row does not mean the operation happened externally.
- A chargeback immediately **freezes** the account. Frozen means immutable:
  every later deposit, withdrawal, dispute, resolve, or chargeback is rejected,
  and the frozen account's reported balances do not reflect any of those
  rejected operations.
- A dispute that would make `available` negative is an error and leaves the
  account unchanged.
- A missing deposit and a deposit belonging to another client are both reported
  as `UnknownDepositOrWrongClient`. A cross-shard client mismatch is
  indistinguishable from an unknown transaction without a global tx directory.
- Tx ids are assumed globally unique, but global duplicate detection is not
  attempted. Duplicate checks are per client, so sharding and promotion do not
  change validation or account output for the same input. A same-client
  duplicate is reported; a cross-client collision is not rejected.
- An amount is bounded to what fits in `u64` ten-thousandths (roughly
  `1.844e15`). Larger amounts are row-level errors rather than reducer panics.
- Errors from a reducer are buffered until that reducer is a leaf that actually
  finishes. If it is promoted, the child map-reduce replays the shard history
  and reports the errors exactly once.

> **Frozen account warning:** after the last chargeback, the account is
> immutable. Deposits, withdrawals, disputes, resolves, and chargebacks for that
> account are rejected and are not reflected in the reported balances. External
> systems must reconcile those rejected operations; the engine will not apply
> them retroactively.

## Architecture diagrams

The diagrams are intentionally composable: each zoom shows one component and
draws the surrounding system as `...`.

### Overall pipeline

```text
CSV
 │
 ▼
┌──────────┐   errors   ┌───────────┐
│  Mapper  ├───────────►│ ErrorSink │
└────┬─────┘            └───────────┘
     │ Transaction
     ▼
┌──────────────────────────── MapReduce ────────────────────────────┐
│  Router ──► shard data channels ──► ManagedReducer[0..N]          │
│                                      │                            │
│                                      └──► AccountReducer / child  │
│  Scheduler ◄── watch::Usage ─────────┘       MapReduce            │
│      │                                                            │
│      └── control: Freeze / Thaw / Shutdown                        │
└───────────────────────────────┬───────────────────────────────────┘
                                │ accounts
                                ▼
                       AccountCollector ──► sorted CSV
```

### MapReduce zoom

```text
                     input items
                          │
                    ┌─────▼─────┐
                    │  Router   │
                    └──┬──┬──┬──┘
           shard 0     │  │  │     shard N
                       ▼  ▼  ▼
              ┌────────────────────────┐
              │ ManagedReducer[0..N]   │
              └───────────┬────────────┘
                          │ usage watch
              ┌───────────▼────────────┐
              │       Scheduler        │
              │ budget + ResourcePolicy│
              └───────────┬────────────┘
                          │ freeze / thaw
                          ▼
                         ...
```

### Router zoom

```text
... MapReduce ...
      │ item
      ▼
┌──────────────────┐
│ parent Router    │  route(key) = current bit window
└───┬────┬────┬────┘
    │    │    └──────────────► shard N ──► ...
    │    └───────────────────► ...
    ▼
┌──────────────────────────────┐
│ child Router                 │
│ asserts ancestor bits        │
│ routes the next bit window   │
└──────────────┬───────────────┘
               ▼
             ... ManagedReducer ...
```

### Scheduler zoom

```text
... ManagedReducers ...                 ... Router ...
        │ watch::Usage
        ▼
┌──────────────── Scheduler ─────────────────┐
│ active usage / budget / freeze-in-flight   │
│ ResourcePolicy::choose_eviction            │
│ ResourcePolicy::choose_admission           │
└───────┬────────────────────────┬───────────┘
        │ Freeze / Thaw          │ Promote
        ▼                        ▼
  ... ManagedReducer ...    child MapReduce
```

### ManagedReducer zoom

```text
... Scheduler ...                       ... Router ...
       │ control                              │ data
       ▼                                      ▼
┌────────────────── ManagedReducer ───────────────────┐
│ active:  item ──► inner.apply                        │
│ frozen:  item ──► spill log ──► disk                 │
│ freeze:  inner.snapshot ──► disk                     │
│ thaw:    disk ──► restore ──► replay spill log       │
│ usage:   watch::Usage ──► ...                        │
└───────────────────────────┬──────────────────────────┘
                            ▼
                    AccountReducer
                    or child MapReduce
```

### AccountReducer zoom

```text
... ManagedReducer ...
          │ Transaction
          ▼
┌──────────────── AccountReducer ─────────────────┐
│ accounts: client ──► Account                    │
│ deposits: (client, tx) ──► DepositRecord        │
│                                                  │
│ Deposit / Withdrawal / Dispute / Resolve /       │
│ Chargeback                                       │
└─────────────────────────┬────────────────────────┘
                          ▼
                  Accounts / errors
                          ...
```

The data path inside one map-reduce level is:

```text
Router -> per-shard data channel -> ManagedReducer -> AccountReducer
```

Promotion replaces the leaf reducer with a child map-reduce:

```text
ManagedReducer -> child MapReduce -> child Router -> ... -> AccountReducer
```

## Generic engine

- `Router<I>` maps an item to a shard and can refine itself with
  `child(shard)`. `BitWindowRouter` consumes successive bit windows of a
  `ShardKey` and asserts the bits consumed by its ancestors. The outer router
  uses `[12, 4]` bits for `u16` client ids.
- `Reducer` is a synchronous business state machine: `apply`, `used`,
  `cost_hint`, `snapshot`, `restore`, `finish`.
- `ManagedReducer` is the async protocol adapter: it consumes data and control
  channels, reports `Usage { used, wanted }` through a watch channel, snapshots
  on freeze, spills while frozen, and replays on thaw.
- `MapReduce` owns the router, reducer pool, budget, and scheduler. The
  scheduler freezes the largest active reducer when total usage exceeds budget.
- `ResourcePolicy` owns global decisions: eviction and admission. The default
  `LargestFirstTakeAll` freezes the largest reducer and, at end of stream, thaws
  the smallest frozen reducer that fits.
- A frozen reducer reports `wanted = snapshot_usage + spilled_deposit_ops`.
  Admitting it reserves that amount. If `wanted` exceeds the whole budget, the
  reducer is promoted: a child `MapReduce` is created with
  `router.child(shard)`, the parent budget, and the shard's append-only history
  log is replayed into it. If no child router exists (a single hot client), the
  reducer is thawed over budget as a fallback.

Thawing currently happens at end of stream. The managed reducer can already
thaw while data is flowing, but the scheduler does not do that yet.

## Layout

```text
src/domain.rs           domain module root
src/domain/             ids, amounts, operations, accounts, deposit records
src/accounts.rs         AccountReducer + business state machine
src/mapper.rs           CSV -> Transaction validation
src/engine.rs           engine module root
src/engine/router.rs    recursive bit-window router
src/engine/resource.rs  Resources/Usage/ResourcePolicy
src/engine/reducer.rs   business reducer contract
src/engine/managed.rs   async reducer wrapper, spill/thaw protocol
src/engine/mapreduce.rs scheduler, sharding, promotion
src/main.rs             CLI and CSV output
tests/integration.rs    end-to-end sharding/freeze/thaw/promotion tests
tests/properties.rs     budget and router-schedule invariance properties
proofs/                 Lean 4 reducer, router, and map-reduce proofs
```

Property tests live next to the code they cover (`src/*/proptests.rs`), with
additional engine-level properties in `tests/properties.rs`.

## Formal proofs

A Lean 4 model and proof suite lives in [`proofs/`](proofs/README.md). It models
the account reducer, the recursive router, and the map-reduce completion plan,
and proves the balance invariants, no-over-withdrawal, chargeback-locks, router
window properties, and per-client sharding equivalence. Build it with:

```sh
cd proofs
nix shell nixpkgs#lean4 --command lake build
```
