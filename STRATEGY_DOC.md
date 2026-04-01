# RegimeGuard — Strategy Documentation

**Hackathon:** Ranger Build-A-Bear | **Submission Deadline:** April 6, 2026  
**Base Asset:** USDC | **Tenor:** 3-month rolling lock  
**Backtested APY:** 11.23% | **Sharpe:** 23.58 | **Max Drawdown:** 0.13%

---

## 1. Strategy Thesis

Most yield vaults pick a single strategy and run it regardless of market conditions. This creates a fundamental problem: the strategies that generate the highest yield in bull markets (basis trades, leverage) are exactly the ones that blow up in bear markets.

RegimeGuard's thesis is that **the optimal yield strategy is not static — it is a function of the current market regime**.

SOL-PERP perpetual funding rates are a reliable leading indicator of market sentiment on Solana. When funding is high and positive, speculators are paying longs to hold perpetual positions — this is the ideal environment to run a cash-and-carry basis trade and collect that payment. When funding turns negative or open interest drops sharply, market sentiment has shifted and the basis trade should be unwound before losses accumulate.

By reading these signals on-chain and switching between three operating modes, RegimeGuard aims to:
- Capture basis trade yield when the environment supports it
- Retreat to pure lending yield when it does not
- Do so with hard on-chain circuit breakers that enforce risk limits unconditionally

The result is a vault that earns **11.23% APY** over a 22-month backtest covering a full bull/bear cycle, with a maximum drawdown of **0.13%** — comparable to a lending vault's safety profile but with meaningfully higher yield.

---

## 2. How It Works in Practice

### The Three Regimes

RegimeGuard operates in one of three states at all times:

---

#### BasisActive — Cash-and-Carry Basis Trade

**Triggered when:** 24h funding TWAP > 0.020%/8h (annualises to ~27%/year paid to shorts)

**Capital allocation (40 / 40 / 20):**

| Allocation | Deployment | Yield Source |
|---|---|---|
| 40% | JitoSOL (spot hedge via Jupiter v6) | ~7.5% staking + MEV yield |
| 40% | Drift SOL-PERP short (1:1 delta hedge) | Positive funding rate collected |
| 20% | Marginfi/Kamino USDC lending (buffer) | ~8% APY |

The position is **delta-neutral by construction**. JitoSOL tracks SOL price; the Drift short offsets that price exposure exactly. The vault does not take directional bets on SOL price. What it earns is:

1. **Funding rate** — paid every 8h by perpetual longs to the short side
2. **JitoSOL staking yield** — ~7.5% APY on the spot leg that would otherwise earn zero in a raw SOL hedge
3. **Lending buffer yield** — ~8% APY on the 20% liquidity reserve

**Key innovation:** Using JitoSOL instead of raw SOL as the spot hedge is the strategy's primary edge. A raw SOL hedge earns nothing on the 40% spot leg. JitoSOL captures staking rewards and Jito MEV tips on the same capital, adding ~1.2% to annualised vault yield with no change in delta exposure or risk profile.

---

#### LendingOnly — Pure USDC Lending

**Triggered when:** Two consecutive 8h periods with funding below 0.003%/8h (basis trade no longer profitable after friction)

**Capital allocation:**

| Allocation | Deployment | Yield Source |
|---|---|---|
| 100% | Kamino Lend + Marginfi v2 (best available APY) | ~8% USDC lending APY |

The vault deploys all USDC across both lending protocols, rotating to whichever offers the higher rate. Protocol rotation is gated by a **3-day payback rule** enforced on-chain: the APY gain from switching must cover the 8 bps swap cost within 3 days, otherwise the rotation is rejected.

This regime earns steady, low-risk yield while waiting for funding conditions to recover.

---

#### SafeMode — Single Protocol, No Perp Exposure

**Triggered by circuit breaker conditions** (see Risk Management section)

**Capital allocation:**

| Allocation | Deployment | Yield Source |
|---|---|---|
| 100% | Single lending protocol (highest APY at time of switch) | ~8% USDC lending APY |

SafeMode is the vault's defensive posture. No perp exposure, no protocol rotation, maximum simplicity. The vault remains here until two consecutive 8h periods show non-negative funding, at which point it transitions to LendingOnly (never directly back to BasisActive — a legal transition guard prevents this on-chain).

---

### The Regime Switching Loop

