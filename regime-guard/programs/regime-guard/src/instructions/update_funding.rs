use anchor_lang::prelude::*;

use crate::error::VaultError;
use crate::state::VaultState;

/// Push one 8h funding rate observation into the TWAP ring buffer.
/// Called by the TypeScript bot every 8h after fetching from:
///   https://data.api.drift.trade/fundingRates?symbol=SOL-PERP
///
/// `rate` must be encoded as rate_bps_scaled = rate_in_percent * 10_000
///   e.g. +0.01%/8h → 100,  -0.05%/8h → -500
///
/// The buffer [oldest, middle, newest] is shifted left on each call:
///   [0, 1, 2] → [1, 2, rate]
/// This means funding_twap[2] is always the most recent period.
///
/// Records last_funding_update_ts — required by snapshot_oi freshness check.
pub fn handler(ctx: Context<UpdateFunding>, rate: i64) -> Result<()> {
    let vault = &mut ctx.accounts.vault_state;
    let clock = Clock::get()?;
    let now = clock.unix_timestamp;

    // Admin identity enforced by has_one = admin on the account constraint.
    // Shift window left, append new rate at the end.
    vault.funding_twap[0] = vault.funding_twap[1];
    vault.funding_twap[1] = vault.funding_twap[2];
    vault.funding_twap[2] = rate;

    // Record timestamp for the snapshot_oi freshness guard.
    vault.last_funding_update_ts = now;

    msg!(
        "funding rate updated — buffer: [{}, {}, {}]  24h TWAP: {}  ts: {}",
        vault.funding_twap[0],
        vault.funding_twap[1],
        vault.funding_twap[2],
        vault.funding_twap_24h(),
        now
    );
    Ok(())
}

#[derive(Accounts)]
pub struct UpdateFunding<'info> {
    pub admin: Signer<'info>,

    #[account(
        mut,
        seeds = [b"vault-state"],
        bump,
        has_one = admin @ VaultError::Unauthorized
    )]
    pub vault_state: Account<'info, VaultState>,
}
