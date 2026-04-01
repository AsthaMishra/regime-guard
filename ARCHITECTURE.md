# RegimeGuard — Architecture & Code Walkthrough

This document explains what every part of the codebase does and why. Start here if you want to understand the program before reading the source.

---

## Big Picture

RegimeGuard is an **Anchor program** (Rust, Solana). It acts as the on-chain brain of a yield vault. An off-chain bot (TypeScript, in `regime-guard-bot/`) reads market data and calls the program's instructions. Users deposit USDC and receive it back after 3 months with yield.

```
┌─────────────────────────────────────────────────────────────────┐
│                        Off-chain Bot                             │
│   (reads Drift API, calls instructions every 8h via cron)       │
└────────────────────────────┬────────────────────────────────────┘
                             │ RPC transactions
                             ▼
┌─────────────────────────────────────────────────────────────────┐
│                    RegimeGuard Program                           │
│                                                                  │
│  VaultState PDA  ──►  transition_regime  ──►  execute_rebalance │
│       │                                                          │
│       ├──► Kamino Lend CPI  (deposit_kamino / withdraw_kamino)  │
│       ├──► Marginfi v2 CPI  (deposit_marginfi / withdraw_marginfi)
│       ├──► Drift CPI        (drift_open_short / drift_close_short)
│       └──► Jupiter v6 CPI   (jupiter_swap: USDC ↔ JitoSOL)     │
└─────────────────────────────────────────────────────────────────┘
                             │
                             ▼
┌─────────────────────────────────────────────────────────────────┐
│                       Ranger Earn                                │
│    (calls ranger_deposit / ranger_withdraw via CPI adaptor)      │
└─────────────────────────────────────────────────────────────────┘
```

---

## State (`state.rs`)

Everything the program needs to remember lives in a single **`VaultState`** account (PDA, seed: `b"vault-state"`). There is exactly one per program deployment.

### Key fields

| Field | Type | Purpose |
|---|---|---|
| `admin` | Pubkey | Only this wallet can call permissioned instructions |
| `regime` | Regime | Current state: BasisActive / LendingOnly / SafeMode |
| `last_switch_ts` | i64 | Unix timestamp of last regime change (cooldown enforcement) |
| `funding_twap` | [i64; 3] | Ring buffer of last three 8h funding rates |
| `oi_snapshots` | [u64; 4] | Ring buffer of last four 6h OI snapshots |
| `kamino_deposited` | u64 | USDC lamports tracked in Kamino Lend |
| `marginfi_deposited` | u64 | USDC lamports tracked in Marginfi v2 |
| `drift_position_notional` | u64 | USDC notional of open Drift short |
| `spot_jitosol_held` | u64 | JitoSOL lamports held as spot hedge |
| `nav_24h_ago` | u64 | NAV snapshot for drawdown circuit breaker |
| `emergency_pause` | bool | Killswitch — blocks all permissioned instructions |
| `bump` | u8 | PDA bump, stored for CPI signing |

### `UserReceipt` PDA

Each user deposit creates a `UserReceipt` account (PDA seed: `[b"user-receipt", user_pubkey, vault_state_pubkey]`).

| Field | Purpose |
|---|---|
| `user` | Depositor's wallet |
| `deposited_amount` | USDC lamports locked |
| `deposit_ts` | Unix timestamp of deposit (lock starts here) |

The receipt is **closed** (rent returned to user) when they withdraw.

### Key constants

| Constant | Value | Meaning |
|---|---|---|
| `ENTRY_TWAP_THRESHOLD` | 200 | 0.020%/8h — minimum TWAP to enter BasisActive |
| `EXIT_TWAP_THRESHOLD` | 30 | 0.003%/8h — exit BasisActive if two periods fall below |
| `COOLDOWN_SECS` | 43,200 | 12h between any regime switch |
| `DRAWDOWN_BPS` | 100 | 1% NAV drop in 24h triggers SafeMode |
| `LOCK_DURATION_SECS` | 7,776,000 | 90-day user lockup |
| `JITOSOL_MINT` | J1toso... | JitoSOL mint address (mainnet) |

---

## Instructions

### Setup & Monitoring (bot-only)