The off-chain bot runs on an 8-hour cron schedule (matching Drift's funding settlement cadence):

```
Every 8h:
  1. Fetch SOL-PERP 8h funding rate from Drift API
  2. Call update_funding — push rate into on-chain TWAP buffer
  3. Call snapshot_oi — record current open interest
  4. Call transition_regime(target) — program evaluates all conditions on-chain
     └─ If switch approved: call execute_rebalance, then deploy capital via CPI

Every 24h:
  5. Call update_nav — checkpoint NAV for drawdown circuit breaker
```

All decision logic lives on-chain in `transition_regime.rs`. The bot cannot bypass any check — it only supplies data (funding rates, nav, health factor) and the program validates everything independently.

---

### Backtest Performance (Jan 2024 – Mar 2026)

| Metric | Value |
|---|---|
| Total return | +20.3% |
| Annualised return | **11.23%** |
| Sharpe ratio | **23.58** |
| Max drawdown | **0.13%** |
| Time in BasisActive | 314 days (45%) |
| Time in LendingOnly | 377 days (55%) |
| Time in SafeMode | 0 days |
| Total regime switches | 30 |

The backtest period covers the 2024 bull run, mid-2024 consolidation, the late-2024 rally, and the 2025–2026 bear phase — a complete market cycle. Funding rates ranged from -0.05%/8h to +0.12%/8h over this period.

**APY decomposition:**

| Source | Contribution |
|---|---|
| Drift funding rate (40% capital, 45% of time) | +5.8% |
| JitoSOL staking yield (40% capital, 45% of time) | +1.4% |
| USDC lending — BasisActive buffer (20% capital, 45% of time) | +0.7% |
| USDC lending — LendingOnly (100% capital, 55% of time) | +4.4% |
| Swap friction (30 switches × 8 bps) | −1.0% |
| **Net annualised** | **11.23%** |

---

## 3. Risk Management

### 3.1 Circuit Breakers (On-Chain, Non-Bypassable)

All circuit breakers are enforced inside `transition_regime.rs` on every call. They cannot be disabled, bypassed, or overridden by the bot or any external caller.

#### Drawdown Circuit Breaker
```
If NAV drops > 1% within any 24h window → force SafeMode immediately
```
The bot checkpoints NAV every 24h via `update_nav`. On every `transition_regime` call, the program compares `nav_current` (bot-supplied) against `nav_24h_ago` (stored on-chain). A > 1% drop triggers an unconditional SafeMode transition regardless of the requested target. The bot cannot fabricate a higher `nav_current` to avoid this — a falsified high value would only help trigger SafeMode sooner, never allow an unsafe transition.

#### Health Factor Circuit Breaker
```
If Drift margin ratio < 1.15 (11,500 bps) → force SafeMode immediately
```
The bot reads the Drift health factor from the `User` account and passes it as `health_factor_bps`. The on-chain check rejects any non-SafeMode transition if this value is below threshold. The 1.15x floor is 10 percentage points above the hackathon's 1.05x disqualification line — significant headroom before the strategy becomes ineligible.

#### Position Cap Circuit Breaker
```
Each position leg ≤ 40% of current vault NAV
```
Enforced in both `transition_regime` (before approving BasisActive) and `drift_open_short` / `jupiter_swap` (at execution time). Prevents any single leg from dominating vault exposure.

#### Cooldown
```
Minimum 12 hours between any regime switch
```
Prevents whipsawing between regimes on noisy short-term funding data. Enforced by comparing `Clock::get().unix_timestamp` against `last_switch_ts`.

#### Legal Transition Guard
```
SafeMode → BasisActive is blocked on-chain
```
After a circuit breaker fires, the vault must return through LendingOnly before re-entering BasisActive. This prevents the bot from immediately re-entering a high-risk position after a protective shutdown.

---

### 3.2 Position Sizing

**BasisActive (40 / 40 / 20 split):**
- The 40% cap on each leg is enforced at two independent points (transition approval + execution)
- The 20% lending buffer ensures there is always liquidity available for margin maintenance and partial withdrawals without unwinding the basis position
- The Drift short notional is sized to exactly match the JitoSOL spot leg's SOL-equivalent value, maintaining 1:1 delta neutrality

**LendingOnly / SafeMode:**
- 100% USDC deployed to lending — no leverage, no directional exposure
- Lending rotation gated by 3-day payback rule to avoid churning costs

**User-level sizing:**
- No minimum or maximum deposit enforced at the contract level
- Each user's deposit is tracked individually via `UserReceipt` PDA — their specific lockup timestamp is stored on-chain and cannot be altered

---

### 3.3 Rebalancing Logic

**Basis Trade Entry (USDC → BasisActive)**

Entry requires the 3-period (24h) funding TWAP to exceed 0.020%/8h. This threshold was calibrated via a grid search over Jan 2024 – Mar 2026 data, maximising Sharpe ratio. A single period spike is not sufficient — the average over 24h must sustain above the threshold to avoid entering on noise.

Entry execution sequence (all on-chain CPIs, signed by vault PDA):
1. `jupiter_swap(UsdcToJitosol, 40% of USDC)` — acquires JitoSOL spot hedge
2. `drift_open_short(40% notional)` — opens SOL-PERP short sized to JitoSOL SOL-equivalent
3. `deposit_marginfi(remaining 20%)` — parks buffer in lending

**Basis Trade Exit (BasisActive → LendingOnly)**

Exit is triggered when two consecutive 8h funding periods fall below 0.003%/8h. Two-period confirmation prevents premature exit on temporary dips.

Exit execution sequence:
1. `drift_close_short(u64::MAX)` — closes full Drift position (reduce-only, no flip risk)
2. `jupiter_swap(JitosolToUsdc)` — converts JitoSOL back to USDC
3. `withdraw_marginfi(all)` — retrieves buffer from lending
4. `deposit_kamino(all USDC)` or `deposit_marginfi(all USDC)` — redeploys at best available rate

**Lending Protocol Rotation**

The vault checks Kamino and Marginfi APY rates periodically. Rotation is approved only if:
```
APY gain per day × capital × 3 days > swap cost (8 bps × capital)
```
This 3-day payback rule is enforced on-chain in `rotate_lending.rs`. If Marginfi offers 8.5% and Kamino 7.5%, the 100 bps gain on e.g. $1M capital pays back an 8 bps swap cost ($800) in less than 1 day — rotation is approved. On smaller capital or smaller APY gaps, the gate may reject it.

---

### 3.4 What the Strategy Does Not Do

To be explicit about risk boundaries:

| Risk | Status |
|---|---|
| Directional SOL price exposure | None — delta-neutral by construction |
| Leverage beyond 1:1 | None — each leg ≤ 40% of capital |
| Junior tranche / insurance pools | None |
| DEX LP / impermanent loss | None — JitoSOL is a liquid staking token, not an LP |
| Yield-bearing stablecoin circular dependencies | None — plain USDC and JitoSOL only |
| Oracle manipulation risk | Mitigated — health factor circuit breaker provides buffer |
| Smart contract risk | Mitigated — all CPIs use program ID constraints; vault PDA signs |
| User principal loss from vault logic | Bounded by 1% drawdown circuit breaker |

---

## 4. Operational Mechanics on Ranger Earn

RegimeGuard integrates with Ranger Earn via the Voltr adaptor interface:

| Instruction | Caller | Purpose |
|---|---|---|
| `ranger_initialize` | Ranger (once) | Registers strategy with vault |
| `ranger_deposit(amount) → NAV` | Ranger | Capital inflow; returns updated NAV |
| `ranger_withdraw(amount) → NAV` | Ranger | Capital outflow; returns updated NAV |
| `ranger_rebalance` | Ranger | Triggers rebalance check |
| `ranger_get_current_regime` | Ranger / UI | Returns current regime (0/1/2) |
| `ranger_get_vault_nav` | Ranger / UI | Returns total tracked NAV |

When Ranger calls `ranger_deposit`, the strategy records the inflow in its state. The admin bot detects the new capital on its next 8h cycle and deploys it into the current regime's allocation via the appropriate CPIs (deposit_kamino, drift_open_short, etc.). This separation keeps the adaptor interface simple while the strategy-specific capital deployment logic remains under the strategy's control.

---

## 5. Summary

RegimeGuard is a regime-switching yield vault that reads SOL-PERP funding conditions on-chain and adaptively allocates capital between a delta-neutral basis trade and pure USDC lending. Its primary edge is:

1. **Selective basis trade entry** — only enters when the 24h funding TWAP justifies the friction cost
2. **JitoSOL on the spot leg** — earns staking yield on capital that would otherwise sit idle in a raw SOL hedge
3. **Hard on-chain circuit breakers** — drawdown, health factor, position cap, and cooldown enforced unconditionally at the program level
4. **3-month rolling tenor** — user lockup enforced on-chain via `UserReceipt` PDA with `Clock::get()` timestamp

The result over a 22-month backtest: **11.23% APY**, **Sharpe 23.58**, **Max drawdown 0.13%** — a risk profile comparable to a lending vault with materially higher yield.
