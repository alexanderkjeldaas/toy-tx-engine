import Init

namespace TxEngine

abbrev ClientId := Nat
abbrev TxId := Nat

inductive Operation where
  | deposit (amount : Int)
  | withdrawal (amount : Int)
  | dispute
  | resolve
  | chargeback
  deriving Repr, DecidableEq

structure Transaction where
  client : ClientId
  tx : TxId
  operation : Operation
  deriving Repr, DecidableEq

inductive DepositState where
  | deposited
  | disputed
  | resolved
  | chargedBack
  deriving Repr, DecidableEq

structure DepositRecord where
  client : ClientId
  amount : Int
  state : DepositState
  deriving Repr, DecidableEq

structure State where
  available : Int
  held : Int
  locked : Bool
  deposits : List (TxId × DepositRecord)
  withdrawn : Int
  deriving Repr

def lookupDeposit (tx : TxId) : List (TxId × DepositRecord) → Option DepositRecord
  | [] => none
  | (k, r) :: rest => if k = tx then some r else lookupDeposit tx rest

def setDepositState (tx : TxId) (state : DepositState) :
    List (TxId × DepositRecord) → List (TxId × DepositRecord)
  | [] => []
  | (k, r) :: rest =>
      if k = tx then (k, { r with state := state }) :: rest
      else (k, r) :: setDepositState tx state rest

def sumAmounts : List (TxId × DepositRecord) → Int
  | [] => 0
  | (_, r) :: rest => r.amount + sumAmounts rest

def stateAmount (target : DepositState) : List (TxId × DepositRecord) → Int
  | [] => 0
  | (_, r) :: rest =>
      (if r.state = target then r.amount else 0) + stateAmount target rest

def disputedSum (ds : List (TxId × DepositRecord)) : Int :=
  stateAmount .disputed ds

def chargedBackSum (ds : List (TxId × DepositRecord)) : Int :=
  stateAmount .chargedBack ds

def keysNodup (ds : List (TxId × DepositRecord)) : Prop :=
  (ds.map (fun p => p.1)).Nodup

theorem lookupDeposit_cons_same (tx r rest) :
    lookupDeposit tx ((tx, r) :: rest) = some r := by
  simp [lookupDeposit]

theorem lookupDeposit_cons_other (tx k r rest) (h : k ≠ tx) :
    lookupDeposit tx ((k, r) :: rest) = lookupDeposit tx rest := by
  simp [lookupDeposit, h]

theorem lookupDeposit_none_not_mem (tx ds) (h : lookupDeposit tx ds = none) :
    tx ∉ ds.map (fun p => p.1) := by
  induction ds with
  | nil => simp
  | cons head rest ih =>
      obtain ⟨k, r⟩ := head
      by_cases hk : k = tx
      · subst hk
        simp [lookupDeposit] at h
      · simp [lookupDeposit, hk] at h
        have htail : tx ∉ rest.map (fun p => p.1) := ih h
        intro hmem
        simp only [List.map_cons, List.mem_cons] at hmem
        rcases hmem with hsame | hmem
        · exact hk hsame.symm
        · exact htail hmem

theorem lookupDeposit_none_of_not_mem (tx ds) (h : tx ∉ ds.map (fun p => p.1)) :
    lookupDeposit tx ds = none := by
  induction ds with
  | nil => simp [lookupDeposit]
  | cons head rest ih =>
      obtain ⟨k, r⟩ := head
      by_cases hk : k = tx
      · subst hk
        simp at h
      · simp [lookupDeposit, hk]
        apply ih
        intro hmem
        apply h
        simp only [List.map_cons, List.mem_cons]
        exact Or.inr hmem

theorem stateAmount_setDepositState_none
    (tx : TxId) (newState : DepositState) (target : DepositState)
    (ds : List (TxId × DepositRecord))
    (h : tx ∉ ds.map (fun p => p.1)) :
    stateAmount target (setDepositState tx newState ds) = stateAmount target ds := by
  induction ds with
  | nil => simp [setDepositState, stateAmount]
  | cons head rest ih =>
      obtain ⟨k, r⟩ := head
      by_cases hk : k = tx
      · subst hk
        simp at h
      · simp [setDepositState, hk, stateAmount]
        apply ih
        intro hmem
        apply h
        simp [hmem]

