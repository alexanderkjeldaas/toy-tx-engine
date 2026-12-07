import Init

namespace TxEngine

structure Router where
  offset : Nat
  width : Nat
  nextWidth : Nat
  expected : Nat
  deriving Repr

def inDomain (r : Router) (key : Nat) : Prop :=
  key % 2 ^ r.offset = r.expected

def route (r : Router) (key : Nat) : Option Nat :=
  if key % 2 ^ r.offset = r.expected then
    some ((key / 2 ^ r.offset) % 2 ^ r.width)
  else
    none

def child (r : Router) (shard : Nat) : Router :=
  { offset := r.offset + r.width,
    width := r.nextWidth,
    nextWidth := r.nextWidth,
    expected := r.expected + shard * 2 ^ r.offset }

-- A routed shard always fits within the current bit window.
theorem route_lt (r : Router) (key shard : Nat) (h : route r key = some shard) :
    shard < 2 ^ r.width := by
  by_cases hdom : key % 2 ^ r.offset = r.expected
  · simp [route, hdom] at h
    rw [← h]
    exact Nat.mod_lt _ (Nat.two_pow_pos r.width)
  · simp [route, hdom] at h

-- A successful route satisfies the router low-bit domain assertion.
theorem route_domain (r : Router) (key shard : Nat) (h : route r key = some shard) :
    inDomain r key := by
  by_cases hdom : key % 2 ^ r.offset = r.expected
  · exact hdom
  · simp [route, hdom] at h

theorem child_offset (r : Router) (shard : Nat) :
    (child r shard).offset = r.offset + r.width := rfl

-- The child router asserts the parent shard bits.
theorem child_expected (r : Router) (shard : Nat) :
    (child r shard).expected = r.expected + shard * 2 ^ r.offset := rfl

-- Two adjacent bit windows reconstruct the covered low key bits.
theorem mod_window (o w key : Nat) :
    key % (2 ^ (o + w)) =
      key % 2 ^ o + 2 ^ o * ((key / 2 ^ o) % 2 ^ w) := by
  rw [Nat.pow_add]
  let r := key % 2 ^ o
  let k := key / 2 ^ o
  let s := k % 2 ^ w
  have hkey : r + 2 ^ o * k = key := Nat.mod_add_div key (2 ^ o)
  have hk : s + 2 ^ w * (k / 2 ^ w) = k := Nat.mod_add_div k (2 ^ w)
  have hs : s < 2 ^ w := Nat.mod_lt _ (Nat.two_pow_pos w)
  have hr : r < 2 ^ o := Nat.mod_lt _ (Nat.two_pow_pos o)
  have hA : r + 2 ^ o * s < 2 ^ o * 2 ^ w := by
    have hs1 : s + 1 ≤ 2 ^ w := Nat.succ_le_of_lt hs
    have hmul : 2 ^ o * (s + 1) ≤ 2 ^ o * 2 ^ w :=
      Nat.mul_le_mul_left _ hs1
    have hr' : r + 2 ^ o * s < 2 ^ o * (s + 1) := by
      rw [Nat.mul_succ]
      omega
    exact Nat.lt_of_lt_of_le hr' hmul
  have hdecomp :
      r + 2 ^ o * (s + 2 ^ w * (k / 2 ^ w)) =
        (r + 2 ^ o * s) + (2 ^ o * 2 ^ w) * (k / 2 ^ w) := by
    rw [Nat.mul_add, Nat.mul_assoc, Nat.add_assoc]
  calc
    key % (2 ^ o * 2 ^ w)
        = (r + 2 ^ o * k) % (2 ^ o * 2 ^ w) := by rw [hkey]
    _ = (r + 2 ^ o * (s + 2 ^ w * (k / 2 ^ w))) % (2 ^ o * 2 ^ w) := by rw [hk]
    _ = ((r + 2 ^ o * s) + (2 ^ o * 2 ^ w) * (k / 2 ^ w)) % (2 ^ o * 2 ^ w) := by rw [hdecomp]
    _ = (r + 2 ^ o * s) % (2 ^ o * 2 ^ w) := by
      rw [Nat.add_mul_mod_self_left]
    _ = r + 2 ^ o * s := by
      rw [Nat.mod_eq_of_lt hA]

-- A child router accepts the parent key and routes the next window.
theorem child_accepts_parent
    (r : Router) (key shard : Nat) (h : route r key = some shard) :
    route (child r shard) key =
      some ((key / 2 ^ (r.offset + r.width)) % 2 ^ r.nextWidth) := by
  have hdom : key % 2 ^ r.offset = r.expected := route_domain r key shard h
  have hshard : (key / 2 ^ r.offset) % 2 ^ r.width = shard := by
    by_cases hd : key % 2 ^ r.offset = r.expected
    · simp [route, hd] at h
      exact h
    · exact False.elim (hd hdom)
  have hchildDom : inDomain (child r shard) key := by
    unfold inDomain child
    rw [mod_window r.offset r.width key, hdom, hshard, Nat.mul_comm]
  unfold route
  rw [ite_eq_left]
  · rfl
  · exact hchildDom


end TxEngine
