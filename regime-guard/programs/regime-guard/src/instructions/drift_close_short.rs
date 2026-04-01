use anchor_lang::prelude::*;
use anchor_lang::solana_program::instruction::Instruction;
use anchor_lang::solana_program::program::invoke_signed;

use crate::drift::{OrderParams, PLACE_AND_TAKE_PERP_ORDER_DISCRIMINATOR};
use crate::error::VaultError;
use crate::events::RebalanceExecuted;
use crate::state::VaultState;

// ---------------------------------------------------------------------------
// drift_close_short — Close the delta-neutral short SOL-PERP on Drift.
//
// Capital flow (BasisActive exit, step 1 of 2 — before jupiter_swap):
//   Close Drift short position → USDC returned to vault's Drift margin account
//   Then: call jupiter_swap JitoSOL→USDC to liquidate spot JitoSOL hedge.
//
// `base_asset_amount` — SOL to close (Drift base units, 10^9 per SOL).
//   Pass u64::MAX to instruct Drift to close the full position.
//
// After this call:
//   vault.drift_position_notional = 0
//   vault.spot_jitosol_held remains set until jupiter_swap JitoSOL→USDC runs.
// ---------------------------------------------------------------------------

/// Action tag for RebalanceExecuted event (32 bytes).
const ACTION_CLOSE_DRIFT_SHORT: [u8; 32] =
    *b"close_drift_short\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00";

pub fn handler(ctx: Context<DriftCloseShort>, base_asset_amount: u64) -> Result<()> {
    let vault = &ctx.accounts.vault_state;

    // Emergency pause blocks all capital movement.
    require!(!vault.emergency_pause, VaultError::EmergencyPaused);

    // Must have an open Drift position to close.
    require!(
        vault.drift_position_notional > 0,
        VaultError::NoPositionToClose
    );

    let usdc_notional = vault.drift_position_notional;

    // Build reduce-only market close instruction.
    // Closing a short requires a Long order with reduce_only = true.
    let params = OrderParams::market_close_short(base_asset_amount);

    let mut ix_data = PLACE_AND_TAKE_PERP_ORDER_DISCRIMINATOR.to_vec();
    params.serialize(&mut ix_data)?;

    let account_metas: Vec<anchor_lang::solana_program::instruction::AccountMeta> = vec![
        // 0. Drift State PDA (readonly)
        anchor_lang::solana_program::instruction::AccountMeta::new_readonly(
            ctx.accounts.drift_state.key(),
            false,
        ),
        // 1. Vault's Drift User account (mut)
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.drift_user.key(),
            false,
        ),
        // 2. Vault's Drift User Stats account (mut)
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.drift_user_stats.key(),
            false,
        ),
        // 3. Authority = vault PDA (signer)
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.vault_state.key(),
            true,
        ),
        // 4. Drift Signer PDA (readonly)
        anchor_lang::solana_program::instruction::AccountMeta::new_readonly(
            ctx.accounts.drift_signer.key(),
            false,
        ),
        // 5. SOL oracle (readonly)
        anchor_lang::solana_program::instruction::AccountMeta::new_readonly(
            ctx.accounts.sol_oracle.key(),
            false,
        ),
        // 6. SOL-PERP market account (mut)
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.perp_market.key(),
            false,
        ),
        // 7. USDC spot market account (readonly) — required for collateral accounting
        anchor_lang::solana_program::instruction::AccountMeta::new_readonly(
            ctx.accounts.usdc_spot_market.key(),
            false,
        ),
    ];

    let ix = Instruction {
        program_id: ctx.accounts.drift_program.key(),
        accounts: account_metas,
        data: ix_data,
    };

    let vault_bump = ctx.bumps.vault_state;
    let bump_slice = [vault_bump];
    let seeds: &[&[u8]] = &[b"vault-state", &bump_slice];

    invoke_signed(
        &ix,
        &[
            ctx.accounts.drift_state.to_account_info(),
            ctx.accounts.drift_user.to_account_info(),
            ctx.accounts.drift_user_stats.to_account_info(),
            ctx.accounts.vault_state.to_account_info(),
            ctx.accounts.drift_signer.to_account_info(),
            ctx.accounts.sol_oracle.to_account_info(),
            ctx.accounts.perp_market.to_account_info(),
            ctx.accounts.usdc_spot_market.to_account_info(),
            ctx.accounts.drift_program.to_account_info(),
        ],
        &[seeds],
    )?;

    // Zero out drift_position_notional after successful close.
    // spot_jitosol_held remains set — caller must run jupiter_swap JitoSOL→USDC next.
    let vault = &mut ctx.accounts.vault_state;
    vault.drift_position_notional = 0;

    emit!(RebalanceExecuted {
        regime: vault.regime,
        action: ACTION_CLOSE_DRIFT_SHORT,
        amount_usdc: usdc_notional,
        drag_bps_this_op: 0, // realised PnL drag tracked at accounting level
    });

    msg!(
        "Drift short closed — notional_closed={} USDC lamports",
        usdc_notional,
    );
    Ok(())
}

#[derive(Accounts)]
pub struct DriftCloseShort<'info> {
    pub admin: Signer<'info>,

    #[account(
        mut,
        seeds = [b"vault-state"],
        bump,
        has_one = admin @ VaultError::Unauthorized
    )]
    pub vault_state: Account<'info, VaultState>,

    // --- Drift accounts (validated by Drift program) ---

    /// CHECK: Drift global State PDA — validated by Drift program.
    pub drift_state: UncheckedAccount<'info>,

    /// CHECK: Vault's Drift User PDA — validated by Drift program.
    #[account(mut)]
    pub drift_user: UncheckedAccount<'info>,

    /// CHECK: Vault's Drift UserStats PDA — validated by Drift program.
    #[account(mut)]
    pub drift_user_stats: UncheckedAccount<'info>,

    /// CHECK: Drift global Signer PDA — validated by Drift program.
    pub drift_signer: UncheckedAccount<'info>,

    /// CHECK: Pyth SOL oracle — validated by Drift program.
    pub sol_oracle: UncheckedAccount<'info>,

    /// CHECK: SOL-PERP PerpMarket account — validated by Drift program.
    #[account(mut)]
    pub perp_market: UncheckedAccount<'info>,

    /// CHECK: USDC SpotMarket account — required for collateral accounting.
    pub usdc_spot_market: UncheckedAccount<'info>,

    /// CHECK: Drift v2 program — verified by program ID constraint.
    #[account(
        constraint = drift_program.key().to_string() == crate::drift::DRIFT_PROGRAM_ID
            @ VaultError::InvalidProgramId
    )]
    pub drift_program: UncheckedAccount<'info>,
}
