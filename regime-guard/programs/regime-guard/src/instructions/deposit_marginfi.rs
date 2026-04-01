use anchor_lang::prelude::*;
use anchor_lang::solana_program::instruction::Instruction;
use anchor_lang::solana_program::program::invoke_signed;
use anchor_spl::token::TokenAccount;

use crate::error::VaultError;
use crate::state::{Regime, VaultState};

// ---------------------------------------------------------------------------
// Marginfi v2 — deposit USDC into a lending account
//
// Anchor instruction: lending_account_deposit
// Program: MFv2hWf31Z9kbCa1snEPdcnevYKFR4JKAn7dHvnNDLe
//
// Marginfi accounts layout (from marginfi-v2 program source):
//   0. marginfi_group       — readonly
//   1. marginfi_account     — mut (vault's marginfi account, linked to vault PDA)
//   2. signer               — mut, signer (vault PDA via invoke_signed)
//   3. bank                 — mut (USDC bank in this group)
//   4. signer_token_account — mut (vault's USDC ATA, source)
//   5. bank_liquidity_vault — mut (marginfi's pool vault)
//   6. token_program        — readonly
//
// Capital flow (BasisActive exit / LendingOnly entry):
//   USDC arrives in vault_usdc_ata → deposited into Marginfi USDC bank
// ---------------------------------------------------------------------------

/// sha256("global:lending_account_deposit")[..8]
const MARGINFI_DEPOSIT_DISCRIMINATOR: [u8; 8] = [
    0xab, 0x5e, 0xeb, 0x67, 0x52, 0x40, 0xd4, 0x8c,
];

pub fn handler(ctx: Context<DepositMarginfi>, amount: u64) -> Result<()> {
    require!(amount > 0, VaultError::ZeroAmount);

    let vault = &ctx.accounts.vault_state;

    require_keys_eq!(
        ctx.accounts.admin.key(),
        vault.admin,
        VaultError::Unauthorized
    );

    require!(!vault.emergency_pause, VaultError::EmergencyPaused);

    require!(
        ctx.accounts.vault_usdc_ata.amount >= amount,
        VaultError::InsufficientBalance
    );

    // Rotation gate: same enforcement as deposit_kamino.
    if vault.regime == Regime::LendingOnly {
        require!(vault.rotation_approved, VaultError::RotationNotApproved);
    }

    // lendingAccountDeposit instruction data: discriminator + amount (u64 LE)
    let mut ix_data = MARGINFI_DEPOSIT_DISCRIMINATOR.to_vec();
    ix_data.extend_from_slice(&amount.to_le_bytes());

    let account_metas: Vec<anchor_lang::solana_program::instruction::AccountMeta> = vec![
        // 0. marginfi_group
        anchor_lang::solana_program::instruction::AccountMeta::new_readonly(
            ctx.accounts.marginfi_group.key(), false,
        ),
        // 1. marginfi_account (mut)
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.marginfi_account.key(), false,
        ),
        // 2. signer = vault PDA (mut, signer via invoke_signed)
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.vault_state.key(), true,
        ),
        // 3. bank (mut)
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.bank.key(), false,
        ),
        // 4. signer_token_account = vault USDC ATA (mut)
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.vault_usdc_ata.key(), false,
        ),
        // 5. bank_liquidity_vault (mut)
        anchor_lang::solana_program::instruction::AccountMeta::new(
            ctx.accounts.bank_liquidity_vault.key(), false,
        ),
        // 6. token_program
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
            ctx.accounts.vault_state.to_account_info(), // signer
            ctx.accounts.bank.to_account_info(),
            ctx.accounts.vault_usdc_ata.to_account_info(),
            ctx.accounts.bank_liquidity_vault.to_account_info(),
            ctx.accounts.token_program.to_account_info(),
            ctx.accounts.marginfi_program.to_account_info(),
        ],
        &[seeds],
    )?;

    let vault = &mut ctx.accounts.vault_state;
    vault.marginfi_deposited = vault.marginfi_deposited.saturating_add(amount);
    vault.rotation_approved = false;

    msg!(
        "Marginfi deposit: amount={} USDC lamports, marginfi_total={}",
        amount,
        vault.marginfi_deposited
    );
    Ok(())
}

#[derive(Accounts)]
pub struct DepositMarginfi<'info> {
    pub admin: Signer<'info>,

    #[account(
        mut,
        seeds = [b"vault-state"],
        bump
    )]
    pub vault_state: Account<'info, VaultState>,

    /// Vault's USDC ATA — source of funds.
    #[account(mut)]
    pub vault_usdc_ata: Account<'info, TokenAccount>,

    // --- Marginfi-specific accounts ---

    /// CHECK: Marginfi group — validated by Marginfi program.
    pub marginfi_group: UncheckedAccount<'info>,

    /// CHECK: Vault's Marginfi account — validated by Marginfi program.
    #[account(mut)]
    pub marginfi_account: UncheckedAccount<'info>,

    /// CHECK: Marginfi USDC bank — validated by Marginfi program.
    #[account(mut)]
    pub bank: UncheckedAccount<'info>,

    /// CHECK: Marginfi bank liquidity vault — validated by Marginfi program.
    #[account(mut)]
    pub bank_liquidity_vault: UncheckedAccount<'info>,

    /// CHECK: Verified by program ID constraint.
    #[account(constraint = marginfi_program.key().to_string() == crate::state::MARGINFI_PROGRAM_ID)]
    pub marginfi_program: UncheckedAccount<'info>,

    pub token_program: Program<'info, anchor_spl::token::Token>,
}
