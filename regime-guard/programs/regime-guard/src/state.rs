use anchor_lang::prelude::*;

// ---------------------------------------------------------------------------
// Funding rate unit: rate_bps_scaled = rate_in_percent * 10_000
//   e.g.  +0.01%/8h  →  100
//         +0.005%/8h  →   50
//         -0.05%/8h   → -500
// These thresholds are calibrated from a 22-month backtest (Jan 2024 – Nov 2025)
// — see backtest/calibration.py for the grid search that produced them.
// Best Sharpe = 19.50 at entry=0.020%/8h, exit=0.003%/8h (with 40/40/20 capital split).
// ---------------------------------------------------------------------------
pub const ENTRY_TWAP_THRESHOLD: i64 = 200; // +0.020%/8h (calibrated optimum)
pub const EXIT_TWAP_THRESHOLD: i64 = 30;   // +0.003%/8h
pub const COOLDOWN_SECS: i64 = 43_200; // 12 hours — non-bypassable on-chain

// Drawdown circuit breaker: force SafeMode if NAV drops > 1% in 24h.
// NAV is denominated in USDC lamports (6 decimals).
// nav_current is passed by the bot and validated against nav_24h_ago on-chain.
// The bot cannot benefit from a falsified NAV: a low value would only
// trigger the drawdown circuit breaker (SafeMode), never allow unsafe transitions.
pub const DRAWDOWN_BPS: u64 = 100; // 1% expressed as basis points
pub const BPS_DENOMINATOR: u64 = 10_000;

// ---------------------------------------------------------------------------
// User lockup constants
// ---------------------------------------------------------------------------

/// 3-month lock duration in seconds (90 days).
/// Users cannot withdraw before this period elapses from their deposit timestamp.
pub const LOCK_DURATION_SECS: i64 = 90 * 24 * 60 * 60; // 7_776_000 seconds

// ---------------------------------------------------------------------------
// Lending protocol constants
// ---------------------------------------------------------------------------

/// Kamino Lend program ID (mainnet).
/// Verify: https://app.kamino.finance — klend program.
pub const KAMINO_PROGRAM_ID: &str = "KLend2g3cP87fffoy8q1mQqGKjrxjC8boSyAYavgmjD";

/// Marginfi v2 program ID (mainnet).
/// Verify: https://app.marginfi.com — marginfi-v2 program.
pub const MARGINFI_PROGRAM_ID: &str = "MFv2hWf31Z9kbCa1snEPYctwafyhdvnV7FZnsebVacA";

/// JitoSOL mint address (mainnet).
/// The vault holds JitoSOL (not raw SOL) as the BasisActive spot hedge
/// to capture ~7-8% staking + MEV yield on the otherwise-idle 40% leg.
/// Verify: https://www.jito.network/staking/
pub const JITOSOL_MINT: &str = "J1toso1uCk3RLmjorhTtrVwY9HJ7X8V9yYac6Y7kGCPn";

/// Flat swap cost for lending protocol rotation in basis points.
/// 15 bps = 0.15% of capital. Used in the 3-day payback gate.
pub const SWAP_COST_BPS: u64 = 15;

/// The vault state account — one per deployed vault instance.
#[account]
pub struct VaultState {
    /// Admin pubkey: the deployer / bot keypair allowed to call permissioned instructions.
    /// (was: authority — renamed to match strategy spec)
    pub admin: Pubkey,

    /// Current operating regime.
    pub regime: Regime,

    /// Unix timestamp of the last successful regime switch.
    /// Cooldown is enforced as: now - last_switch_ts >= cooldown_secs.
    pub last_switch_ts: i64,

    /// Last 3 × 8h funding rates in rate_bps_scaled units (ring, oldest→newest).
    /// Updated by update_funding every 8h before calling transition_regime.
    pub funding_twap: [i64; 3],

    /// Last 4 × 6h open-interest snapshots from the Drift PerpMarket account.
    /// Ring buffer — oi_snapshot_idx points to the NEXT write slot (= oldest slot).
    pub oi_snapshots: [u64; 4],

    /// Ring-buffer write pointer for oi_snapshots (0–3).
    pub oi_snapshot_idx: u8,

    /// Cooldown duration in seconds (initialised to COOLDOWN_SECS = 43 200).
    pub cooldown_secs: i64,

    /// Vault NAV captured 24h ago (USDC lamports).
    /// Used by the drawdown circuit breaker in transition_regime.
    pub nav_24h_ago: u64,

    // -----------------------------------------------------------------------
    // Lending tracking fields.
    // -----------------------------------------------------------------------

    /// USDC lamports currently deposited into Kamino Lend.
    pub kamino_deposited: u64,

    /// USDC lamports currently deposited into Marginfi.
    pub marginfi_deposited: u64,

    /// Which single protocol is used in SafeMode (highest-APY at time of switch).
    pub primary_protocol: LendingProtocol,

    /// Set to true by rotate_lending gate, cleared on the next deposit.
    /// Prevents deposit_kamino / deposit_marginfi from being called during
    /// a rotation without first passing the 3-day payback gate.
    pub rotation_approved: bool,

    // -----------------------------------------------------------------------
    // New fields required by final spec.
    // -----------------------------------------------------------------------

    /// Unix timestamp of the last update_funding call.
    /// snapshot_oi requires this to be < 10 800s ago (3h freshness guard).
    pub last_funding_update_ts: i64,

