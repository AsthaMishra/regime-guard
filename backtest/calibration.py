"""
RegimeGuard — Threshold Calibration
====================================
Fetches 90 days of SOL-PERP 8h funding rates from Drift API,
simulates the 3-state regime machine across a grid of
(entry_threshold, exit_threshold) pairs, and prints a ranked table.

Usage:
    python3 backtest/calibration.py

Output:
    backtest/funding_rates.csv   — raw 8h data cache
    backtest/calibration.csv     — full sweep results
    stdout                       — top-10 table + best params
"""

import os
import json
import time
import csv
from datetime import datetime, timedelta, timezone
from itertools import product
import urllib.request

# ── data source ──────────────────────────────────────────────────────────────

BASE_URL = "https://data.api.drift.trade/market/SOL-PERP/fundingRates"
DATA_FILE = os.path.join(os.path.dirname(__file__), "funding_rates.csv")

# ── strategy constants ────────────────────────────────────────────────────────

LENDING_APY   = 0.08          # 8%  APY — Marginfi/Kamino USDC (current market: 6-10%)
SAFE_APY      = 0.05          # 5%  APY — conservative single-protocol
JITOSOL_APY   = 0.075         # 7.5% APY — JitoSOL staking + MEV yield
PERIODS_PER_YEAR = 3 * 365    # 3 × 8h periods per day

LENDING_RATE_PER_PERIOD  = LENDING_APY  / PERIODS_PER_YEAR
SAFE_RATE_PER_PERIOD     = SAFE_APY     / PERIODS_PER_YEAR
JITOSOL_RATE_PER_PERIOD  = JITOSOL_APY  / PERIODS_PER_YEAR

COOLDOWN_PERIODS = 2          # 2 × 8h = 16h cooldown (closest to on-chain 12h in 8h-period units)

# Capital allocation in BasisActive (matches on-chain 40/40/20 split)
BASIS_FUNDING_SHARE = 0.4     # 40% in Drift short (earns/pays funding)
BASIS_LENDING_SHARE = 0.2     # 20% stays in lending (liquidity buffer)
BASIS_JITOSOL_SHARE = 0.4     # 40% in JitoSOL spot hedge (earns staking yield)

SWAP_COST = 0.0008            # 8 bps per switch (Jupiter v6 on liquid SOL/USDC pairs)

# ── calibration grid ─────────────────────────────────────────────────────────
# entry_threshold = min 3-period TWAP (as % per 8h) to enter BasisActive
# exit_threshold  = TWAP below which we exit BasisActive

ENTRY_RANGE = [0.005, 0.007, 0.010, 0.012, 0.015, 0.020]   # % per 8h
EXIT_RANGE  = [0.002, 0.003, 0.005, 0.007, 0.010]           # % per 8h

# ── helpers ───────────────────────────────────────────────────────────────────

def fetch_day(year: int, month: int, day: int) -> list[dict]:
    url = f"{BASE_URL}/{year}/{month}/{day}"
    try:
        req = urllib.request.Request(url, headers={"User-Agent": "RegimeGuard-Backtest/1.0"})
        with urllib.request.urlopen(req, timeout=10) as resp:
            data = json.loads(resp.read())
            return data.get("records", [])
    except Exception as e:
        print(f"  WARN: failed {year}-{month:02d}-{day:02d}: {e}")
        return []