theorem stateAmount_setDepositState
    (tx : TxId) (newState : DepositState) (target : DepositState)
    (ds : List (TxId × DepositRecord)) (r : DepositRecord)
    (hlook : lookupDeposit tx ds = some r) (hnodup : keysNodup ds) :
    stateAmount target (setDepositState tx newState ds)
      = stateAmount target ds
        - (if r.state = target then r.amount else 0)
        + (if newState = target then r.amount else 0) := by
  induction ds with
  | nil => simp [lookupDeposit] at hlook
  | cons head rest ih =>
      obtain ⟨k, r'⟩ := head
      by_cases hk : k = tx
      · subst hk
        simp [lookupDeposit] at hlook
        cases hlook
        have hno : ∀ x, (k, x) ∉ rest := by
          have hp := hnodup
          simp [keysNodup] at hp
          exact hp.1
        have hnotmem : k ∉ rest.map (fun p => p.1) := by
          intro hmem
          rw [List.mem_map] at hmem
          rcases hmem with ⟨p, hp, hpk⟩
          have hpk' : p.1 = k := hpk
          cases p with
          | mk k' r' =>
              simp at hpk'
              subst hpk'
              exact hno r' hp
        simp only [setDepositState, stateAmount, ite_true]
        by_cases hrt : r.state = target <;> by_cases hnt : newState = target <;>
          simp [hrt, hnt, Int.add_comm, Int.add_left_comm, Int.add_sub_assoc]
        all_goals
          generalize hS : stateAmount target rest = S
          omega
      · simp [lookupDeposit, hk] at hlook
        have htail : keysNodup rest := by
          have hp := hnodup
          simp [keysNodup] at hp
          exact hp.2
        have ih' := ih hlook htail
        simp only [setDepositState, hk, ite_false, stateAmount]
        rw [ih']
        by_cases h1 : r'.state = target <;> by_cases h2 : r.state = target <;>
          by_cases h3 : newState = target <;> simp [h1, h2, h3, Int.add_comm, Int.add_left_comm, Int.add_sub_assoc]
        trace_state

end TxEngine

namespace TxEngine

inductive Error where
  | invalidAmount
  | duplicateTx
  | unknownDeposit
  | wrongState
  | insufficientAvailable
  | heldInvariant
  | frozen
  deriving Repr, DecidableEq

def State.empty : State :=
  { available := 0, held := 0, locked := false, deposits := [], withdrawn := 0 }

def positiveDeposits (ds : List (TxId × DepositRecord)) : Prop :=
  ∀ p, p ∈ ds → 0 < p.2.amount

def invariant (s : State) : Prop :=
  keysNodup s.deposits ∧
  positiveDeposits s.deposits ∧
  s.held = disputedSum s.deposits ∧
  s.available + s.held + s.withdrawn + chargedBackSum s.deposits = sumAmounts s.deposits ∧
  (s.locked = true ↔ chargedBackSum s.deposits > 0) ∧
  0 ≤ s.available ∧
  0 ≤ s.held ∧
  0 ≤ s.withdrawn

theorem positiveDeposits_cons {tx r ds} (hr : 0 < r.amount) (h : positiveDeposits ds) :
    positiveDeposits ((tx, r) :: ds) := by
  intro p hp
  simp only [List.mem_cons] at hp
  rcases hp with rfl | hp
  · exact hr
  · exact h p hp

theorem positiveDeposits_tail {tx r ds} (h : positiveDeposits ((tx, r) :: ds)) :
    positiveDeposits ds := by
  intro p hp
  exact h p (by simp [hp])

theorem positiveDeposits_head {tx r ds} (h : positiveDeposits ((tx, r) :: ds)) :
    0 < r.amount := by
  exact h (tx, r) (by simp)

theorem sumAmounts_cons (tx r ds) :
    sumAmounts ((tx, r) :: ds) = r.amount + sumAmounts ds := rfl

theorem sumAmounts_nonneg {ds} (h : positiveDeposits ds) : 0 ≤ sumAmounts ds := by
  induction ds with
  | nil => simp [sumAmounts]
  | cons head rest ih =>
      obtain ⟨k, r⟩ := head
      have hr := positiveDeposits_head (tx := k) (r := r) (ds := rest) h
      have htail := positiveDeposits_tail (tx := k) (r := r) (ds := rest) h
      have ih' := ih htail
      simp only [sumAmounts]
      omega

theorem stateAmount_nonneg {target ds} (h : positiveDeposits ds) :
    0 ≤ stateAmount target ds := by
  induction ds with
  | nil => simp [stateAmount]
  | cons head rest ih =>
      obtain ⟨k, r⟩ := head
      have hr := positiveDeposits_head (tx := k) (r := r) (ds := rest) h
      have htail := positiveDeposits_tail (tx := k) (r := r) (ds := rest) h
      have ih' := ih htail
      simp only [stateAmount]
      by_cases hstate : r.state = target <;> simp [hstate] <;> omega

theorem keysNodup_insert {tx ds r} (h : lookupDeposit tx ds = none) (hnodup : keysNodup ds) :
    keysNodup ((tx, r) :: ds) := by
  have hnotmem := lookupDeposit_none_not_mem tx ds h
  simpa [keysNodup, hnotmem] using hnodup

theorem keys_setDepositState (tx st ds) :
    (setDepositState tx st ds).map (fun p => p.1) = ds.map (fun p => p.1) := by
  induction ds with
  | nil => simp [setDepositState]
  | cons head rest ih =>
      obtain ⟨k, r⟩ := head
      by_cases hk : k = tx
      · subst hk
        simp [setDepositState]
      · simp [setDepositState, hk, ih]

theorem keysNodup_setDepositState (tx st ds) (h : keysNodup ds) :
    keysNodup (setDepositState tx st ds) := by
  simpa [keysNodup, keys_setDepositState] using h

theorem sumAmounts_setDepositState (tx st ds) :
    sumAmounts (setDepositState tx st ds) = sumAmounts ds := by
  induction ds with
  | nil => simp [setDepositState, sumAmounts]
  | cons head rest ih =>
      obtain ⟨k, r⟩ := head
      by_cases hk : k = tx
      · subst hk
        simp [setDepositState, sumAmounts]
      · simp [setDepositState, hk, sumAmounts, ih]

theorem positiveDeposits_setDepositState (tx st ds) (h : positiveDeposits ds) :
    positiveDeposits (setDepositState tx st ds) := by
  induction ds with
  | nil =>
      intro p hp
      simp [setDepositState] at hp
  | cons head rest ih =>
      obtain ⟨k, r⟩ := head
      have hr := positiveDeposits_head (tx := k) (r := r) (ds := rest) h
      have htail := positiveDeposits_tail (tx := k) (r := r) (ds := rest) h
      intro p hp
      by_cases hk : k = tx
      · subst hk
        simp only [setDepositState, ite_true, List.mem_cons] at hp
        rcases hp with hp | hp
        · cases hp
          exact hr
        · exact htail p hp
      · simp only [setDepositState, hk, ite_false, List.mem_cons] at hp
        rcases hp with hp | hp
        · cases hp
          exact hr
        · exact ih htail p hp

end TxEngine

namespace TxEngine

def doDepositUnfrozen (s : State) (client tx : Nat) (amount : Int) : Except Error State :=
  if amount ≤ 0 then
    .error .invalidAmount
  else
    match lookupDeposit tx s.deposits with
    | some _ => .error .duplicateTx
    | none =>
        .ok
          { s with
            available := s.available + amount,
            deposits :=
              (tx, { client := client, amount := amount, state := .deposited }) :: s.deposits }

def doWithdrawUnfrozen (s : State) (amount : Int) : Except Error State :=
  if amount ≤ 0 then
    .error .invalidAmount
  else if amount ≤ s.available then
    .ok { s with available := s.available - amount, withdrawn := s.withdrawn + amount }
  else
    .error .insufficientAvailable

def doDisputeUnfrozen (s : State) (tx : Nat) : Except Error State :=
  match lookupDeposit tx s.deposits with
  | none => .error .unknownDeposit
  | some record =>
      if record.state = .deposited then
        if record.amount ≤ s.available then
          .ok
            { s with
              available := s.available - record.amount,
              held := s.held + record.amount,
              deposits := setDepositState tx .disputed s.deposits }
        else
          .error .insufficientAvailable
      else
        .error .wrongState

def doResolveUnfrozen (s : State) (tx : Nat) : Except Error State :=
  match lookupDeposit tx s.deposits with
  | none => .error .unknownDeposit
  | some record =>
      if record.state = .disputed then
        if record.amount ≤ s.held then
          .ok
            { s with
              available := s.available + record.amount,
              held := s.held - record.amount,
              deposits := setDepositState tx .resolved s.deposits }
        else
          .error .heldInvariant
      else
        .error .wrongState

def doChargebackUnfrozen (s : State) (tx : Nat) : Except Error State :=
  match lookupDeposit tx s.deposits with
  | none => .error .unknownDeposit
  | some record =>
      if record.state = .disputed then
        if record.amount ≤ s.held then
          .ok
            { s with
              held := s.held - record.amount,
              locked := true,
              deposits := setDepositState tx .chargedBack s.deposits }
        else
          .error .heldInvariant
      else
        .error .wrongState

def doDeposit (s : State) (client tx : Nat) (amount : Int) : Except Error State :=
  if s.locked then .error .frozen else doDepositUnfrozen s client tx amount

def doWithdraw (s : State) (amount : Int) : Except Error State :=
  if s.locked then .error .frozen else doWithdrawUnfrozen s amount

def doDispute (s : State) (tx : Nat) : Except Error State :=
  if s.locked then .error .frozen else doDisputeUnfrozen s tx

def doResolve (s : State) (tx : Nat) : Except Error State :=
  if s.locked then .error .frozen else doResolveUnfrozen s tx

def doChargeback (s : State) (tx : Nat) : Except Error State :=
  if s.locked then .error .frozen else doChargebackUnfrozen s tx

def apply (s : State) (transaction : Transaction) : Except Error State :=
  match transaction.operation with
  | .deposit amount => doDeposit s transaction.client transaction.tx amount
  | .withdrawal amount => doWithdraw s amount
  | .dispute => doDispute s transaction.tx
  | .resolve => doResolve s transaction.tx
  | .chargeback => doChargeback s transaction.tx

end TxEngine

namespace TxEngine

theorem doDepositUnfrozen_preserves_invariant
    (s : State) (client tx : Nat) (amount : Int) (s' : State)
    (hinv : invariant s) (h : doDepositUnfrozen s client tx amount = .ok s') :
    invariant s' := by
  unfold doDepositUnfrozen at h
  by_cases hnonpos : amount ≤ 0
  · simp [hnonpos] at h
  · cases hlook : lookupDeposit tx s.deposits with
    | some record =>
        simp [hnonpos, hlook] at h
    | none =>
        simp [hnonpos, hlook] at h
        subst s'
        rcases hinv with ⟨hkeys, hpos, hheld, hcons, hlock, hava, hheldnonneg, hwithdrawn⟩
        refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
        · exact keysNodup_insert (tx := tx) (ds := s.deposits)
            (r := { client := client, amount := amount, state := .deposited }) hlook hkeys
        · exact positiveDeposits_cons (tx := tx)
            (r := { client := client, amount := amount, state := .deposited })
            (ds := s.deposits) (by change 0 < amount; omega) hpos
        · simp [disputedSum, stateAmount, hheld]
        · simp [sumAmounts, stateAmount, chargedBackSum] at hcons ⊢
          rw [← hcons]
          omega
        · simp [chargedBackSum, stateAmount] at hlock ⊢
          exact hlock
        · change 0 ≤ s.available + amount
          omega
        · exact hheldnonneg
        · exact hwithdrawn

end TxEngine

namespace TxEngine

theorem lookupDeposit_mem (tx ds r) (h : lookupDeposit tx ds = some r) :
    (tx, r) ∈ ds := by
  induction ds with
  | nil => simp [lookupDeposit] at h
  | cons head rest ih =>
      obtain ⟨k, r'⟩ := head
      by_cases hk : k = tx
      · subst hk
        simp [lookupDeposit] at h
        subst h
        simp
      · simp [lookupDeposit, hk] at h
        exact List.mem_cons_of_mem _ (ih h)

end TxEngine

namespace TxEngine

theorem doWithdrawUnfrozen_preserves_invariant
    (s : State) (amount : Int) (s' : State)
    (hinv : invariant s) (h : doWithdrawUnfrozen s amount = .ok s') :
    invariant s' := by
  unfold doWithdrawUnfrozen at h
  by_cases hnonpos : amount ≤ 0
  · simp [hnonpos] at h
  · by_cases hle : amount ≤ s.available
    · simp [hnonpos, hle] at h
      subst s'
      rcases hinv with ⟨hkeys, hpos, hheld, hcons, hlock, hava, hheldnonneg, hwithdrawn⟩
      refine ⟨hkeys, hpos, hheld, ?_, hlock, ?_, hheldnonneg, ?_⟩
      · simp at hcons ⊢
        omega
      · change 0 ≤ s.available - amount
        omega
      · change 0 ≤ s.withdrawn + amount
        omega
    · simp [hnonpos, hle] at h

end TxEngine

namespace TxEngine

theorem doDisputeUnfrozen_preserves_invariant
    (s : State) (tx : Nat) (s' : State)
    (hinv : invariant s) (h : doDisputeUnfrozen s tx = .ok s') :
    invariant s' := by
  unfold doDisputeUnfrozen at h
  cases hlook : lookupDeposit tx s.deposits with
  | none => simp [hlook] at h
  | some record =>
      simp [hlook] at h
      by_cases hstate : record.state = .deposited
      · by_cases hle : record.amount ≤ s.available
        · simp [hstate, hle] at h
          subst s'
          rcases hinv with ⟨hkeys, hpos, hheld, hcons, hlock, hava, hheldnonneg, hwithdrawn⟩
          have hmem := lookupDeposit_mem tx s.deposits record hlook
          have hpos_record : 0 < record.amount := hpos (tx, record) hmem
          have hd := stateAmount_setDepositState tx .disputed .disputed s.deposits record hlook hkeys
          have hcb := stateAmount_setDepositState tx .disputed .chargedBack s.deposits record hlook hkeys
          have hsum := sumAmounts_setDepositState tx .disputed s.deposits
          simp [hstate] at hd hcb
          refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
          · exact keysNodup_setDepositState tx .disputed s.deposits hkeys
          · exact positiveDeposits_setDepositState tx .disputed s.deposits hpos
          · simp [disputedSum] at hheld hd ⊢
            rw [hheld, hd]
          · simp [chargedBackSum] at hcons hcb hsum ⊢
            rw [hsum, hcb, ← hcons]
            omega
          · simpa [chargedBackSum, hcb] using hlock
          · change 0 ≤ s.available - record.amount
            omega
          · change 0 ≤ s.held + record.amount
            omega
          · exact hwithdrawn
        · simp [hstate, hle] at h
      · simp [hstate] at h

end TxEngine

namespace TxEngine

theorem doResolveUnfrozen_preserves_invariant
    (s : State) (tx : Nat) (s' : State)
    (hinv : invariant s) (h : doResolveUnfrozen s tx = .ok s') :
    invariant s' := by
  unfold doResolveUnfrozen at h
  cases hlook : lookupDeposit tx s.deposits with
  | none => simp [hlook] at h
  | some record =>
      simp [hlook] at h
      by_cases hstate : record.state = .disputed
      · by_cases hle : record.amount ≤ s.held
        · simp [hstate, hle] at h
          subst s'
          rcases hinv with ⟨hkeys, hpos, hheld, hcons, hlock, hava, hheldnonneg, hwithdrawn⟩
          have hmem := lookupDeposit_mem tx s.deposits record hlook
          have hpos_record : 0 < record.amount := hpos (tx, record) hmem
          have hd := stateAmount_setDepositState tx .resolved .disputed s.deposits record hlook hkeys
          have hcb := stateAmount_setDepositState tx .resolved .chargedBack s.deposits record hlook hkeys
          have hsum := sumAmounts_setDepositState tx .resolved s.deposits
          simp [hstate] at hd hcb
          refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
          · exact keysNodup_setDepositState tx .resolved s.deposits hkeys
          · exact positiveDeposits_setDepositState tx .resolved s.deposits hpos
          · simp [disputedSum] at hheld hd ⊢
            rw [hheld, hd]
          · simp [chargedBackSum] at hcons hcb hsum ⊢
            rw [hsum, hcb, ← hcons]
            omega
          · simpa [chargedBackSum, hcb] using hlock
          · change 0 ≤ s.available + record.amount
            omega
          · change 0 ≤ s.held - record.amount
            omega
          · exact hwithdrawn
        · simp [hstate, hle] at h
      · simp [hstate] at h

end TxEngine

namespace TxEngine

theorem doChargebackUnfrozen_preserves_invariant
    (s : State) (tx : Nat) (s' : State)
    (hinv : invariant s) (h : doChargebackUnfrozen s tx = .ok s') :
    invariant s' := by
  unfold doChargebackUnfrozen at h
  cases hlook : lookupDeposit tx s.deposits with
  | none => simp [hlook] at h
  | some record =>
      simp [hlook] at h
      by_cases hstate : record.state = .disputed
      · by_cases hle : record.amount ≤ s.held
        · simp [hstate, hle] at h
          subst s'
          rcases hinv with ⟨hkeys, hpos, hheld, hcons, hlock, hava, hheldnonneg, hwithdrawn⟩
          have hmem := lookupDeposit_mem tx s.deposits record hlook
          have hpos_record : 0 < record.amount := hpos (tx, record) hmem
          have hd := stateAmount_setDepositState tx .chargedBack .disputed s.deposits record hlook hkeys
          have hcb := stateAmount_setDepositState tx .chargedBack .chargedBack s.deposits record hlook hkeys
          have hsum := sumAmounts_setDepositState tx .chargedBack s.deposits
          simp [hstate] at hd hcb
          refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
          · exact keysNodup_setDepositState tx .chargedBack s.deposits hkeys
          · exact positiveDeposits_setDepositState tx .chargedBack s.deposits hpos
          · simp [disputedSum] at hheld hd ⊢
            rw [hheld, hd]
          · simp [chargedBackSum] at hcons hcb hsum ⊢
            rw [hsum, hcb, ← hcons]
            omega
          · simp [chargedBackSum] at hcb ⊢
            rw [hcb]
            have hcharged_nonneg : 0 ≤ stateAmount .chargedBack s.deposits :=
              stateAmount_nonneg (target := .chargedBack) hpos
            omega
          · exact hava
          · change 0 ≤ s.held - record.amount
            omega
          · exact hwithdrawn
        · simp [hstate, hle] at h
      · simp [hstate] at h

end TxEngine

namespace TxEngine

-- The empty account satisfies all reducer invariants.
theorem empty_invariant : invariant State.empty := by
  simp [invariant, State.empty, keysNodup, positiveDeposits, disputedSum,
    chargedBackSum, sumAmounts, stateAmount]

-- A successful deposit preserves the account invariant.
theorem doDeposit_preserves_invariant
    (s : State) (client tx : Nat) (amount : Int) (s' : State)
    (hinv : invariant s) (h : doDeposit s client tx amount = .ok s') :
    invariant s' := by
  unfold doDeposit at h
  by_cases hlock : s.locked
  · simp [hlock] at h
  · simp [hlock] at h
    exact doDepositUnfrozen_preserves_invariant s client tx amount s' hinv h

-- A successful withdrawal preserves the account invariant.
theorem doWithdraw_preserves_invariant
    (s : State) (amount : Int) (s' : State)
    (hinv : invariant s) (h : doWithdraw s amount = .ok s') :
    invariant s' := by
  unfold doWithdraw at h
  by_cases hlock : s.locked
  · simp [hlock] at h
  · simp [hlock] at h
    exact doWithdrawUnfrozen_preserves_invariant s amount s' hinv h

-- A successful dispute preserves the account invariant.
theorem doDispute_preserves_invariant
    (s : State) (tx : Nat) (s' : State)
    (hinv : invariant s) (h : doDispute s tx = .ok s') :
    invariant s' := by
  unfold doDispute at h
  by_cases hlock : s.locked
  · simp [hlock] at h
  · simp [hlock] at h
    exact doDisputeUnfrozen_preserves_invariant s tx s' hinv h

-- A successful resolve preserves the account invariant.
theorem doResolve_preserves_invariant
    (s : State) (tx : Nat) (s' : State)
    (hinv : invariant s) (h : doResolve s tx = .ok s') :
    invariant s' := by
  unfold doResolve at h
  by_cases hlock : s.locked
  · simp [hlock] at h
  · simp [hlock] at h
    exact doResolveUnfrozen_preserves_invariant s tx s' hinv h

-- A successful chargeback preserves the account invariant.
theorem doChargeback_preserves_invariant
    (s : State) (tx : Nat) (s' : State)
    (hinv : invariant s) (h : doChargeback s tx = .ok s') :
    invariant s' := by
  unfold doChargeback at h
  by_cases hlock : s.locked
  · simp [hlock] at h
  · simp [hlock] at h
    exact doChargebackUnfrozen_preserves_invariant s tx s' hinv h

-- Any successful operation preserves the account invariant.
theorem apply_preserves_invariant
    (s : State) (tr : Transaction) (s' : State)
    (hinv : invariant s) (h : apply s tr = .ok s') :
    invariant s' := by
  cases htr : tr.operation with
  | deposit amount =>
      have h' : doDeposit s tr.client tr.tx amount = .ok s' := by
        simpa [apply, htr] using h
      exact doDeposit_preserves_invariant s tr.client tr.tx amount s' hinv h'
  | withdrawal amount =>
      have h' : doWithdraw s amount = .ok s' := by
        simpa [apply, htr] using h
      exact doWithdraw_preserves_invariant s amount s' hinv h'
  | dispute =>
      have h' : doDispute s tr.tx = .ok s' := by
        simpa [apply, htr] using h
      exact doDispute_preserves_invariant s tr.tx s' hinv h'
  | resolve =>
      have h' : doResolve s tr.tx = .ok s' := by
        simpa [apply, htr] using h
      exact doResolve_preserves_invariant s tr.tx s' hinv h'
  | chargeback =>
      have h' : doChargeback s tr.tx = .ok s' := by
        simpa [apply, htr] using h
      exact doChargeback_preserves_invariant s tr.tx s' hinv h'

def process (s : State) : List Transaction → Except Error State
  | [] => .ok s
  | tr :: rest =>
      match apply s tr with
      | .error error => .error error
      | .ok s' => process s' rest

-- A successful transaction prefix preserves the account invariant.
theorem process_preserves_invariant
    (s : State) (txs : List Transaction) (s' : State)
    (hinv : invariant s) (h : process s txs = .ok s') :
    invariant s' := by
  induction txs generalizing s with
  | nil =>
      simp [process] at h
      subst s'
      exact hinv
  | cons tr rest ih =>
      simp only [process] at h
      cases happly : apply s tr with
      | error error => simp [happly] at h
      | ok s'' =>
          simp [happly] at h
          exact ih s'' (apply_preserves_invariant s tr s'' hinv happly) h

-- Every operation on a frozen account returns an error.
theorem apply_frozen_error
    (s : State) (tr : Transaction) (h : s.locked = true) :
    ∃ error, apply s tr = .error error := by
  cases htr : tr.operation <;>
    simp [apply, htr, doDeposit, doWithdraw, doDispute, doResolve, doChargeback, h]

def total (s : State) : Int :=
  s.available + s.held

-- The derived total is exactly available plus held.
theorem total_eq_available_add_held (s : State) :
    total s = s.available + s.held := rfl

-- Cumulative withdrawals never exceed total deposits.
theorem invariant_no_over_withdraw (s : State) (h : invariant s) :
    s.withdrawn ≤ sumAmounts s.deposits := by
  rcases h with ⟨_, hpos, _, hcons, _, hava, hheldnonneg, hwithdrawn⟩
  have hcharged : 0 ≤ stateAmount .chargedBack s.deposits :=
    stateAmount_nonneg (target := .chargedBack) hpos
  simp [chargedBackSum] at hcons hcharged
  omega

-- A charged-back deposit forces the account to be locked.
theorem invariant_chargeback_locked (s : State) (h : invariant s) :
    chargedBackSum s.deposits > 0 → s.locked = true := by
  rcases h with ⟨_, _, _, _, hlock, _, _, _⟩
  intro hcb
  exact hlock.mpr hcb

-- No transaction prefix can withdraw more than was deposited.
theorem process_no_over_withdraw
    (s : State) (txs : List Transaction) (s' : State)
    (hinv : invariant s) (h : process s txs = .ok s') :
    s'.withdrawn ≤ sumAmounts s'.deposits :=
  invariant_no_over_withdraw s' (process_preserves_invariant s txs s' hinv h)

-- Any charged-back state produced by processing is locked.
theorem process_chargeback_locked
    (s : State) (txs : List Transaction) (s' : State)
    (hinv : invariant s) (h : process s txs = .ok s')
    (hcb : chargedBackSum s'.deposits > 0) :
    s'.locked = true :=
  invariant_chargeback_locked s' (process_preserves_invariant s txs s' hinv h) hcb

end TxEngine
