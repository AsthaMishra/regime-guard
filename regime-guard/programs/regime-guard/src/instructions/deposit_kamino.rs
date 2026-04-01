use anchor_lang::prelude::*;
use anchor_lang::solana_program::instruction::Instruction;
use anchor_lang::solana_program::program::invoke_signed;
use anchor_spl::token::TokenAccount;

use crate::error::VaultError;
use crate::state::{Regime, VaultState};

// ---------------------------------------------------------------------------
// Kamino Lend — deposit USDC
//
// Anchor instruction: deposit_reserve_liquidity
// Program: KLend2g3cP87fffoy8q1mQqGKjrL9iPMRoUzTQLNMnk
//
// Capital flow (BasisActive exit / LendingOnly entry):
//   close Drift short → Jupiter SOL → USDC arrives in vault_usdc_ata
//   → this instruction deposits USDC into Kamino reserve
// ---------------------------------------------------------------------------

/// sha256("global:deposit_reserve_liquidity")[..8]
const KAMINO_DEPOSIT_DISCRIMINATOR: [u8; 8] = [
    0xa9, 0xc9, 0x1e, 0x7e, 0x06, 0xcd, 0x66, 0x44,
];

pub fn handler(ctx: Context<DepositKamino>, amount: u64) -> Result<()> {
    require!(amount > 0, VaultError::ZeroAmount);

    let vault = &ctx.accounts.vault_state;

    require_keys_eq!(
        ctx.accounts.admin.key(),
        vault.admin,
        VaultError::Unauthorized
    );

    require!(!vault.emergency_pause, VaultError::EmergencyPaused);

    // Verify the vault's USDC token account has sufficient balance.
    require!(
        ctx.accounts.vault_usdc_ata.amount >= amount,
        VaultError::InsufficientBalance
    );

    // Rotation gate: if vault is in LendingOnly, a deposit to Kamino is a
    // protocol rotation and must have been approved by rotate_lending first.
    // In SafeMode the initial deposit doesn't require rotation approval.
    if vault.regime == Regime::LendingOnly {
        require!(vault.rotation_approved, VaultError::RotationNotApproved);
    }

    // deposit_reserve_liquidity account order (no obligation account):
    let mut ix_data = KAMINO_DEPOSIT_DISCRIMINATOR.to_vec();
    ix_data.extend_from_slice(&amount.to_le_bytes()); // liquidity_amount: u64

    let account_metas: Vec<anchor_lang::solana_program::instruction::AccountMeta> = vec![
        // 0. owner — vault PDA (signer)
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.vault_state.key(), true,
        ),
        // 1. reserve — USDC reserve (mut)
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.reserve.key(), false,
        ),
        // 2. lending_market (readonly)
        anchor_lang::solana_program::instruction::AccountMeta::new_readonly(
            ctx.accounts.lending_market.key(), false,
        ),
        // 3. lending_market_authority (readonly)
        anchor_lang::solana_program::instruction::AccountMeta::new_readonly(
            ctx.accounts.lending_market_authority.key(), false,
        ),
        // 4. reserve_liquidity_supply (mut)
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.reserve_liquidity_supply.key(), false,
        ),
        // 5. reserve_collateral_mint — cToken mint (mut)
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.reserve_collateral_mint.key(), false,
        ),
        // 6. user_source_liquidity — vault USDC ATA (mut)
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.vault_usdc_ata.key(), false,
        ),
        // 7. user_destination_collateral — vault cToken ATA (mut)
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.reserve_destination_deposit_collateral.key(), false,
        ),
        // 8. token_program
        anchor_lang::solana_program::instruction::AccountMeta::new_readonly(
            ctx.accounts.token_program.key(), false,
        ),
    ];

    let ix = Instruction {
        program_id: ctx.accounts.kamino_program.key(),
        accounts: account_metas,
        data: ix_data,
    };

    let vault_bump = ctx.bumps.vault_state;
    let bump_slice = [vault_bump];
    let seeds: &[&[u8]] = &[b"vault-state", &bump_slice];

    invoke_signed(
        &ix,
        &[
            ctx.accounts.vault_state.to_account_info(),
            ctx.accounts.reserve.to_account_info(),
            ctx.accounts.lending_market.to_account_info(),
            ctx.accounts.lending_market_authority.to_account_info(),
            ctx.accounts.reserve_liquidity_supply.to_account_info(),
            ctx.accounts.reserve_collateral_mint.to_account_info(),
            ctx.accounts.vault_usdc_ata.to_account_info(),
            ctx.accounts.reserve_destination_deposit_collateral.to_account_info(),
            ctx.accounts.token_program.to_account_info(),
            ctx.accounts.kamino_program.to_account_info(),
        ],
        &[seeds],
    )?;

    // Update tracked balance after successful CPI. Clear rotation flag.
    let vault = &mut ctx.accounts.vault_state;
    vault.kamino_deposited = vault.kamino_deposited.saturating_add(amount);
    vault.rotation_approved = false;

    msg!(
        "Kamino deposit: amount={} USDC lamports, kamino_total={}",
        amount,
        vault.kamino_deposited
    );
    Ok(())
}

#[derive(Accounts)]
pub struct DepositKamino<'info> {
    pub admin: Signer<'info>,

    #[account(
        mut,
        seeds = [b"vault-state"],
        bump
    )]
    pub vault_state: Account<'info, VaultState>,

    /// Vault's USDC token account (source of funds). Owned by vault PDA.
    #[account(mut)]
    pub vault_usdc_ata: Account<'info, TokenAccount>,

    // --- Kamino-specific accounts (validated by klend program itself) ---

    /// CHECK: Kamino lending market — validated by klend.
    pub lending_market: UncheckedAccount<'info>,

    /// CHECK: Kamino lending market authority PDA — validated by klend.
    pub lending_market_authority: UncheckedAccount<'info>,

    /// CHECK: USDC reserve — validated by klend.
    #[account(mut)]
    pub reserve: UncheckedAccount<'info>,

    /// CHECK: Reserve token vault — validated by klend.
    #[account(mut)]
    pub reserve_liquidity_supply: UncheckedAccount<'info>,

    /// CHECK: cToken mint — validated by klend.
    #[account(mut)]
    pub reserve_collateral_mint: UncheckedAccount<'info>,

    /// CHECK: Vault's cToken ATA — validated by klend.
    #[account(mut)]
    pub reserve_destination_deposit_collateral: UncheckedAccount<'info>,

    /// CHECK: Verified by program ID check below.
    #[account(constraint = kamino_program.key().to_string() == crate::state::KAMINO_PROGRAM_ID)]
    pub kamino_program: UncheckedAccount<'info>,

    pub token_program: Program<'info, anchor_spl::token::Token>,
}
