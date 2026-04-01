use anchor_lang::prelude::*;
use anchor_spl::token::{self, Token, TokenAccount, Transfer};

use crate::error::VaultError;
use crate::events::UserDeposited;
use crate::state::{UserReceipt, VaultState, LOCK_DURATION_SECS};

/// User deposits USDC into the vault. Creates a UserReceipt PDA that records
/// the deposit amount and timestamp. The 3-month lock starts from this timestamp.
///
/// Capital flow: user USDC ATA → vault USDC ATA.
pub fn handler(ctx: Context<UserDeposit>, amount: u64) -> Result<()> {
    require!(amount > 0, VaultError::ZeroAmount);

    let vault = &ctx.accounts.vault_state;
    require!(!vault.emergency_pause, VaultError::EmergencyPaused);

    // Check user has enough USDC before CPI
    require!(
        ctx.accounts.user_usdc_ata.amount >= amount,
        VaultError::InsufficientBalance
    );

    // Transfer USDC from user to vault
    let cpi_accounts = Transfer {
        from: ctx.accounts.user_usdc_ata.to_account_info(),
        to: ctx.accounts.vault_usdc_ata.to_account_info(),
        authority: ctx.accounts.user.to_account_info(),
    };
    let cpi_ctx = CpiContext::new(ctx.accounts.token_program.to_account_info(), cpi_accounts);
    token::transfer(cpi_ctx, amount)?;

    // Initialise the receipt
    let now = Clock::get()?.unix_timestamp;
    let receipt = &mut ctx.accounts.user_receipt;
    receipt.user = ctx.accounts.user.key();
    receipt.deposited_amount = amount;
    receipt.deposit_ts = now;
    receipt.bump = ctx.bumps.user_receipt;

    emit!(UserDeposited {
        user: receipt.user,
        amount,
        deposit_ts: now,
        unlock_ts: now + LOCK_DURATION_SECS,
    });

    msg!(
        "user_deposit: {} USDC lamports from {} — unlocks at {}",
        amount,
        receipt.user,
        now + LOCK_DURATION_SECS
    );
    Ok(())
}

#[derive(Accounts)]
pub struct UserDeposit<'info> {
    /// The depositor.
    #[account(mut)]
    pub user: Signer<'info>,

    #[account(
        seeds = [b"vault-state"],
        bump
    )]
    pub vault_state: Account<'info, VaultState>,

    /// User receipt PDA — created on deposit, closed on withdraw.
    /// One receipt per user per vault.
    #[account(
        init,
        payer = user,
        space = UserReceipt::LEN,
        seeds = [b"user-receipt", user.key().as_ref(), vault_state.key().as_ref()],
        bump
    )]
    pub user_receipt: Account<'info, UserReceipt>,

    /// User's USDC token account (source of funds).
    #[account(
        mut,
        constraint = user_usdc_ata.owner == user.key(),
    )]
    pub user_usdc_ata: Account<'info, TokenAccount>,

    /// Vault's USDC token account (destination).
    #[account(mut)]
    pub vault_usdc_ata: Account<'info, TokenAccount>,

    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
}
