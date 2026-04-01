use anchor_lang::prelude::*;
use anchor_spl::token::{self, Token, TokenAccount, Transfer};

use crate::error::VaultError;
use crate::events::UserWithdrawn;
use crate::state::{UserReceipt, VaultState, LOCK_DURATION_SECS};

/// User withdraws USDC from the vault after the 3-month lock has elapsed.
/// Closes the UserReceipt PDA and returns rent to the user.
///
/// Capital flow: vault USDC ATA → user USDC ATA (vault PDA signs).
pub fn handler(ctx: Context<UserWithdraw>) -> Result<()> {
    let vault = &ctx.accounts.vault_state;
    require!(!vault.emergency_pause, VaultError::EmergencyPaused);

    let receipt = &ctx.accounts.user_receipt;
    let now = Clock::get()?.unix_timestamp;

    // Enforce 3-month lockup
    require!(
        now >= receipt.deposit_ts + LOCK_DURATION_SECS,
        VaultError::LockupNotElapsed
    );

    let amount = receipt.deposited_amount;

    // Transfer USDC from vault to user — vault PDA signs
    let seeds: &[&[u8]] = &[b"vault-state", &[vault.bump]];
    let signer_seeds = &[seeds];

    let cpi_accounts = Transfer {
        from: ctx.accounts.vault_usdc_ata.to_account_info(),
        to: ctx.accounts.user_usdc_ata.to_account_info(),
        authority: ctx.accounts.vault_state.to_account_info(),
    };
    let cpi_ctx = CpiContext::new_with_signer(
        ctx.accounts.token_program.to_account_info(),
        cpi_accounts,
        signer_seeds,
    );
    token::transfer(cpi_ctx, amount)?;

    emit!(UserWithdrawn {
        user: ctx.accounts.user.key(),
        amount,
        timestamp: now,
    });

    msg!(
        "user_withdraw: {} USDC lamports returned to {}",
        amount,
        ctx.accounts.user.key()
    );
    // user_receipt account is closed via the close = user constraint below,
    // returning rent lamports to the user.
    Ok(())
}

#[derive(Accounts)]
pub struct UserWithdraw<'info> {
    /// The depositor withdrawing funds.
    #[account(mut)]
    pub user: Signer<'info>,

    #[account(
        seeds = [b"vault-state"],
        bump = vault_state.bump
    )]
    pub vault_state: Account<'info, VaultState>,

    /// User receipt PDA — closed after successful withdrawal (rent returned to user).
    #[account(
        mut,
        seeds = [b"user-receipt", user.key().as_ref(), vault_state.key().as_ref()],
        bump = user_receipt.bump,
        constraint = user_receipt.user == user.key() @ VaultError::Unauthorized,
        close = user
    )]
    pub user_receipt: Account<'info, UserReceipt>,

    /// User's USDC token account (destination).
    #[account(
        mut,
        constraint = user_usdc_ata.owner == user.key(),
    )]
    pub user_usdc_ata: Account<'info, TokenAccount>,

    /// Vault's USDC token account (source of funds). Owned by vault PDA.
    #[account(
        mut,
        constraint = vault_usdc_ata.amount >= user_receipt.deposited_amount @ VaultError::InsufficientBalance,
    )]
    pub vault_usdc_ata: Account<'info, TokenAccount>,

    pub token_program: Program<'info, Token>,
}
