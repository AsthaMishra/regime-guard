// ============================================================
// RegimeGuard Bot — main entry point
//
// Runs every 8h via Railway cron (cron schedule in railway.json).
// Each run executes the full regime evaluation loop:
//
//   Step 1: Fetch funding rate → update_funding on-chain
//   Step 2: Read Drift OI → snapshot_oi on-chain
//   Step 3: Read RegimeGuard vault state
//   Step 4: Compute desired regime from TWAP + OI delta
//   Step 5: If regime change needed → transition_regime
//   Step 6: Execute rebalance (move funds to correct strategy)
//   Step 7: Update NAV checkpoint
//
// All circuit breakers are enforced ON-CHAIN in RegimeGuard.
// This bot SUGGESTS transitions — the program DECIDES.
// ============================================================

import { log, sendAlert, formatUsdc } from "./utils";
import { config } from "./config";
import { fetchLatestFundingRate, withRetry } from "./funding";
import { fetchSolPerpOpenInterest } from "./oi";
import {
  fetchVaultState,
  callUpdateFunding,
  callSnapshotOi,
  callUpdateNav,
  callTransitionRegime,
} from "./program";
import { executeRebalance, getVaultNav } from "./rebalance";
import { Regime, THRESHOLDS } from "../constants";

// ---------------------------------------------------------------
// Compute the desired regime from on-chain vault state.
//
// Mirrors the on-chain transition_regime logic exactly so the bot
// can pre-evaluate before spending a transaction.
// ---------------------------------------------------------------
function computeDesiredRegime(vaultState: {
  regime: { basisActive?: unknown; lendingOnly?: unknown; safeMode?: unknown };
  fundingTwap: number[];
  oiSnapshots: bigint[];
  oiSnapshotIdx: number;
}): Regime {
  const currentRegime =
    "basisActive" in vaultState.regime
      ? Regime.BasisActive
      : "lendingOnly" in vaultState.regime
      ? Regime.LendingOnly
      : Regime.SafeMode;

  // Compute 24h TWAP from ring buffer (matches VaultState::funding_twap_24h).
  const twap = Math.round(
    vaultState.fundingTwap.reduce((a: number, b: number) => a + b, 0) / 3
  );

  // Compute OI delta (matches VaultState::oi_delta_pct_x100).
  const idx = vaultState.oiSnapshotIdx;
  const oldest = vaultState.oiSnapshots[idx % 4];
  const newest = vaultState.oiSnapshots[(idx + 3) % 4];
  const oiDelta =
    oldest && oldest > 0n
      ? Number(((newest - oldest) * 10000n) / oldest)
      : null;

  log(`Regime eval: twap=${twap} (entry=${THRESHOLDS.ENTRY_TWAP} exit=${THRESHOLDS.EXIT_TWAP}) oiDelta=${oiDelta}`);

  // SafeMode conditions: TWAP negative for 2 consecutive periods.
  const twoNegative =
    vaultState.fundingTwap[1] < 0 && vaultState.fundingTwap[2] < 0;
  if (twoNegative) {
    log("→ SafeMode: 2 consecutive negative funding periods");
    return Regime.SafeMode;
  }

  // BasisActive entry: TWAP > +0.020%/8h AND OI not dropping > 10%.
  if (
    twap > THRESHOLDS.ENTRY_TWAP &&
    (oiDelta === null || oiDelta >= THRESHOLDS.OI_DROP_PCT)
  ) {
    log("→ BasisActive: TWAP above entry threshold, OI stable");
    return Regime.BasisActive;
  }

  // LendingOnly: 2 consecutive periods below exit threshold OR OI dropping > 10%.
  const twapWeakening = vaultState.fundingTwap[1] < THRESHOLDS.EXIT_TWAP
    && vaultState.fundingTwap[2] < THRESHOLDS.EXIT_TWAP;
  if (
    twapWeakening ||
    (oiDelta !== null && oiDelta < THRESHOLDS.OI_DROP_PCT)
  ) {
    log("→ LendingOnly: 2 consecutive weak periods or OI dropping");
    return Regime.LendingOnly;
  }

  // No change — stay in current regime.
  log(`→ Stay in current regime: ${Regime[currentRegime]}`);
  return currentRegime;
}

