# Soroban Storage Footprint & Max Lock Duration TTL Math

This document explains the per-lock Soroban persistent storage footprint, the ledger TTL calculation behind `MAX_LOCK_DURATION_SECS = 149 days` (`contracts/kinlock/src/constants.rs`), and the role of the permissionless `bump_lock` entry point (see ADR-0020 and `ROADMAP.md` row `M0-08`).

---

## 1. Per-Lock Storage Footprint (`Lock` Struct)

Each active lock is stored as a Soroban **Persistent** ledger entry keyed by `DataKey::Lock(u64)`. On-chain XDR encoding (`ScVal::Map`) serializes field name symbols alongside typed values:

| Field | Rust Type | Raw Value Size | Approx. XDR Encoded Size (incl. key symbol) |
| :--- | :--- | :---: | :---: |
| `id` | `u64` | 8 B | ~16 B |
| `sender` | `Address` | 32 B | ~48 B |
| `payee_id` | `Option<BytesN<32>>` | 0 B or 32 B | ~16 B (`None`) / ~52 B (`Some`) |
| `payout` | `Address` | 32 B | ~48 B |
| `token` | `Address` | 32 B | ~48 B |
| `total` | `i128` | 16 B | ~28 B |
| `released` | `i128` | 16 B | ~28 B |
| `returned` | `i128` | 16 B | ~28 B |
| `ref_hash` | `BytesN<32>` | 32 B | ~48 B |
| `tranches` | `Vec<Tranche>` (`1..=16`) | 25 B / tranche | ~64 B per `Tranche` (`amount`, `unlock_at`, `released`) |
| `expires_at` | `u64` | 8 B | ~22 B |
| `state` | `LockState` | enum | ~20 B |
| `created_at` | `u64` | 8 B | ~22 B |

### Total Entry Footprint Summary
- **Single-tranche lock (`1` tranche):** ~470–510 bytes of XDR payload (including `LedgerKey` + `DataEntry` header).
- **Maximum-tranche lock (`MAX_TRANCHES = 16`):** ~1,430–1,480 bytes of XDR payload.
- Both bounds remain well below Soroban's single-entry size limits and keep persistent rent fees predictable across lock lifetimes.

---

## 2. TTL Safety Margin & `MAX_LOCK_DURATION_SECS` Formula

Soroban persistent ledger entries expire and move to state archival if their Time-To-Live (TTL) reaches zero. To guarantee that funds remain accessible after `expires_at` so `refund` or `release` can execute without archival restoration, `create_lock` extends each lock entry's TTL to cover both the lock duration and a post-expiry grace window:

```text
required_ttl_secs    = (expires_at - now) + TTL_GRACE_SECS
required_ttl_ledgers = ceil(required_ttl_secs / APPROX_LEDGER_CLOSE_SECS)
```

### Network & Contract Constants (`contracts/kinlock/src/constants.rs`)
- `APPROX_LEDGER_CLOSE_SECS = 5` seconds per ledger
- `TTL_GRACE_SECS = 30 days = 2,592,000 seconds` (`518,400` ledgers)
- `MAX_LOCK_DURATION_SECS = 149 days = 12,873,600 seconds` (`2,574,720` ledgers)
- Stellar Network `max_entry_ttl = 3,110,400 ledgers` (`180 days` / ~6 months at 5s/ledger)

### Why 149 Days?
Setting the maximum lock duration to **149 days** ensures the combined lifetime + grace period fits strictly inside the network's 180-day (`3,110,400` ledger) cap with a **24-hour (`17,280` ledger) safety buffer** against ledger close-time jitter:

```text
MAX_LOCK_DURATION_SECS + TTL_GRACE_SECS
  = 149 days + 30 days
  = 179 days (15,465,600 seconds)
  = 3,093,120 ledgers  <  3,110,400 ledgers (max_entry_ttl)
```

Any `create_lock` call whose `(expires_at - now) > MAX_LOCK_DURATION_SECS` (or whose required TTL would exceed the live network `max_entry_ttl`) is rejected deterministically (`InvalidExpiry` / `LockTtlTooLong`) before state is written.

---

## 3. Why Permissionless `bump_lock` Exists

`bump_lock(env, id)` allows **any caller** (sender, payee, automated keeper, or indexer) to extend the persistent storage TTL of an existing lock entry:

1. **Zero State-Spoofing Risk:** Extending TTL is a pure rent-payment operation that never mutates `Lock` balances, state, recipients, or timestamps, so restricting it to `sender` or `payout` provides no security benefit.
2. **Archival Prevention for Delayed Claims/Refunds:** If a lock approaches expiry or remains in a terminal state (`Released`, `Refunded`, `Declined`) while off-chain reconciliation or payee claims are pending, any third party or keeper can keep the entry live without needing sender signatures.
3. **Graceful Network Jitter Recovery:** If average ledger close times temporarily run faster than `APPROX_LEDGER_CLOSE_SECS = 5`, permissionless `bump_lock` ensures a lock's TTL can be topped back up to `expires_at + TTL_GRACE_SECS` (clamped safely to `max_entry_ttl`).
