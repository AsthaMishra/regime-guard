use anchor_lang::prelude::*;

use crate::state::Regime;

/// Emitted on every successful regime transition (including drawdown-forced SafeMode).
#[event]
pub struct RegimeChanged {
    /// Regime before the transition.
    pub from: Regime,
    /// Regime after the transition.
    pub to: Regime,
    /// Unix timestamp of the transition.
    pub timestamp: i64,
    /// 24h funding TWAP at time of transition (rate_bps_scaled = rate_pct * 10_000).
    pub twap_bps: i64,
    /// OI 24h delta percentage × 100 (e.g. −10% = −1000). None encoded as i64::MIN.
    pub oi_delta_pct_x100: i64,
    /// Cumulative switch count after this transition.
    pub total_switches: u32,
}

/// Emitted on every execute_rebalance call.
#[event]
pub struct RebalanceExecuted {
    /// Regime at time of rebalance.
    pub regime: Regime,
    /// Short description of the action taken (e.g. "deposit_kamino", "open_drift_short").
    pub action: [u8; 32],
    /// USDC lamports involved in the action (0 if not applicable).
    pub amount_usdc: u64,
    /// Friction incurred by this specific operation in basis points.
    pub drag_bps_this_op: u64,
}

/// Emitted when the emergency_pause flag is set or cleared.
#[event]
pub struct EmergencyPause {
    /// true = vault is being paused, false = vault is being unpaused.
    pub paused: bool,
    /// Unix timestamp of the action.
    pub timestamp: i64,
    /// Admin pubkey that triggered the pause.
    pub admin: Pubkey,
}

/// Emitted when a user deposits USDC into the vault.
#[event]
pub struct UserDeposited {
    pub user: Pubkey,
    pub amount: u64,
    pub deposit_ts: i64,
    pub unlock_ts: i64,
}

/// Emitted when a user withdraws USDC from the vault after lockup expires.
#[event]
pub struct UserWithdrawn {
    pub user: Pubkey,
    pub amount: u64,
    pub timestamp: i64,
}
