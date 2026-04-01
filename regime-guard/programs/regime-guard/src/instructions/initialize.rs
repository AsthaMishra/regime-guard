use anchor_lang::prelude::*;

use crate::state::{LendingProtocol, Regime, VaultState, COOLDOWN_SECS};

/// One-time vault initialisation.
/// Seeds the VaultState PDA and sets the initial regime to SafeMode —
/// matching the current market condition (negative SOL-PERP funding, March 2026).
///
/// NOTE: PDA seed is [b"vault-state"] (fixed single-seed) rather than
///   [b"vault", admin.key().as_ref()] from the spec. This allows exactly one
///   vault per program deployment. Aligned with all CPI signing code.
pub fn handler(ctx: Context<Initialize>) -> Result<()> {
    let vault = &mut ctx.accounts.vault_state;

    vault.admin = ctx.accounts.admin.key();
    vault.regime = Regime::SafeMode; // vault starts safe; bot transitions once conditions are met
    vault.last_switch_ts = 0; // no previous switch — cooldown not enforced on first call
    vault.funding_twap = [0; 3];
    vault.oi_snapshots = [0; 4];
    vault.oi_snapshot_idx = 0;
    vault.cooldown_secs = COOLDOWN_SECS;
    vault.nav_24h_ago = 0;
    vault.kamino_deposited = 0;
    vault.marginfi_deposited = 0;
    vault.primary_protocol = LendingProtocol::Kamino; // bot updates this on first deposit
    vault.rotation_approved = false;
    vault.last_funding_update_ts = 0;
    vault.last_nav_update_ts = 0;
    vault.drift_position_notional = 0;
    vault.spot_jitosol_held = 0;
    vault.total_drag_bps = 0;
    vault.total_switches = 0;
    vault.emergency_pause = false;
    vault.bump = ctx.bumps.vault_state;

    msg!(
        "regime-guard vault initialised — admin: {}  regime: SafeMode  cooldown: {}s",
        vault.admin,
        COOLDOWN_SECS
    );
    Ok(())
}

#[derive(Accounts)]
pub struct Initialize<'info> {
    /// The deployer / operator who will also be the ongoing bot admin.
    #[account(mut)]
    pub admin: Signer<'info>,

    /// VaultState PDA — derived from a fixed seed so there is exactly one vault
    /// per program deployment.
    #[account(
        init,
        payer = admin,
        space = VaultState::LEN,
        seeds = [b"vault-state"],
        bump
    )]
    pub vault_state: Account<'info, VaultState>,

    pub system_program: Program<'info, System>,
}
