# Governance Module

Manages on-chain protocol governance proposals, voting, timelocked queuing, and
parameter execution for the InterChangableTrade protocol.

## Proposal Descriptions & Off-Chain Text Flow

Soroban `Symbol` values are capped at 32 bytes and restricted to a narrow ASCII
alphabet, which is unsuitable for human-readable governance proposals. To give
voters full, verifiable context without bloating ledger storage, proposals
follow an EIP-712-style **description hash** pattern:

| Field              | Type             | Purpose                                                                                      |
|--------------------|------------------|----------------------------------------------------------------------------------------------|
| `description_hash` | `BytesN<32>`     | **Required.** Non-zero SHA-256 digest of the canonical proposal description document.        |
| `description`      | `Option<String>` | **Optional.** Short on-chain title, summary, or URI, bounded to `MAX_DESCRIPTION_BYTES` (1024 bytes). |

### End-to-End Off-Chain Flow

```
Proposer                     Off-Chain Storage (IPFS / Git / HTTPS)             Governance Contract
   │                                          │                                          │
   ├─ 1. Draft canonical proposal text ──────▶│                                          │
   │     (Markdown / JSON, arbitrary size)    │                                          │
   │                                          │                                          │
   ├─ 2. Compute hash = SHA-256(utf8_bytes)   │                                          │
   │                                          │                                          │
   ├─ 3. propose(..., Some(summary) | None, hash, ...) ─────────────────────────────────▶│
   │                                          │                      4. Validate len <= 1024,
   │                                          │                         hash != 0x00..00,
   │                                          │                         store metadata & emit
   │                                          │                         `proposed` event with hash
   │                                          │                                          │
Voter / Client                                │                                          │
   ├─ 5. get_proposal(id) / get_description_hash(id) ───────────────────────────────────▶│
   ├─ 6. Fetch full text by URI / hash ──────▶│                                          │
   └─ 7. Verify SHA-256(fetched_bytes) == description_hash (locally or via verify_description)
```

1. **Publish off-chain text:** The proposer writes the full proposal specification
   (motivation, rationale, parameter diffs, risk analysis) in UTF-8 and publishes
   it to content-addressed or durable off-chain storage (e.g., IPFS, Arweave, or
   a pinned Git commit).
2. **Hash deterministically:** Compute the 32-byte `SHA-256` digest of the exact
   canonical UTF-8 bytes of the proposal document.
3. **Submit on-chain:** Call `propose` with:
   - `description_hash`: the 32-byte SHA-256 digest (all-zero hashes are rejected
     with `Error::InvalidDescriptionHash`).
   - `description`: either `Some(short_summary_or_uri)` (at most
     `MAX_DESCRIPTION_BYTES = 1024` bytes; larger values are rejected with
     `Error::DescriptionTooLong`) or `None` when keeping text strictly off-chain.
4. **Verify before voting:** Wallets, indexers, and voters fetch the off-chain
   document and verify that `SHA-256(document_bytes)` matches
   `ProposalMetadata.description_hash` (clients can compute SHA-256 locally or
   call the read-only `verify_description(proposal_id, description_bytes)` view).
   If the hashes do not match, the client must treat the off-chain text as
   tampered and refuse to present it as authentic.

## Lifecycle

```
propose ─▶ cast_vote* ─▶ finalize ─▶ queue_execution ─▶ (timelock) ─▶ execute_proposal
   │                                                                          │
   └─────────────────────────── cancel_proposal ──────────────────────────────┘ (before Executed)
```

## Entry Points

| Function               | Auth        | Description                                                                 |
|------------------------|-------------|-----------------------------------------------------------------------------|
| `initialize`           | admin (once)| Initialize contract admin and proposal ID counter.                          |
| `propose`              | proposer    | Create a proposal with `description: Option<String>` (≤ 1024 B) and `description_hash: BytesN<32>`. |
| `cast_vote`            | voter       | Cast or update a weighted vote during `[start_time, end_time]`.             |
| `finalize`             | none        | Tally votes after `end_time` and transition to `Succeeded` or `Failed`.     |
| `queue_execution`      | caller      | Queue a `Succeeded` proposal for timelocked execution.                      |
| `execute_proposal`     | caller      | Execute a queued proposal after `end_time + timelock`, writing `Parameter(target) = value`. |
| `cancel_proposal`      | caller      | Cancel a proposal that has not yet been executed.                           |
| `get_proposal`         | none (view) | Return `ProposalMetadata` (including `description` and `description_hash`). |
| `get_description_hash` | none (view) | Return the committed `BytesN<32>` SHA-256 hash for a proposal.              |
| `verify_description`   | none (view) | Return `true` iff `SHA-256(description_bytes)` equals the stored hash.      |
| `get_state`            | none (view) | Return current `ProposalState`.                                             |
| `get_parameter`        | none (view) | Read the current governed value for `key: Symbol`.                          |
| `get_votes`            | none (view) | Return recorded `VoteRecord`s for a proposal.                               |

## Events

| Event      | Topics                                                        | Data                                                 |
|------------|---------------------------------------------------------------|------------------------------------------------------|
| `proposed` | `(EVT_PROPOSAL_CREATED, proposal_id, proposer, description_hash, target, value)` | `(start_time, end_time, timelock, quorum, threshold)` |
| `voted`    | `(EVT_VOTE_CAST, proposal_id, voter, support)`                | `weight: u128`                                       |
| `queued`   | `(EVT_PROPOSAL_QUEUED, proposal_id, caller)`                  | `(timestamp, timelock)`                              |
| `executed` | `(EVT_PROPOSAL_EXECUTED, proposal_id, caller)`                | `value: i128`                                        |

## Example

```rust
let full_doc = Bytes::from_slice(
    &env,
    b"ICTP-012: Reduce protocol taker fee from 25 bps to 15 bps. Full specification at ipfs://...",
);
let description_hash: BytesN<32> = env.crypto().sha256(&full_doc).into();
let summary = Some(String::from_str(
    &env,
    "ICTP-012: Reduce protocol taker fee to 15 bps",
));

let proposal_id = client.propose(
    &proposer,
    &summary,
    &description_hash,
    &symbol_short!("taker_fee"),
    &15,
    &start_time,
    &end_time,
    &timelock,
    &quorum,
    &threshold,
);

// Voters verify fetched off-chain bytes against the on-chain commitment.
assert!(client.verify_description(&proposal_id, &full_doc));
```
