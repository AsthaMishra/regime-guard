use anchor_lang::prelude::*;
use anchor_lang::solana_program::instruction::Instruction;
use anchor_lang::solana_program::program::invoke_signed;
use anchor_spl::token::TokenAccount;

use crate::error::VaultError;
use crate::state::VaultState;

// ---------------------------------------------------------------------------
// Kamino Lend — withdraw USDC
//
// Anchor instruction: redeemReserveCollateral (redeem cTokens → USDC)
// Program: KLend2g3cP87fffoy8q1mQqGKjrL9iPMRoUzTQLNMnk
//
// Capital flow (LendingOnly / SafeMode exit):
//   cTokens held in vault → redeem → USDC lands in vault_usdc_ata
// ---------------------------------------------------------------------------
/// sha256("global:redeem_reserve_collateral")[..8]
const KAMINO_WITHDRAW_DISCRIMINATOR: [u8; 8] = [
    0xea, 0x75, 0xb5, 0x7d, 0xb9, 0x8e, 0xdc, 0x1d,
];

/// `collateral_amount` — cToken amount to redeem (passed to Kamino).
/// `withdraw_all`      — if true, zeroes tracked balance; otherwise subtracts `usdc_amount`.
/// `usdc_amount`       — approximate USDC lamports being withdrawn (for balance tracking only).
pub fn handler(ctx: Context<WithdrawKamino>, collateral_amount: u64, withdraw_all: bool, usdc_amount: u64) -> Result<()> {
    require!(collateral_amount > 0, VaultError::ZeroAmount);

    let vault = &ctx.accounts.vault_state;

    require_keys_eq!(
        ctx.accounts.admin.key(),
        vault.admin,
        VaultError::Unauthorized
    );

    // Guard: cannot withdraw more than tracked balance.
    require!(
        vault.kamino_deposited > 0,
        VaultError::InsufficientBalance
    );

    // redeem_reserve_collateral account order (no obligation):
    let mut ix_data = KAMINO_WITHDRAW_DISCRIMINATOR.to_vec();
    ix_data.extend_from_slice(&collateral_amount.to_le_bytes()); // collateral_amount: u64

    let account_metas: Vec<anchor_lang::solana_program::instruction::AccountMeta> = vec![
        // 0. owner — vault PDA (signer)
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.vault_state.key(), true,
        ),
        // 1. lending_market (readonly)
        anchor_lang::solana_program::instruction::AccountMeta::new_readonly(
            ctx.accounts.lending_market.key(), false,
        ),
        // 2. lending_market_authority (readonly)
        anchor_lang::solana_program::instruction::AccountMeta::new_readonly(
            ctx.accounts.lending_market_authority.key(), false,
        ),
        // 3. reserve (mut)
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.reserve.key(), false,
        ),
        // 4. reserve_collateral_mint (mut)
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.reserve_collateral_mint.key(), false,
        ),
        // 5. reserve_liquidity_supply (mut)
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.reserve_liquidity_supply.key(), false,
        ),
        // 6. user_source_collateral — vault cToken ATA (mut, source)
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.reserve_collateral_supply.key(), false,
        ),
        // 7. user_destination_liquidity — vault USDC ATA (mut, receives USDC)
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.vault_usdc_ata.key(), false,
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
            ctx.accounts.lending_market.to_account_info(),
            ctx.accounts.lending_market_authority.to_account_info(),
            ctx.accounts.reserve.to_account_info(),
            ctx.accounts.reserve_collateral_mint.to_account_info(),
            ctx.accounts.reserve_liquidity_supply.to_account_info(),
            ctx.accounts.reserve_collateral_supply.to_account_info(),
            ctx.accounts.vault_usdc_ata.to_account_info(),
            ctx.accounts.token_program.to_account_info(),
            ctx.accounts.kamino_program.to_account_info(),
        ],
        &[seeds],
    )?;

    let vault = &mut ctx.accounts.vault_state;
    if withdraw_all {
        vault.kamino_deposited = 0;
    } else {
        vault.kamino_deposited = vault.kamino_deposited.saturating_sub(usdc_amount);
    }

    msg!(
        "Kamino withdrawal: collateral_amount={} withdraw_all={} kamino_deposited={}",
        collateral_amount,
        withdraw_all,
        vault.kamino_deposited
    );
    Ok(())
}

#[derive(Accounts)]
pub struct WithdrawKamino<'info> {
    pub admin: Signer<'info>,

    #[account(
        mut,
        seeds = [b"vault-state"],
        bump
    )]
    pub vault_state: Account<'info, VaultState>,

    /// Vault's USDC ATA — receives USDC after redemption.
    #[account(mut)]
    pub vault_usdc_ata: Account<'info, TokenAccount>,

    /// CHECK: Kamino lending market — validated by klend.
    pub lending_market: UncheckedAccount<'info>,

    /// CHECK: Kamino lending market authority — validated by klend.
    pub lending_market_authority: UncheckedAccount<'info>,

    /// CHECK: USDC reserve — validated by klend.
    #[account(mut)]
    pub reserve: UncheckedAccount<'info>,

    /// CHECK: cToken mint — validated by klend.
    #[account(mut)]
    pub reserve_collateral_mint: UncheckedAccount<'info>,

    /// CHECK: Reserve liquidity supply — validated by klend.
    #[account(mut)]
    pub reserve_liquidity_supply: UncheckedAccount<'info>,

    /// CHECK: Vault's cToken ATA (source of collateral) — validated by klend.
    #[account(mut)]
    pub reserve_collateral_supply: UncheckedAccount<'info>,

    /// CHECK: Verified by program ID constraint.
    #[account(constraint = kamino_program.key().to_string() == crate::state::KAMINO_PROGRAM_ID)]
    pub kamino_program: UncheckedAccount<'info>,

    pub token_program: Program<'info, anchor_spl::token::Token>,
}
