use anchor_lang::prelude::*;
use anchor_lang::solana_program::instruction::Instruction;
use anchor_lang::solana_program::program::invoke_signed;
use anchor_spl::token::TokenAccount;

use crate::error::VaultError;
use crate::state::VaultState;

// ---------------------------------------------------------------------------
// Marginfi v2 — withdraw USDC from a lending account
//
// Anchor instruction: lendingAccountWithdraw
// Program: MFv2hWf31Z9kbCa1snEPdcnevYKFR4JKAn7dHvnNDLe
//
// Marginfi lendingAccountWithdraw accounts layout:
//   0. marginfi_group                  — readonly
//   1. marginfi_account                — mut
//   2. signer                          — signer (vault PDA)
//   3. bank                            — mut
//   4. destination_token_account       — mut (vault's USDC ATA, receives funds)
//   5. bank_liquidity_vault_authority  — readonly (PDA, not signer)
//   6. bank_liquidity_vault            — mut
//   7. bank_insurance_vault            — readonly
//   8. bank_insurance_vault_authority  — readonly
//   9. token_program                   — readonly
//   + remaining_accounts: price oracle(s) for the bank
//
// Capital flow:
//   Marginfi shares → USDC lands in vault_usdc_ata
//   For rotation: USDC then re-deposited into the other protocol by the bot.
// ---------------------------------------------------------------------------
/// sha256("global:lending_account_withdraw")[..8]
const MARGINFI_WITHDRAW_DISCRIMINATOR: [u8; 8] = [
    0x24, 0x48, 0x4a, 0x13, 0xd2, 0xd2, 0xc0, 0xc0,
];

pub fn handler(ctx: Context<WithdrawMarginfi>, amount: u64, withdraw_all: bool) -> Result<()> {
    require!(amount > 0 || withdraw_all, VaultError::ZeroAmount);

    let vault = &ctx.accounts.vault_state;

    require_keys_eq!(
        ctx.accounts.admin.key(),
        vault.admin,
        VaultError::Unauthorized
    );

    require!(vault.marginfi_deposited > 0, VaultError::InsufficientBalance);

    // lendingAccountWithdraw instruction data:
    //   discriminator (8) + amount (u64 LE) + withdraw_all (bool)
    let mut ix_data = MARGINFI_WITHDRAW_DISCRIMINATOR.to_vec();
    ix_data.extend_from_slice(&amount.to_le_bytes());
    ix_data.push(withdraw_all as u8);

    let account_metas: Vec<anchor_lang::solana_program::instruction::AccountMeta> = vec![
        // 0. marginfi_group
        anchor_lang::solana_program::instruction::AccountMeta::new_readonly(
            ctx.accounts.marginfi_group.key(), false,
        ),
        // 1. marginfi_account (mut)
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.marginfi_account.key(), false,
        ),
        // 2. signer = vault PDA
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.vault_state.key(), true,
        ),
        // 3. bank (mut)
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.bank.key(), false,
        ),
        // 4. destination_token_account = vault USDC ATA (mut)
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.vault_usdc_ata.key(), false,
        ),
        // 5. bank_liquidity_vault_authority (readonly PDA)
        anchor_lang::solana_program::instruction::AccountMeta::new_readonly(
            ctx.accounts.bank_liquidity_vault_authority.key(), false,
        ),
        // 6. bank_liquidity_vault (mut)
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.bank_liquidity_vault.key(), false,
        ),
        // 7. bank_insurance_vault (readonly)
        anchor_lang::solana_program::instruction::AccountMeta::new_readonly(
            ctx.accounts.bank_insurance_vault.key(), false,
        ),
        // 8. bank_insurance_vault_authority (readonly)
        anchor_lang::solana_program::instruction::AccountMeta::new_readonly(
            ctx.accounts.bank_insurance_vault_authority.key(), false,
        ),
        // 9. token_program
        anchor_lang::solana_program::instruction::AccountMeta::new_readonly(
            ctx.accounts.token_program.key(), false,
        ),
    ];

    let ix = Instruction {
        program_id: ctx.accounts.marginfi_program.key(),
        accounts: account_metas,
        data: ix_data,
    };

    let vault_bump = ctx.bumps.vault_state;
    let bump_slice = [vault_bump];
    let seeds: &[&[u8]] = &[b"vault-state", &bump_slice];

    invoke_signed(
        &ix,
        &[
            ctx.accounts.marginfi_group.to_account_info(),
            ctx.accounts.marginfi_account.to_account_info(),
            ctx.accounts.vault_state.to_account_info(),
            ctx.accounts.bank.to_account_info(),
            ctx.accounts.vault_usdc_ata.to_account_info(),
            ctx.accounts.bank_liquidity_vault_authority.to_account_info(),
            ctx.accounts.bank_liquidity_vault.to_account_info(),
            ctx.accounts.bank_insurance_vault.to_account_info(),
            ctx.accounts.bank_insurance_vault_authority.to_account_info(),
            ctx.accounts.token_program.to_account_info(),
            ctx.accounts.marginfi_program.to_account_info(),
        ],
        &[seeds],
    )?;

    let vault = &mut ctx.accounts.vault_state;
    if withdraw_all {
        vault.marginfi_deposited = 0;
    } else {
        vault.marginfi_deposited = vault.marginfi_deposited.saturating_sub(amount);
    }

    msg!(
        "Marginfi withdrawal: amount={} withdraw_all={} marginfi_deposited={}",
        amount,
        withdraw_all,
        vault.marginfi_deposited
    );
    Ok(())
}

#[derive(Accounts)]
pub struct WithdrawMarginfi<'info> {
    pub admin: Signer<'info>,

    #[account(
        mut,
        seeds = [b"vault-state"],
        bump
    )]
    pub vault_state: Account<'info, VaultState>,

    /// Vault's USDC ATA — receives withdrawn USDC.
    #[account(mut)]
    pub vault_usdc_ata: Account<'info, TokenAccount>,

    /// CHECK: Marginfi group — validated by Marginfi program.
    pub marginfi_group: UncheckedAccount<'info>,

    /// CHECK: Vault's Marginfi account — validated by Marginfi program.
    #[account(mut)]
    pub marginfi_account: UncheckedAccount<'info>,

    /// CHECK: Marginfi USDC bank — validated by Marginfi program.
    #[account(mut)]
    pub bank: UncheckedAccount<'info>,

    /// CHECK: Bank liquidity vault authority PDA — validated by Marginfi program.
    pub bank_liquidity_vault_authority: UncheckedAccount<'info>,

    /// CHECK: Bank liquidity vault — validated by Marginfi program.
    #[account(mut)]
    pub bank_liquidity_vault: UncheckedAccount<'info>,

    /// CHECK: Bank insurance vault — validated by Marginfi program.
    pub bank_insurance_vault: UncheckedAccount<'info>,

    /// CHECK: Bank insurance vault authority — validated by Marginfi program.
    pub bank_insurance_vault_authority: UncheckedAccount<'info>,

    /// CHECK: Verified by program ID constraint.
    #[account(constraint = marginfi_program.key().to_string() == crate::state::MARGINFI_PROGRAM_ID)]
    pub marginfi_program: UncheckedAccount<'info>,

    pub token_program: Program<'info, anchor_spl::token::Token>,
}
