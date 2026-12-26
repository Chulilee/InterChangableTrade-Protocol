# Escrow Module

Holds a buyer's token deposit for a trade until it is released to the seller
(in one shot or across multiple partial lots) or refunded to the buyer.

## Partial Releases & Cumulative Accounting

Trades executed through partial fills (`matching-engine`) or netted batches
(`trade-settlement`) can settle in multiple lots. Each `Escrow` record tracks:

| Field      | Type    | Meaning                                                                |
|------------|---------|------------------------------------------------------------------------|
| `amount`   | `i128`  | Original escrowed deposit locked by `fund`.                            |
| `released` | `i128`  | Cumulative total released to `seller` so far (`0 <= released <= amount`). |
| `state`    | `State` | `Funded` while unreleased balance remains, `Released` once `released == amount`, or `Refunded`. |

### Invariants

1. **No over-release:** Every call to `release_partial(trade_id, amount)` enforces
   `0 < amount <= escrow.amount - escrow.released` with checked arithmetic
   (`Error::InvalidAmount` for `<= 0`, `Error::ExceedsRemaining` for `> remaining`).
   The sum of all releases can never exceed the deposit.
2. **Release-remaining sugar:** `release(trade_id)` transfers `amount - released`
   to the seller, sets `released = amount`, and marks `state = State::Released`.
3. **No refund after release:** `refund(trade_id)` requires `state == State::Funded`
   and `released == 0`. Interleaved refund attempts after a partial release fail
   with `Error::AlreadyPartiallyReleased`; post-release refund attempts fail with
   `Error::NotFunded`.

## Lifecycle

```
fund(trade_id, buyer, seller, token, amount)
  │
  ├── release_partial(trade_id, lot) [0+ times while released < amount]
  │       │
  │       ├── when released == amount ──▶ State::Released
  │       └── release(trade_id) (releases remaining) ──▶ State::Released
  │
  └── refund(trade_id) [only when released == 0] ──▶ State::Refunded
```

## Entry Points

| Function          | Auth        | Description                                                                        |
|-------------------|-------------|------------------------------------------------------------------------------------|
| `fund`            | buyer       | Pull `amount` from `buyer` into contract custody (`released = 0`, `State::Funded`).|
| `release_partial` | buyer       | Transfer `amount` (`0 < amount <= remaining`) to `seller`, increment `released`, transition to `State::Released` if `released == escrow.amount`. |
| `release`         | buyer       | Transfer the remaining `amount - released` to `seller` and set `State::Released`.  |
| `refund`          | seller      | Return untouched deposit (`released == 0`) to `buyer` and set `State::Refunded`.   |
| `get`             | none (view) | Fetch `Escrow` by `trade_id` (including `amount`, `released`, and `state`).        |

## Events

| Event      | Topics                     | Data                                  |
|------------|----------------------------|---------------------------------------|
| `funded`   | `(EVT_FUNDED, trade_id)`   | `Escrow`                              |
| `part_rel` | `(EVT_PARTIAL_RELEASED, trade_id)` | `(trade_id, amount, released_total)` |
| `released` | `(EVT_RELEASED, trade_id)` | `Escrow`                              |
| `refunded` | `(EVT_REFUNDED, trade_id)` | `Escrow`                              |

## Example

```rust
// Buyer locks 1_000 units for trade #7.
client.fund(&7, &buyer, &seller, &token, &1_000);

// Multi-lot settlement: release 300, then 450, then the remaining 250.
let lot1 = client.release_partial(&7, &300); // released=300, state=Funded
let lot2 = client.release_partial(&7, &450); // released=750, state=Funded
let done = client.release(&7);               // released=1000, state=Released
```