**`initialize`** — Deploys the `VaultState` PDA. Called once at launch. Sets regime to SafeMode.

**`update_funding`** — Called every 8h. Pushes the latest Drift funding rate into the 3-slot TWAP ring buffer. The bot fetches the rate from `data.api.drift.trade`. Also records `last_funding_update_ts` which `snapshot_oi` uses as a freshness guard.

**`snapshot_oi`** — Called every 6h. Records the current Drift SOL-PERP open interest into the 4-slot ring buffer. Requires funding data to be < 3h old (prevents stale OI data).

**`update_nav`** — Called every 24h. Checkpoints the current vault NAV in `nav_24h_ago`. The drawdown circuit breaker compares `nav_current` against this value.

---

### Regime Switching

**`transition_regime`** — The most important instruction. Evaluates whether conditions are met to switch regime, then executes the switch if so.

Every call enforces all circuit breakers regardless of the requested target:

```
1. Emergency pause check
2. 12h cooldown check  
3. Drawdown check: nav_current vs nav_24h_ago (> 1% drop → force SafeMode)
4. Health factor check: Drift margin ratio < 1.15 → force SafeMode
5. Position cap check: each leg ≤ 40% of nav_current
6. Legal transition check: SafeMode → BasisActive is blocked (must go via LendingOnly)
7. Evaluate target-specific entry conditions
8. Execute switch, update last_switch_ts, increment total_switches
```

The bot **cannot bypass any of these** by restarting, passing crafted arguments, or calling other instructions out of order. All validation is atomic in this single instruction.

---

### Capital Movement

**`deposit_kamino` / `withdraw_kamino`** — CPI to Kamino Lend's `deposit_reserve_liquidity` / `redeem_reserve_collateral`. The vault PDA signs. Updates `kamino_deposited`.

**`deposit_marginfi` / `withdraw_marginfi`** — CPI to Marginfi v2's `lending_account_deposit` / `lending_account_withdraw`. Updates `marginfi_deposited`.

**`rotate_lending`** — Gate for switching the primary lending protocol. Enforces the **3-day payback rule** on-chain:

```
APY gain per period > swap cost within 3 days?
i.e. (apy_gain_bps * capital * 3) / (365 * 10_000) > swap_cost
```

If the gain doesn't cover the switching cost within 3 days, rotation is rejected.

**`drift_open_short`** — CPI to Drift's `placeAndTakePerpOrder`. Opens a market short on SOL-PERP equal to the SOL-equivalent of JitoSOL held. Position cap enforced: ≤ 40% of vault USDC balance.

**`drift_close_short`** — CPI to Drift's `placeAndTakePerpOrder` with `reduce_only = true` and a Long direction (closing a short). Zeros `drift_position_notional`. Must be followed by `jupiter_swap` to liquidate the JitoSOL leg.

**`jupiter_swap`** — CPI to Jupiter v6's `sharedAccountsRoute`. Two directions:
- `UsdcToJitosol` (entry): 40% of USDC → JitoSOL. Updates `spot_jitosol_held`. Position cap enforced.
- `JitosolToUsdc` (exit): JitoSOL → USDC. Zeros `spot_jitosol_held`.

Adds 8 bps drag to `total_drag_bps` on every call. Route data comes from the Jupiter Swap API off-chain.

**`execute_rebalance`** — Called by the bot after a regime switch to signal that capital flows should be dispatched. Emits a `RebalanceExecuted` event. The actual capital movement instructions (deposit_kamino, drift_open_short, etc.) are sent in subsequent transactions.

---

### User Lockup

**`user_deposit`** — Any wallet can deposit USDC into the vault.
```
Checks: amount > 0, vault not paused, user has enough USDC
Actions: transfers USDC (user ATA → vault ATA), creates UserReceipt PDA
Lock: deposit_ts = now, unlocks at now + 90 days
```

**`user_withdraw`** — Withdraw USDC after 3-month lock.
```
Checks: vault not paused, now >= deposit_ts + LOCK_DURATION_SECS
Actions: vault PDA signs transfer (vault ATA → user ATA), closes UserReceipt PDA
```