    /// Unix timestamp of the last update_nav call.
    /// Allows the bot to verify the drawdown checkpoint is fresh.
    pub last_nav_update_ts: i64,

    /// Notional USDC lamports of the open Drift short position.
    /// Used by the position-cap circuit breaker (≤ 40% of vault total).
    pub drift_position_notional: u64,

    /// JitoSOL lamports currently held as the BasisActive price hedge.
    /// 1:1 delta-neutral counterpart to drift_position_notional.
    /// JitoSOL (instead of raw SOL) captures ~7-8% staking + MEV yield
    /// on the otherwise-idle spot hedge leg.
    pub spot_jitosol_held: u64,

    /// Cumulative friction tracker in basis points (all swap + funding drag).
    pub total_drag_bps: u64,

    /// Total number of successful regime switches since vault initialisation.
    pub total_switches: u32,

    /// When true, all permissioned instructions are rejected except emergency_pause itself.
    pub emergency_pause: bool,

    /// PDA bump — stored for CPI signing without recomputing.
    pub bump: u8,
}

impl VaultState {
    /// Anchor discriminator (8) + all fields + padding to 256.
    pub const LEN: usize = 8   // discriminator
        + 32   // admin
        + 1    // regime
        + 8    // last_switch_ts
        + 24   // funding_twap  [i64; 3]
        + 32   // oi_snapshots  [u64; 4]
        + 1    // oi_snapshot_idx
        + 8    // cooldown_secs
        + 8    // nav_24h_ago
        + 8    // kamino_deposited
        + 8    // marginfi_deposited
        + 1    // primary_protocol
        + 1    // rotation_approved
        + 8    // last_funding_update_ts
        + 8    // last_nav_update_ts
        + 8    // drift_position_notional
        + 8    // spot_jitosol_held
        + 8    // total_drag_bps
        + 4    // total_switches
        + 1    // emergency_pause
        + 1    // bump
        + 62;  // padding to 256

    // -----------------------------------------------------------------------
    // Pure helper — compute 24h TWAP from the three stored 8h rates.
    // Returns the arithmetic mean in rate_bps_scaled units.
    // -----------------------------------------------------------------------
    pub fn funding_twap_24h(&self) -> i64 {
        let sum: i64 = self.funding_twap.iter().sum();
        sum / 3
    }

    // -----------------------------------------------------------------------
    // Pure helper — compute OI 24h delta as a signed percentage * 100.
    // Compares oldest snapshot vs newest snapshot in the ring buffer.
    // Returns None if the ring buffer has not yet been populated.
    // function -> How much has Open Interest changed over the last 24h, as a percentage?
    // -----------------------------------------------------------------------
    pub fn oi_delta_pct_x100(&self) -> Option<i64> {
        let oldest_idx = self.oi_snapshot_idx as usize;
        let newest_idx = (oldest_idx + 3) % 4;
        let oldest = self.oi_snapshots[oldest_idx];
        let newest = self.oi_snapshots[newest_idx];
        if oldest == 0 {
            return None; // ring buffer not yet populated
        }
        // delta_pct_x100 = ((newest - oldest) * 10_000) / oldest
        // scaled by 10_000 so integer math preserves two decimal places of precision.
        // −10% drop → −1000,  −9.5% drop → −950, etc.
        let delta = (newest as i128 - oldest as i128) * 10_000 / oldest as i128;
        Some(delta as i64)
    }

    /// Total USDC lamports currently deployed across both lending protocols.
    pub fn total_lending_deposited(&self) -> u64 {
        self.kamino_deposited.saturating_add(self.marginfi_deposited)
    }

    /// Approximate total NAV across all positions (USDC lamports).
    /// Includes lending deposits + Drift short notional.
    /// Excludes accrued interest and JitoSOL staking gains (reported at next settle).
    /// Used by the Ranger adaptor to return NAV after deposit/withdraw.
    pub fn total_nav_approx(&self) -> u64 {
        self.total_lending_deposited()
            .saturating_add(self.drift_position_notional)
    }
}

/// The three operating regimes.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Regime {
    /// 40% SOL spot + equivalent short SOL-PERP on Drift.
    /// Capital flow on entry: USDC → Jupiter swap → SOL spot, open Drift short.
    /// Capital flow on exit:  close Drift short → Jupiter SOL → USDC → lending.
    BasisActive,

    /// 100% USDC split across Kamino + Marginfi at best available APY.
    /// Rotation between protocols gated by the 3-day payback rule (on-chain).
    LendingOnly,

    /// 100% USDC in the single highest-APY lending protocol.
    /// No perp exposure whatsoever.
    SafeMode,
}

/// Which lending protocol currently holds vault USDC.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum LendingProtocol {
    Kamino,
    Marginfi,
}

/// Per-user deposit receipt — tracks deposit amount and lock start time.
/// PDA seeds: [b"user-receipt", user_pubkey, vault_state_pubkey].
#[account]
pub struct UserReceipt {
    /// The depositor's wallet pubkey.
    pub user: Pubkey,
    /// USDC lamports deposited by this user.
    pub deposited_amount: u64,
    /// Unix timestamp when the deposit was made (lock starts here).
    pub deposit_ts: i64,
    /// PDA bump.
    pub bump: u8,
}

impl UserReceipt {
    pub const LEN: usize = 8   // discriminator
        + 32   // user
        + 8    // deposited_amount
        + 8    // deposit_ts
        + 1    // bump
        + 7;   // padding to 64
}