// ---------------------------------------------------------------
// Main regime evaluation loop — one full run per cron tick.
// ---------------------------------------------------------------
async function runOnce(): Promise<void> {
  log("=== RegimeGuard bot tick ===");

  if (!config.vaultAddress) {
    throw new Error(
      "VAULT_ADDRESS not set. Run scripts/01-create-vault.ts first."
    );
  }

  // ------------------------------------------------------------------
  // Step 1: Fetch + push latest funding rate.
  // ------------------------------------------------------------------
  const { rateBpsScaled, timestamp } = await withRetry(
    () => fetchLatestFundingRate(),
    "fetchLatestFundingRate"
  );
  log(`Funding rate: ${rateBpsScaled} (ts=${timestamp})`);

  const fundingTx = await withRetry(
    () => callUpdateFunding(rateBpsScaled),
    "callUpdateFunding"
  );
  log(`update_funding tx: ${fundingTx}`);

  // ------------------------------------------------------------------
  // Step 2: Read + push OI snapshot.
  // ------------------------------------------------------------------
  const oi = await withRetry(
    () => fetchSolPerpOpenInterest(),
    "fetchSolPerpOpenInterest"
  );
  log(`OI snapshot: ${oi.toString()}`);

  const oiTx = await withRetry(
    () => callSnapshotOi(oi),
    "callSnapshotOi"
  );
  log(`snapshot_oi tx: ${oiTx}`);

  // ------------------------------------------------------------------
  // Step 3: Read current vault state.
  // ------------------------------------------------------------------
  const vaultState = await withRetry(
    () => fetchVaultState(),
    "fetchVaultState"
  );

  const currentRegime =
    "basisActive" in vaultState.regime
      ? Regime.BasisActive
      : "lendingOnly" in vaultState.regime
      ? Regime.LendingOnly
      : Regime.SafeMode;

  log(`Current regime: ${Regime[currentRegime]}, emergency_pause=${vaultState.emergencyPause}`);

  if (vaultState.emergencyPause) {
    log("🛑 Emergency pause active — skipping regime evaluation");
    return;
  }

  // ------------------------------------------------------------------
  // Step 4: Compute desired regime.
  // ------------------------------------------------------------------
  const desiredRegime = computeDesiredRegime(vaultState);
  log(`Desired regime: ${Regime[desiredRegime]}`);

  // ------------------------------------------------------------------
  // Step 5: Attempt regime transition if needed.
  // All circuit breakers enforced on-chain — this may revert.
  // ------------------------------------------------------------------
  let regimeChanged = false;
  if (desiredRegime !== currentRegime) {
    log(`Requesting transition: ${Regime[currentRegime]} → ${Regime[desiredRegime]}`);

    const nav = await getVaultNav(config.vaultAddress);

    // Compute health factor from vault state instead of hardcoding u64::MAX.
    // In BasisActive with an open Drift position, health_factor_bps = (NAV / position_notional) * 10_000.
    // When no position is open, pass u64::MAX so the on-chain CB is a no-op.
    let healthFactorBps: bigint;
    const positionNotional = BigInt(vaultState.driftPositionNotional?.toString() ?? "0");
    if (currentRegime === Regime.BasisActive && positionNotional > 0n) {
      healthFactorBps = (nav * 10000n) / positionNotional;
      log(`Health factor: ${healthFactorBps} bps (nav=${nav}, position=${positionNotional})`);
    } else {
      healthFactorBps = BigInt("18446744073709551615"); // u64::MAX — no position open
    }

    try {
      const transitionTx = await callTransitionRegime(
        desiredRegime,
        nav,
        healthFactorBps
      );
      log(`✅ transition_regime tx: ${transitionTx}`);
      regimeChanged = true;
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      // Circuit breakers are expected to fire — these are NOT bot bugs.
      if (
        msg.includes("CooldownNotElapsed") ||
        msg.includes("AlreadyInTargetRegime")
      ) {
        log(`⏳ Transition blocked (on-chain CB): ${msg}`);
      } else if (msg.includes("EmergencyPaused")) {
        log("🛑 Emergency pause active — cannot transition");
      } else {
        // Unexpected error — alert but don't crash.
        log(`⚠️  transition_regime error: ${msg}`);
        await sendAlert(`RegimeGuard transition error: ${msg}`);
      }
    }
  }

  // ------------------------------------------------------------------
  // Step 6: Execute rebalance if regime changed or there is idle USDC.
  // ------------------------------------------------------------------
  if (regimeChanged) {
    if (!config.lendingStrategy) {
      log("⚠️  LENDING_STRATEGY_ADDRESS not set — skipping rebalance");
    } else {
      await withRetry(
        () =>
          executeRebalance(
            desiredRegime,
            config.vaultAddress!,
            config.lendingStrategy!,
            config.driftStrategy
          ),
        "executeRebalance"
      );
    }
  }

  // ------------------------------------------------------------------
  // Step 7: Update NAV checkpoint.
  // ------------------------------------------------------------------
  const nav = await getVaultNav(config.vaultAddress);
  const navTx = await withRetry(
    () => callUpdateNav(nav),
    "callUpdateNav"
  );
  log(`update_nav tx: ${navTx} nav=${formatUsdc(nav)}`);

  log(`=== Tick complete. Regime: ${Regime[desiredRegime]} NAV: ${formatUsdc(nav)} ===`);
}

// ---------------------------------------------------------------
// Entry point — called by Railway cron runner.
// ---------------------------------------------------------------
async function main(): Promise<void> {
  try {
    await runOnce();
    process.exit(0);
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    log(`💥 Fatal error: ${msg}`);
    await sendAlert(`RegimeGuard bot FATAL: ${msg}`);
    process.exit(1);
  }
}

main();