The lockup is enforced by a single `require!` on the timestamp difference. If the lock hasn't elapsed, the instruction fails with `LockupNotElapsed`.

---

### Emergency Pause

**`emergency_pause`** — Admin-only killswitch. When `paused = true`:
- Sets `emergency_pause = true`
- Forces regime to SafeMode
- Zeros `drift_position_notional` and `spot_jitosol_held` (tracking only — actual position unwind must follow separately)
- All other permissioned instructions check `emergency_pause` first

---

### Ranger Adaptor

**`ranger_initialize`** — Called once by Ranger Earn to set up the strategy connection.

**`ranger_deposit(amount) → u64`** — Ranger calls this after transferring USDC to the vault's token account. The instruction records the deposit in state and returns the updated NAV (`total_nav_approx()`). The bot deploys the capital on the next rebalance cycle.

**`ranger_withdraw(amount) → u64`** — Ranger calls this to pull USDC back. The bot must have pre-liquidated enough positions into the vault's token account before this call. Returns updated NAV.

**`ranger_rebalance`** — Ranger triggers a rebalance check.

**`ranger_get_current_regime`** — View: returns regime as u8 (0=BasisActive, 1=LendingOnly, 2=SafeMode) via `msg!`.

**`ranger_get_vault_nav`** — View: returns total tracked NAV in USDC lamports via `msg!`.

---

## Data Flow: BasisActive Entry

```
Bot detects TWAP > 0.020%/8h
    │
    ▼
transition_regime(BasisActive)       ← validates all circuit breakers
    │
    ▼
jupiter_swap(UsdcToJitosol, 40%)     ← 40% USDC → JitoSOL via Jupiter v6
    │                                   spot_jitosol_held += jitosol_received
    ▼
drift_open_short(40% notional)       ← open SOL-PERP short on Drift
    │                                   base_asset_amount = jitosol * jitosol/sol_ratio
    ▼
deposit_marginfi(20%)                ← remaining 20% stays in Marginfi
    │
    ▼
execute_rebalance()                  ← emits RebalanceExecuted event
```

## Data Flow: BasisActive Exit

```
Bot detects two consecutive periods below 0.003%/8h
    │
    ▼
transition_regime(LendingOnly)
    │
    ▼
drift_close_short(u64::MAX)          ← close full Drift position
    │                                   drift_position_notional = 0
    ▼
jupiter_swap(JitosolToUsdc)          ← JitoSOL → USDC via Jupiter v6
    │                                   spot_jitosol_held = 0
    ▼
deposit_kamino(all USDC)             ← deploy into best-APY lending
    │
    ▼
execute_rebalance()
```

---

## Backtest (`backtest/calibration.py`)

The backtest fetches historical 8h SOL-PERP funding rates from the Drift API, caches them to `backtest/funding_rates.csv`, and sweeps a grid of (entry_threshold, exit_threshold) pairs through the regime state machine.

Key parameters:
- `LENDING_APY = 0.08` — 8% Marginfi/Kamino USDC (current market range: 6-10%)
- `JITOSOL_APY = 0.075` — 7.5% JitoSOL staking + MEV
- `SWAP_COST = 0.0008` — 8 bps per Jupiter v6 swap
- `BASIS_JITOSOL_SHARE = 0.4` — JitoSOL earns staking yield on 40% of capital during BasisActive

Best result at calibrated params: **11.23% APY, Sharpe 23.58, Max DD 0.13%**

---

## Security Properties

1. **Admin-only instructions** — All capital movement instructions use `has_one = admin` constraint. No external account can move funds.
2. **PDA signing** — All external CPIs (Kamino, Marginfi, Drift, Jupiter) are signed by the vault PDA. No private key needed at runtime.
3. **On-chain circuit breakers** — drawdown, health factor, position cap, cooldown, and legal transition checks cannot be bypassed.
4. **No unchecked arithmetic** — All arithmetic uses `checked_*` or `saturating_*` methods. `MathOverflow` error on failure.
5. **Emergency pause** — Admin can freeze all operations instantly, forcing SafeMode.
6. **User lockup** — `deposit_ts` is set by `Clock::get()` on-chain, not passed by the user. Cannot be manipulated.
