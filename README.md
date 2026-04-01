# RegimeGuard

A 3-state adaptive yield vault on Solana. Deployed as an Anchor program, integrated with Ranger Earn via the Voltr adaptor interface.

**Backtest results (Jan 2024 – Mar 2026, 22 months):**

| Metric | Value |
|---|---|
| Annualised Return | **11.23%** |
| Sharpe Ratio | **23.58** |
| Max Drawdown | **0.13%** |
| Base Asset | USDC |
| Tenor | 3-month rolling lock |

---

## Strategy Overview

RegimeGuard monitors SOL-PERP funding rates and open interest on Drift Protocol and switches between three operating regimes:

```
BasisActive   — delta-neutral cash-and-carry: collect positive funding
LendingOnly   — 100% USDC across Kamino + Marginfi at best available APY
SafeMode      — 100% USDC in single highest-APY protocol, no perp exposure
```

### Regime Transition Rules

| From | To | Condition |
|---|---|---|
| LendingOnly | BasisActive | 24h funding TWAP > 0.020%/8h |
| BasisActive | LendingOnly | Two consecutive 8h periods below 0.003%/8h |
| Any | SafeMode | NAV drops > 1% in 24h, or Drift health < 1.15 |
| SafeMode | LendingOnly | Two consecutive non-negative funding periods |
| SafeMode | BasisActive | Blocked — must pass through LendingOnly first |

All transitions enforce a 12-hour cooldown on-chain. No transition logic can be bypassed by restarting the bot.

---

## Capital Allocation

### BasisActive (40 / 40 / 20)

```
40% → Jupiter swap USDC → JitoSOL (spot hedge + ~7.5% staking yield)
40% → Drift SOL-PERP short (collects positive funding, 1:1 delta hedge)
20% → Marginfi/Kamino USDC lending (liquidity buffer, ~8% APY)
```

The position is **delta-neutral**: JitoSOL price exposure is exactly offset by the Drift short. The vault earns:
- Drift funding rate on 40% of capital
- JitoSOL staking + MEV yield (~7.5% APY) on the otherwise-idle spot leg
- Lending yield on the 20% buffer

### LendingOnly

```
100% USDC split across Kamino Lend + Marginfi v2
Rotated to whichever offers the higher APY (gated by 3-day payback rule)
```

### SafeMode

```
100% USDC in a single protocol (highest APY at time of switch)
Triggered by: drawdown > 1% in 24h, Drift health < 1.15, or sustained negative funding
```

---

## Risk Management

| Circuit Breaker | Threshold | Effect |
|---|---|---|
| 24h drawdown | > 1% NAV drop | Force SafeMode |
| Drift health factor | < 1.15 (11,500 bps) | Force SafeMode |
| Position cap | Each leg > 40% of vault capital | Transition blocked |
| Illegal transition | SafeMode → BasisActive | Blocked on-chain |
| Emergency pause | Admin killswitch | All instructions rejected |
| Cooldown | 12 hours between any switch | Enforced on-chain |

All circuit breakers are enforced **on-chain** in `transition_regime.rs`. They cannot be bypassed by the bot, even if it passes crafted arguments.

---

## Prize Eligibility (Ranger Hackathon)

| Requirement | Status |
|---|---|
| Base asset = USDC | PASS |
| Minimum 10% APY | PASS (11.23% backtested) |
| 3-month rolling tenor | PASS (user lockup enforced on-chain) |
| No circular YBS dependencies | PASS (plain USDC lending only) |
| No junior tranche / insurance | PASS |
| No DEX LP vaults | PASS |
| No high-leverage looping (health < 1.05) | PASS (floor at 1.15) |

---

## Program Architecture

