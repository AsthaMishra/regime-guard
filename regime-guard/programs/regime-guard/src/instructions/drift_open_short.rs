use anchor_lang::prelude::*;
use anchor_lang::solana_program::instruction::Instruction;
use anchor_lang::solana_program::program::invoke_signed;
use anchor_spl::token::TokenAccount;

use crate::drift::{OrderParams, DRIFT_PROGRAM_ID, PLACE_AND_TAKE_PERP_ORDER_DISCRIMINATOR};
use crate::error::VaultError;
use crate::events::RebalanceExecuted;
use crate::state::{Regime, VaultState, BPS_DENOMINATOR};

// ---------------------------------------------------------------------------
// drift_open_short — Open a delta-neutral short SOL-PERP on Drift.
//
// Capital flow (BasisActive entry, step 2 of 2 — after jupiter_swap):
//   Vault USDC (40% of total) → Drift margin → open short SOL-PERP
//   notional = usdc_amount (USDC lamports, 6 decimals)
//   base_asset_amount = SOL to short (Drift base units, 10^9 per SOL)
//
// The bot computes base_asset_amount from the Jupiter swap output:
//   base_asset_amount ≈ jitosol_received * jitosol_sol_ratio (lamports)
//   This keeps the hedge 1:1 with the JitoSOL spot leg's SOL-equivalent value.
//   JitoSOL tracks SOL price, so shorting SOL-PERP is the correct delta hedge.
//
// On-chain enforced position cap: usdc_amount ≤ 40% of vault USDC balance.
// ---------------------------------------------------------------------------

/// Action tag for RebalanceExecuted event (32 bytes).
const ACTION_OPEN_DRIFT_SHORT: [u8; 32] =
    *b"open_drift_short\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00";

/// Position cap: each leg ≤ 40% of vault capital.
const POSITION_CAP_BPS: u64 = 4_000; // 40% in bps

pub fn handler(
    ctx: Context<DriftOpenShort>,
    // USDC notional size of the position (lamports, 6 decimals).
    usdc_amount: u64,
    // SOL to short in Drift base units (10^9 per SOL). Should equal sol_received
    // from the corresponding jupiter_swap USDC→SOL call.
    base_asset_amount: u64,
) -> Result<()> {
    let vault = &ctx.accounts.vault_state;

    // Must be in BasisActive regime.
    require!(
        vault.regime == Regime::BasisActive,
        VaultError::WrongRegime
    );

    // Emergency pause blocks all capital movement.
    require!(!vault.emergency_pause, VaultError::EmergencyPaused);

    // Position cap: usdc_amount ≤ 40% of vault USDC ATA balance.
    // This mirrors the transition_regime position-cap circuit breaker and
    // provides a second, independent on-chain enforcement at execution time.
    let vault_usdc_balance = ctx.accounts.vault_usdc_ata.amount;
    let max_leg = vault_usdc_balance
        .checked_mul(POSITION_CAP_BPS)
        .and_then(|v| v.checked_div(BPS_DENOMINATOR))
        .ok_or(VaultError::MathOverflow)?;
    require!(usdc_amount <= max_leg, VaultError::PositionCapExceeded);
    require!(usdc_amount > 0, VaultError::ZeroAmount);
    require!(base_asset_amount > 0, VaultError::ZeroAmount);

    // Build placeAndTakePerpOrder instruction.
    //
    // Data layout (Borsh): [discriminator 8 bytes] [OrderParams Borsh-encoded]
    // Drift accounts order (from drift v2 program source):
    //   0.  state                (readonly)
    //   1.  user                 (mut, vault's Drift user PDA)
    //   2.  user_stats           (mut, vault's Drift user stats PDA)
    //   3.  authority            (signer — vault PDA)
    //   4.  drift_signer         (readonly — Drift global signer PDA)
    //   5.  oracle               (readonly — SOL oracle account)
    //   6+. spot/perp market accounts (readonly)
    //
    // Account order matches Drift v2 placeAndTakePerpOrder layout.
    let params = OrderParams::market_short(base_asset_amount);

    let mut ix_data = PLACE_AND_TAKE_PERP_ORDER_DISCRIMINATOR.to_vec();
    // Borsh-encode OrderParams and append to instruction data.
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

    // Update vault state after successful CPI.
    let vault = &mut ctx.accounts.vault_state;
    vault.drift_position_notional = vault
        .drift_position_notional
        .saturating_add(usdc_amount);

    emit!(RebalanceExecuted {
        regime: Regime::BasisActive,
        action: ACTION_OPEN_DRIFT_SHORT,
        amount_usdc: usdc_amount,
        drag_bps_this_op: 0, // funding drag tracked separately; swap drag in jupiter_swap
    });

    msg!(
        "Drift short opened — usdc_notional={}, base_asset={}, drift_position_notional={}",
        usdc_amount,
        base_asset_amount,
        vault.drift_position_notional,
    );
    Ok(())
}

#[derive(Accounts)]
pub struct DriftOpenShort<'info> {
    pub admin: Signer<'info>,

    #[account(
        mut,
        seeds = [b"vault-state"],
        bump,
        has_one = admin @ VaultError::Unauthorized
    )]
    pub vault_state: Account<'info, VaultState>,

    /// Vault's USDC token account — used for balance check only (no transfer here;
    /// USDC was already deposited to Drift via a prior deposit instruction).
    pub vault_usdc_ata: Account<'info, TokenAccount>,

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
        constraint = drift_program.key().to_string() == DRIFT_PROGRAM_ID
            @ VaultError::InvalidProgramId
    )]
    pub drift_program: UncheckedAccount<'info>,
}
