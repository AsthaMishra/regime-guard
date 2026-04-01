use anchor_lang::prelude::*;

use crate::error::VaultError;
use crate::state::VaultState;

/// Checkpoint the vault NAV for the 24h drawdown circuit breaker.
/// Called by the bot once per day (Railway cron, every 24h).
///
/// `nav` is the total vault value in USDC lamports (6 decimal places).
///
/// Records last_nav_update_ts so the bot can verify the checkpoint is fresh.
///
/// nav is submitted by the admin bot and used only for the drawdown circuit
/// breaker comparison (nav_24h_ago). A falsified low value only triggers
/// SafeMode — it cannot enable unsafe transitions.
pub fn handler(ctx: Context<UpdateNav>, nav: u64) -> Result<()> {
    let vault = &mut ctx.accounts.vault_state;
    let clock = Clock::get()?;
    let now = clock.unix_timestamp;

    // Admin identity enforced by has_one = admin on the account constraint.
    vault.nav_24h_ago = nav;
    vault.last_nav_update_ts = now;

    msg!(
        "NAV checkpoint updated — nav_24h_ago: {} USDC lamports  ts: {}",
        nav,
        now
    );
    Ok(())
}

#[derive(Accounts)]
pub struct UpdateNav<'info> {
    pub admin: Signer<'info>,

    #[account(
        mut,
        seeds = [b"vault-state"],
        bump,
        has_one = admin @ VaultError::Unauthorized
    )]
    pub vault_state: Account<'info, VaultState>,
}
