use anchor_lang::prelude::*;

use crate::error::VaultError;
use crate::state::VaultState;

// Freshness window: funding data must have been updated within the last 3h (10 800s).
const FUNDING_FRESHNESS_SECS: i64 = 10_800;

/// Record one OI snapshot from the Drift SOL-PERP PerpMarket account.
/// Called by the TypeScript bot every 6h (Railway cron).
/// The bot reads OI via: connection.getAccountInfo(perpMarketAddress)
///
/// Maintains a 4-slot ring buffer covering the last 24h of OI readings.
/// The write pointer (oi_snapshot_idx) always points to the NEXT write slot,
/// which is also the OLDEST data — used in the OI 24h delta calculation.
///
/// Freshness guard: requires update_funding to have been called within the
/// last 3h so the OI snapshot is paired with fresh funding data.
pub fn handler(ctx: Context<SnapshotOi>, oi: u64) -> Result<()> {
    let vault = &mut ctx.accounts.vault_state;
    let clock = Clock::get()?;
    let now = clock.unix_timestamp;

    // Admin identity enforced by has_one = admin on the account constraint.
    // Freshness guard: reject if funding data is more than 3h old.
    // Allows last_funding_update_ts == 0 on initial setup (skip check).
    if vault.last_funding_update_ts > 0 {
        require!(
            now - vault.last_funding_update_ts < FUNDING_FRESHNESS_SECS,
            VaultError::TwapDataStale
        );
    }

    let idx = vault.oi_snapshot_idx as usize;
    vault.oi_snapshots[idx] = oi;
    vault.oi_snapshot_idx = ((idx + 1) % 4) as u8;

    msg!(
        "OI snapshot recorded — slot: {}, oi: {}, next_ptr: {}",
        idx,
        oi,
        vault.oi_snapshot_idx
    );
    Ok(())
}

#[derive(Accounts)]
pub struct SnapshotOi<'info> {
    pub admin: Signer<'info>,

    #[account(
        mut,
        seeds = [b"vault-state"],
        bump,
        has_one = admin @ VaultError::Unauthorized
    )]
    pub vault_state: Account<'info, VaultState>,
}
