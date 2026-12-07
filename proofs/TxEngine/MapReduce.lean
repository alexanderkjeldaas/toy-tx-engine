import TxEngine.Account

namespace TxEngine

def run (s : State) : List Transaction → State × List Error
  | [] => (s, [])
  | tr :: rest =>
      match apply s tr with
      | .ok s' => run s' rest
      | .error e =>
          let result := run s rest
          (result.1, e :: result.2)

-- Once frozen, processing any transaction list leaves the account unchanged.
theorem run_frozen
    (s : State) (txs : List Transaction) (h : s.locked = true) :
    (run s txs).1 = s := by
  induction txs generalizing s with
  | nil => simp [run]
  | cons tr rest ih =>
      simp only [run]
      obtain ⟨error, herror⟩ := apply_frozen_error s tr h
      simp [herror]
      exact ih s h

-- Processing a list, including rejected operations, preserves the invariant.
theorem run_preserves_invariant
    (s : State) (txs : List Transaction) (result : State × List Error)
    (hinv : invariant s) (h : run s txs = result) :
    invariant result.1 := by
  induction txs generalizing s result with
  | nil =>
      simp [run] at h
      rw [← h]
      exact hinv
  | cons tr rest ih =>
      simp only [run] at h
      cases happly : apply s tr with
      | error error =>
          simp [happly] at h
          cases result with
          | mk sResult errorsResult =>
              injection h with hstate _herrors
              have ih' := ih s (run s rest) hinv rfl
              rw [hstate] at ih'
              exact ih'
      | ok s'' =>
          simp [happly] at h
          exact ih s'' result (apply_preserves_invariant s tr s'' hinv happly) h

-- Processing a list never withdraws more than was deposited.
theorem run_no_over_withdraw
    (s : State) (txs : List Transaction) (s' : State) (errors : List Error)
    (hinv : invariant s) (h : run s txs = (s', errors)) :
    s'.withdrawn ≤ sumAmounts s'.deposits :=
  invariant_no_over_withdraw s' (run_preserves_invariant s txs (s', errors) hinv h)

-- Any charged-back result produced by processing is locked.
theorem run_chargeback_locked
    (s : State) (txs : List Transaction) (s' : State) (errors : List Error)
    (hinv : invariant s) (h : run s txs = (s', errors))
    (hcb : chargedBackSum s'.deposits > 0) :
    s'.locked = true :=
  invariant_chargeback_locked s' (run_preserves_invariant s txs (s', errors) hinv h) hcb

def txFor (c : ClientId) (txs : List Transaction) : List Transaction :=
  txs.filter (fun tr => tr.client = c)

def runClient (c : ClientId) (txs : List Transaction) : State :=
  (run State.empty (txFor c txs)).1

-- Every per-client reduction satisfies the account invariant.
theorem runClient_invariant (c : ClientId) (txs : List Transaction) :
    invariant (runClient c txs) := by
  unfold runClient
  exact run_preserves_invariant State.empty (txFor c txs) (run State.empty (txFor c txs))
    empty_invariant rfl

def clientSize (c : ClientId) (txs : List Transaction) : Nat :=
  (runClient c txs).deposits.length

def runClients (budget : Nat) (txs : List Transaction) :
    List ClientId → Option (List (ClientId × State))
  | [] => some []
  | c :: rest =>
      let s := runClient c txs
      if s.deposits.length ≤ budget then
        match runClients budget txs rest with
        | some results => some ((c, s) :: results)
        | none => none
      else none

-- A budget fitting each client state suffices to process every client.
theorem runClients_complete
    (budget : Nat) (txs : List Transaction) (clients : List ClientId)
    (hfit : ∀ c, c ∈ clients → clientSize c txs ≤ budget) :
    ∃ results, runClients budget txs clients = some results ∧
      results.map Prod.fst = clients ∧
      ∀ pair, pair ∈ results → invariant pair.2 := by
  induction clients with
  | nil => simp [runClients]
  | cons c rest ih =>
      have hc : clientSize c txs ≤ budget := hfit c (by simp)
      have hc' : (runClient c txs).deposits.length ≤ budget := by
        simpa [clientSize] using hc
      have hrest : ∀ c', c' ∈ rest → clientSize c' txs ≤ budget := by
        intro c' hc'
        exact hfit c' (by simp [hc'])
      obtain ⟨results, hresults, hnames, hinvs⟩ := ih hrest
      refine ⟨(c, runClient c txs) :: results, ?_, ?_, ?_⟩
      · simp [runClients, hc', hresults]
      · simp [hnames]
      · intro pair hp
        simp only [List.mem_cons] at hp
        rcases hp with rfl | hp
        · exact runClient_invariant c txs
        · exact hinvs pair hp

-- Routing to a shard then filtering by client recovers that client list.
theorem filter_shard_filter_client
    (shardOf : ClientId → Nat) (c : ClientId) (shard : Nat)
    (hshard : shardOf c = shard) (txs : List Transaction) :
    (txs.filter (fun tr => shardOf tr.client = shard)).filter
        (fun tr => tr.client = c) =
      txs.filter (fun tr => tr.client = c) := by
  induction txs with
  | nil => simp
  | cons tr rest ih =>
      rw [List.filter_filter]
      apply List.filter_congr
      intro tr _hmem
      by_cases hclient : tr.client = c
      · simp [hclient, hshard]
      · simp [hclient]

def runClientFromShard
    (shardOf : ClientId → Nat) (shard : Nat) (c : ClientId)
    (txs : List Transaction) : State :=
  runClient c (txs.filter (fun tr => shardOf tr.client = shard))

-- Sharding does not change a client result.
theorem runClient_from_shard_eq
    (shardOf : ClientId → Nat) (shard : Nat) (c : ClientId)
    (hshard : shardOf c = shard) (txs : List Transaction) :
    runClientFromShard shardOf shard c txs = runClient c txs := by
  unfold runClientFromShard runClient txFor
  rw [filter_shard_filter_client shardOf c shard hshard]

end TxEngine