def fetch_or_load_data(start: datetime, end: datetime) -> list[dict]:
    """Return list of 8h periods with ts, rate_pct, oracle_price."""
    if os.path.exists(DATA_FILE):
        print(f"Loading cached data from {DATA_FILE}")
        rows = []
        with open(DATA_FILE) as f:
            reader = csv.DictReader(f)
            for row in reader:
                rows.append({
                    "ts":           int(row["ts"]),
                    "rate_pct":     float(row["rate_pct"]),
                    "oracle_price": float(row["oracle_price"]),
                })
        print(f"  Loaded {len(rows)} 8h periods.")
        return rows

    print(f"Fetching Drift funding rates {start.date()} → {end.date()} …")
    hourly: list[dict] = []
    cur = start
    while cur <= end:
        print(f"  {cur.date()}", end="\r", flush=True)
        records = fetch_day(cur.year, cur.month, cur.day)
        for rec in records:
            try:
                hourly.append({
                    "ts":          int(rec["ts"]),
                    "rate_raw":    float(rec["fundingRate"]),
                    "oracle":      float(rec["oraclePriceTwap"]),
                })
            except (KeyError, ValueError):
                pass
        time.sleep(0.15)   # polite rate limiting
        cur += timedelta(days=1)

    print(f"\n  {len(hourly)} hourly records fetched. Resampling to 8h …")

    # Sort ascending by timestamp
    hourly.sort(key=lambda x: x["ts"])

    # Resample: group into 8h buckets (Drift settles at 00:00, 08:00, 16:00 UTC)
    # bucket = ts // 28800 * 28800
    buckets: dict[int, list] = {}
    for h in hourly:
        bucket_ts = (h["ts"] // 28800) * 28800
        buckets.setdefault(bucket_ts, []).append(h)

    periods = []
    for bucket_ts in sorted(buckets):
        recs = buckets[bucket_ts]
        avg_rate_raw  = sum(r["rate_raw"] for r in recs) / len(recs)
        avg_oracle    = sum(r["oracle"]   for r in recs) / len(recs)
        # Convert raw rate (USD/SOL/hour) to % per 8h
        # rate_pct_per_8h = (avg_raw_per_hour * 8) / oracle * 100
        rate_pct = (avg_rate_raw * 8 / avg_oracle * 100) if avg_oracle > 0 else 0.0
        periods.append({
            "ts":           bucket_ts,
            "rate_pct":     rate_pct,
            "oracle_price": avg_oracle,
        })

    # Cache to CSV
    with open(DATA_FILE, "w", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=["ts", "rate_pct", "oracle_price"])
        writer.writeheader()
        writer.writerows(periods)

    print(f"  Saved {len(periods)} 8h periods to {DATA_FILE}")
    return periods


# ── regime simulation ─────────────────────────────────────────────────────────

class Regime:
    BASIS_ACTIVE = "BasisActive"
    LENDING_ONLY = "LendingOnly"
    SAFE_MODE    = "SafeMode"


def simulate(periods: list[dict], entry_thr: float, exit_thr: float) -> dict:
    """
    Run the RegimeGuard state machine over the 8h period list.

    Rules (simplified from on-chain transition_regime.rs):
      - BasisActive entry: 3-period TWAP >= entry_thr  AND  regime != BasisActive
      - BasisActive exit → LendingOnly: TWAP < exit_thr
      - SafeMode trigger: 1% drawdown in NAV over last 3 periods
      - LendingOnly → BasisActive allowed; SafeMode → BasisActive BLOCKED
        (must pass via LendingOnly first — matches on-chain legal transition check)
      - Cooldown: 2 periods (16h) between any switch
    """
    if len(periods) < 4:
        return {}

    rates = [p["rate_pct"] for p in periods]
    n     = len(rates)

    regime          = Regime.LENDING_ONLY     # start safe
    cooldown_left   = 0
    nav             = 1.0                     # normalised to 1.0
    nav_history     = [1.0]
    regime_history  = []
    returns_history = []

    days_basis   = 0
    days_lending = 0
    days_safe    = 0
    switches     = 0

    for i in range(n):
        # ── compute 3-period TWAP ────────────────────────────────────────────
        twap = sum(rates[max(0, i-2):i+1]) / 3

        # ── per-period return for current regime ─────────────────────────────
        if regime == Regime.BASIS_ACTIVE:
            # 40% in Drift short (earns funding), 20% in lending,
            # 40% in JitoSOL hedge (earns staking + MEV yield)
            period_return = (BASIS_FUNDING_SHARE * rates[i] / 100.0
                             + BASIS_LENDING_SHARE * LENDING_RATE_PER_PERIOD
                             + BASIS_JITOSOL_SHARE * JITOSOL_RATE_PER_PERIOD)
            days_basis += 1
        elif regime == Regime.LENDING_ONLY:
            period_return = LENDING_RATE_PER_PERIOD
            days_lending += 1
        else:  # SafeMode
            period_return = SAFE_RATE_PER_PERIOD
            days_safe += 1

        nav *= (1.0 + period_return)
        nav_history.append(nav)
        returns_history.append(period_return)
        regime_history.append(regime)

        if cooldown_left > 0:
            cooldown_left -= 1
            continue

        # ── drawdown circuit breaker → SafeMode ─────────────────────────────
        # On-chain: compares nav_current vs nav_24h_ago which is updated every
        # bot tick (8h). So the lookback is 1 period (8h), not 3.
        if len(nav_history) >= 2:
            nav_1p_ago = nav_history[-2]
            if nav < nav_1p_ago * 0.99:
                if regime != Regime.SAFE_MODE:
                    regime = Regime.SAFE_MODE
                    cooldown_left = COOLDOWN_PERIODS
                    switches += 1
                continue

        # ── regime transition logic ──────────────────────────────────────────
        # On-chain uses individual funding_twap slots [1] and [2], not 3-period average
        r_prev = rates[max(0, i-1)]
        r_curr = rates[i]

        if regime == Regime.BASIS_ACTIVE:
            # On-chain: funding_twap[1] < EXIT && funding_twap[2] < EXIT
            if r_prev < exit_thr and r_curr < exit_thr:
                regime = Regime.LENDING_ONLY
                cooldown_left = COOLDOWN_PERIODS
                switches += 1
                nav *= (1.0 - SWAP_COST)   # B4: 15 bps swap cost

        elif regime == Regime.LENDING_ONLY:
            # On-chain: twap > ENTRY_TWAP_THRESHOLD (strict >)
            if twap > entry_thr:
                regime = Regime.BASIS_ACTIVE
                cooldown_left = COOLDOWN_PERIODS
                switches += 1
                nav *= (1.0 - SWAP_COST)   # B4: 15 bps swap cost

        elif regime == Regime.SAFE_MODE:
            # On-chain: requires funding_twap[1] >= 0 && funding_twap[2] >= 0
            if r_prev >= 0 and r_curr >= 0:
                regime = Regime.LENDING_ONLY
                cooldown_left = COOLDOWN_PERIODS
                switches += 1

    # ── compute metrics ───────────────────────────────────────────────────────
    total_return = nav - 1.0

    # Annualised return
    annual_return = (1 + total_return) ** (PERIODS_PER_YEAR / n) - 1

    # Sharpe (annualised, risk-free = SAFE_APY)
    import math
    r_arr = returns_history
    mean_r  = sum(r_arr) / len(r_arr)
    var_r   = sum((r - mean_r) ** 2 for r in r_arr) / (len(r_arr) - 1)
    std_r   = math.sqrt(var_r) if var_r > 0 else 1e-10
    sharpe  = (mean_r - SAFE_RATE_PER_PERIOD) / std_r * math.sqrt(PERIODS_PER_YEAR)

    # Max drawdown
    peak   = 1.0
    max_dd = 0.0
    for v in nav_history:
        if v > peak:
            peak = v
        dd = (peak - v) / peak
        if dd > max_dd:
            max_dd = dd

    return {
        "entry_thr":    entry_thr,
        "exit_thr":     exit_thr,
        "total_return": total_return,
        "annual_return": annual_return,
        "sharpe":       sharpe,
        "max_dd":       max_dd,
        "switches":     switches,
        "days_basis":   days_basis * 8 / 24,   # convert periods → days
        "days_lending": days_lending * 8 / 24,
        "days_safe":    days_safe * 8 / 24,
        "periods":      n,
    }


# ── main ──────────────────────────────────────────────────────────────────────

def main():
    # 2-year window: Jan 1 2024 → Mar 29 2026
    end   = datetime(2026, 3, 29, tzinfo=timezone.utc)
    start = datetime(2024, 1, 1, tzinfo=timezone.utc)

    periods = fetch_or_load_data(start, end)
    if not periods:
        print("ERROR: No data fetched.")
        return

    print(f"\nRunning calibration sweep ({len(ENTRY_RANGE)}×{len(EXIT_RANGE)} = "
          f"{len(ENTRY_RANGE)*len(EXIT_RANGE)} combinations) …\n")

    results = []
    for entry_thr, exit_thr in product(ENTRY_RANGE, EXIT_RANGE):
        if exit_thr >= entry_thr:
            continue  # exit must be below entry
        res = simulate(periods, entry_thr, exit_thr)
        if res:
            results.append(res)

    # Sort by Sharpe descending
    results.sort(key=lambda x: x["sharpe"], reverse=True)

    # Save full results to CSV
    out_file = os.path.join(os.path.dirname(__file__), "calibration.csv")
    with open(out_file, "w", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=results[0].keys())
        writer.writeheader()
        writer.writerows(results)
    print(f"Full results saved to {out_file}\n")

    # Print top-10 table
    header = (f"{'Entry%/8h':>10} {'Exit%/8h':>10} {'AnnRet%':>8} "
              f"{'Sharpe':>7} {'MaxDD%':>7} {'Switches':>8} "
              f"{'DaysBasis':>10} {'DaysLend':>9} {'DaysSafe':>9}")
    print("Top 10 by Sharpe Ratio:")
    print("─" * len(header))
    print(header)
    print("─" * len(header))
    for r in results[:10]:
        print(f"{r['entry_thr']:>10.4f} {r['exit_thr']:>10.4f} "
              f"{r['annual_return']*100:>7.2f}% {r['sharpe']:>7.2f} "
              f"{r['max_dd']*100:>6.2f}% {r['switches']:>8} "
              f"{r['days_basis']:>10.0f} {r['days_lending']:>9.0f} {r['days_safe']:>9.0f}")
    print("─" * len(header))

    best = results[0]
    print(f"\n✅ Best params: entry={best['entry_thr']:.4f}%/8h  "
          f"exit={best['exit_thr']:.4f}%/8h")
    print(f"   Annual return : {best['annual_return']*100:.2f}%")
    print(f"   Sharpe ratio  : {best['sharpe']:.2f}")
    print(f"   Max drawdown  : {best['max_dd']*100:.2f}%")
    print(f"\nNote: On-chain encoding — entry_thr in rate_bps_scaled units:")
    print(f"   ENTRY_TWAP = {int(best['entry_thr'] * 10000)}")
    print(f"   EXIT_TWAP  = {int(best['exit_thr']  * 10000)}")


if __name__ == "__main__":
    main()
