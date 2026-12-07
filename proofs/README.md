# Lean 4 proofs

This directory contains a small Lean 4 model of the transaction engine. It is
deliberately close to the Rust layout so the two can be cross-checked.

```sh
nix shell nixpkgs#lean4 --command lake build
```

The proof model uses `Int` amounts in ten-thousandths. Rust uses `Amount4`
(also ten-thousandths) with a `u64` bound; arithmetic overflow is therefore not
modeled here.

## Mapping to Rust

| Rust | Lean |
|---|---|
| `src/domain` | `TxEngine/Account.lean`, domain definitions at the top |
| `src/accounts.rs` | `TxEngine/Account.lean`, `State`, `apply` (frozen guard plus dispatch), the `do*` operation bodies, and `run` |
| `src/engine/router.rs` | `TxEngine/Router.lean`, `Router`, `route`, `child` |
| `src/engine/mapreduce.rs` | `TxEngine/MapReduce.lean`, `run`, `runClient`, `runClients`, sharding theorems |

The Lean account model is per client. The Rust `AccountReducer` owns a map of
clients in a shard. The Lean state carries a proof-only `withdrawn` measure;
Rust derives the equivalent information from its transaction history.

## Theorems

Reducer invariants:

- `total_eq_available_add_held`: `total s = s.available + s.held`.
- `run_preserves_invariant`: processing a transaction list preserves the
  account invariant, including errors (errors leave the state unchanged).
- `apply_frozen_error`: every operation on a frozen account returns an error.
- `run_frozen`: after an account is frozen, processing any transaction list
  leaves its state unchanged. This is the lock-monotonicity/immutability proof.
- `invariant_no_over_withdraw`, `run_no_over_withdraw`: cumulative withdrawals
  never exceed deposits.
- `invariant_chargeback_locked`, `run_chargeback_locked`: any state containing
  a charged-back deposit is marked locked.
- `apply` centralizes the frozen guard; `doDeposit`, `doWithdraw`,
  `doDispute`, `doResolve`, and `doChargeback` are the unfrozen operation
  bodies, matching the Rust methods after the guard has been checked.
- `invariant` also contains `held = disputedSum deposits` and a conservation
  equation:
  `available + held + withdrawn + chargedBackSum = sumAmounts`.

Router:

- `route_lt`: a routed shard fits its window.
- `route_domain`: a successful route satisfies the router's low-bit domain.
- `mod_window`: reconstructs a key from two adjacent bit windows.
- `child_accepts_parent`: a child router accepts the parent key and routes the
  next window, which is the proof counterpart of the Rust child assertion.

Map-reduce:

- `runClient_invariant`: every client reduced after arbitrary errors still
  satisfies the account invariant.
- `runClient_from_shard_eq`: routing transactions through the client's shard
  does not change that client's result.
- `runClients_complete`: for any memory budget that can hold each individual
  client state, the sequential per-client plan completes, returns the expected
  client names, and preserves every client invariant.

`runClients` is the abstract scheduler plan for the resource theorem: it
processes one client at a time, treats all other client states as spilled to
unbounded storage, and only requires the current client state to fit the
budget. This matches the property that the map-reduce can isolate a client even
when an outer shard does not fit. It does not model Tokio task scheduling or
the physical spill files; those are covered by the Rust integration and
property tests.

## Current limits

- The Lean model assumes every transaction for a client can be processed in
  order and that a client state fits the budget. A single client whose state
  cannot fit is the Rust over-budget fallback and is outside the theorem.
- Frozen accounts reject every later transaction; those transactions are not
  reflected in the model state, matching the Rust engine.
- The lean model does not model decimal formatting, CSV parsing, or the
  asynchronous freeze/thaw protocol.