```
programs/regime-guard/src/
├── lib.rs                     — instruction dispatch
├── state.rs                   — VaultState, UserReceipt, constants
├── error.rs                   — error codes
├── events.rs                  — on-chain events
├── drift.rs                   — Drift CPI types and constants
├── jupiter.rs                 — Jupiter v6 constants and SwapDirection
└── instructions/
    ├── initialize.rs          — one-time vault setup
    ├── update_funding.rs      — push 8h funding rate into TWAP buffer
    ├── snapshot_oi.rs         — record 6h OI snapshot
    ├── update_nav.rs          — checkpoint NAV for drawdown breaker
    ├── transition_regime.rs   — evaluate and execute regime switch
    ├── deposit_kamino.rs      — USDC → Kamino Lend CPI
    ├── withdraw_kamino.rs     — Kamino Lend → USDC CPI
    ├── deposit_marginfi.rs    — USDC → Marginfi v2 CPI
    ├── withdraw_marginfi.rs   — Marginfi v2 → USDC CPI
    ├── rotate_lending.rs      — gate for protocol rotation (3-day payback rule)
    ├── drift_open_short.rs    — open delta-neutral SOL-PERP short
    ├── drift_close_short.rs   — close SOL-PERP short
    ├── jupiter_swap.rs        — USDC ↔ JitoSOL via Jupiter v6
    ├── execute_rebalance.rs   — dispatch capital flows after regime switch
    ├── emergency_pause.rs     — admin killswitch
    ├── user_deposit.rs        — user deposits USDC (3-month lock starts)
    ├── user_withdraw.rs       — user withdraws USDC (after lock expires)
    └── ranger_adaptor.rs      — Ranger Earn / Voltr adaptor interface
```

See [ARCHITECTURE.md](ARCHITECTURE.md) for a detailed walkthrough.

---

## User Flow

```
1. User calls user_deposit(amount)
   → USDC transfers from user ATA → vault ATA
   → UserReceipt PDA created with deposit_ts
   → 3-month lock starts

2. Bot runs regime loop every 8h:
   → update_funding, snapshot_oi
   → transition_regime (if conditions met)
   → execute_rebalance (deploy capital)

3. After 90 days, user calls user_withdraw()
   → Lockup check: now >= deposit_ts + 7_776_000s
   → USDC returns to user ATA
   → UserReceipt PDA closed (rent returned)
```

---

## Bot Operations

The off-chain bot (in `regime-guard-bot/`) runs the following schedule:

| Frequency | Task |
|---|---|
| Every 8h | `update_funding` — push latest Drift funding rate |
| Every 6h | `snapshot_oi` — record Drift open interest |
| Every 8h | `transition_regime` — evaluate and switch if needed |
| After switch | `execute_rebalance` — move capital |
| Every 24h | `update_nav` — checkpoint NAV for drawdown circuit breaker |

---

## Deployment

```bash
# Build
anchor build

# Run unit tests (129 tests)
cargo test

# Deploy to devnet
anchor deploy --provider.cluster devnet

# Deploy to mainnet
anchor deploy --provider.cluster mainnet
```

Program ID: `Xaa95fbcKxPffiTzGJgxxs4LbXVdY4SXb7fCZuW16mj`

---

## Key Addresses (Mainnet)

| Protocol | Program ID |
|---|---|
| Kamino Lend | `KLend2g3cP87fffoy8q1mQqGKjrxjC8boSyAYavgmjD` |
| Marginfi v2 | `MFv2hWf31Z9kbCa1snEPYctwafyhdvnV7FZnsebVacA` |
| Drift v2 | `dRiftyHA39MWEi3m9aunc5MzRF1JYuBsbn6VPcn33UH` |
| Jupiter v6 | `JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4` |
| JitoSOL Mint | `J1toso1uCk3RLmjorhTtrVwY9HJ7X8V9yYac6Y7kGCPn` |

---

## Backtest

```bash
# Re-run calibration sweep (fetches live Drift funding rate data)
python3 backtest/calibration.py
```

Parameters used: `entry=0.020%/8h`, `exit=0.003%/8h`, `lending_apy=8%`, `jitosol_apy=7.5%`, `swap_cost=8bps`
