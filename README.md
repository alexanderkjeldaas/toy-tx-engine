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
type,client,tx,amount
deposit,1,1,100.00
withdrawal,1,2,30.00
dispute,1,1
resolve,1,1
```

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
non-negative/positive values with at most four fractional digits. CSV output is
always rendered with four fractional digits.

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

Terminal records are retained. This gives precise errors for later
resolve/chargeback/dispute attempts and keeps reducer resource usage monotonic.
The deposit registry is the resource unit: `used = deposits.len()`.

### Assumptions

- A locked account rejects deposits, withdrawals, and new disputes, but
  resolve/chargeback of an already-disputed deposit is still allowed so held
  funds can unwind.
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

## Pipeline

```text
CSV
 |
 v
Mapper (parse + row invariants)
 |
 +--> ErrorSink
 |
 v
MapReduce
 +-- Router
 +-- Scheduler (budget, active usage, ResourcePolicy)
 +-- ManagedReducer[0..N]
       +-- Active | Frozen + spill log
       +-- watch::Usage --> Scheduler
       +-- control <------ Scheduler
       +-- inner:
             AccountReducer
             or child MapReduce (promotion)
 |
 v
AccountCollector --> sorted CSV
```

Data path inside one level:

```text
Router -> per-shard data channel -> ManagedReducer -> AccountReducer
```

Promotion path:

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
```

Property tests live next to the code they cover (`src/accounts/proptests.rs`,
`src/domain/amount/proptests.rs`, and `src/engine/router/proptests.rs`).
