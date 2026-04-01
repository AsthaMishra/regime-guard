use anchor_lang::prelude::*;

use crate::error::VaultError;
use crate::events::EmergencyPause as EmergencyPauseEvent;
use crate::state::{Regime, VaultState};

/// Admin-only killswitch.
///
/// When `paused = true`:
///   - Sets emergency_pause = true on VaultState.
///   - Forces regime to SafeMode (no perp exposure while paused).
///   - Zeroes drift_position_notional and spot_jitosol_held (tracking only —
///     actual position unwind CPIs must be sent separately by the bot).
///   - All other permissioned instructions check emergency_pause first and
///     reject with EmergencyPaused.
///
/// When `paused = false`:
///   - Clears emergency_pause flag.
///   - Regime remains SafeMode — bot must explicitly transition via
///     transition_regime once conditions are verified.
///
/// Emits EmergencyPause event in both cases for on-chain audit trail.
pub fn handler(ctx: Context<EmergencyPauseCtx>, paused: bool) -> Result<()> {
    let vault = &mut ctx.accounts.vault_state;
    let clock = Clock::get()?;
    let now = clock.unix_timestamp;

    // Admin identity enforced by has_one = admin on the account constraint.
    vault.emergency_pause = paused;

    if paused {
        // Force SafeMode — no perp exposure while paused.
        // Bot is responsible for actually closing positions via CPI in the
        // same or a subsequent transaction.
        vault.regime = Regime::SafeMode;
        vault.drift_position_notional = 0; // mark as closed (tracking)
        vault.spot_jitosol_held = 0;       // mark as closed (tracking)
        msg!("EMERGENCY PAUSE ACTIVATED — vault forced to SafeMode");
    } else {
        msg!("Emergency pause cleared — vault remains in SafeMode until manually transitioned");
    }

    emit!(EmergencyPauseEvent {
        paused,
        timestamp: now,
        admin: ctx.accounts.admin.key(),
    });

    Ok(())
}

#[derive(Accounts)]
pub struct EmergencyPauseCtx<'info> {
    pub admin: Signer<'info>,

    #[account(
        mut,
        seeds = [b"vault-state"],
        bump,
        has_one = admin @ VaultError::Unauthorized
    )]
    pub vault_state: Account<'info, VaultState>,
}
