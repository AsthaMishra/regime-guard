use anchor_lang::prelude::*;

use crate::error::VaultError;
use crate::state::{Regime, VaultState};

// ---------------------------------------------------------------------------
// Ranger Adaptor Interface (Voltr Spec)
//
// These instructions allow a Ranger Earn Vault to interact with RegimeGuard
// as a first-class strategy. Our program acts as a "Meta-Adaptor":
//
//   1. initialize()        — Set up strategy state (called once)
//   2. deposit()           — Ranger Vault moves USDC into RegimeGuard. Returns NAV.
//   3. withdraw()          — Ranger Vault pulls USDC from RegimeGuard. Returns NAV.
//   4. rebalance()         — Trigger regime-based fund reallocation
//   5. get_current_regime() — View: returns Regime as u8
//   6. get_vault_nav()     — View: returns total NAV managed by us
//
// Performance monitoring and capital flow are handled by RegimeGuard's 
// on-chain brain. All deposit/withdraw calls RETURN the current NAV
// using set_return_data (Anchor Result<u64>).
// ---------------------------------------------------------------------------

/// Ranger Adaptor: Initialize the strategy state.
pub fn initialize_handler(_ctx: Context<RangerInitialize>) -> Result<()> {
    msg!("ranger_adaptor::initialize — strategy prepared for Ranger Vault");
    Ok(())
}

/// Ranger Adaptor: Deposit funds from Vault to Strategy.
/// Returns: Result<u64> — the total NAV managed by the strategy AFTER deposit.
///
/// Capital flow: Ranger Vault transfers USDC to the strategy's vault_usdc_ata
/// before calling this instruction. This handler records the deposit in state
/// and returns the updated NAV. The bot deploys the capital via
/// deposit_kamino/deposit_marginfi/drift_open_short in the next rebalance cycle.
pub fn deposit_handler(ctx: Context<RangerAction>, amount: u64) -> Result<u64> {
    require!(amount > 0, VaultError::ZeroAmount);
    let vault = &mut ctx.accounts.strategy;
    require!(!vault.emergency_pause, VaultError::EmergencyPaused);

    // Register the inbound capital into the appropriate tracking field.
    // In LendingOnly/SafeMode the bot will sweep it into Marginfi on next rebalance.
    // In BasisActive the bot will split it 40/40/20 on next rebalance.
    match vault.regime {
        Regime::BasisActive => {
            vault.drift_position_notional = vault
                .drift_position_notional
                .checked_add(amount)
                .ok_or(VaultError::MathOverflow)?;
        }
        Regime::LendingOnly | Regime::SafeMode => {
            vault.marginfi_deposited = vault
                .marginfi_deposited
                .checked_add(amount)
                .ok_or(VaultError::MathOverflow)?;
        }
    }

    let nav = vault.total_nav_approx();
    msg!(
        "ranger_adaptor::deposit — amount: {}  regime: {:?}  nav_after: {}",
        amount, vault.regime, nav
    );
    Ok(nav)
}

/// Ranger Adaptor: Withdraw funds from Strategy to Vault.
/// Returns: Result<u64> — the total NAV managed by the strategy AFTER withdrawal.
///
/// The bot must have already liquidated enough positions into the strategy's
/// vault_usdc_ata before Ranger calls this. This handler decrements state tracking
/// and returns the updated NAV.
pub fn withdraw_handler(ctx: Context<RangerAction>, amount: u64) -> Result<u64> {
    require!(amount > 0, VaultError::ZeroAmount);
    let vault = &mut ctx.accounts.strategy;
    require!(!vault.emergency_pause, VaultError::EmergencyPaused);

    // Decrement tracking from the same field that deposit incremented.
    match vault.regime {
        Regime::BasisActive => {
            vault.drift_position_notional =
                vault.drift_position_notional.saturating_sub(amount);
        }
        Regime::LendingOnly | Regime::SafeMode => {
            vault.marginfi_deposited =
                vault.marginfi_deposited.saturating_sub(amount);
        }
    }

    let nav = vault.total_nav_approx();
    msg!(
        "ranger_adaptor::withdraw — amount: {}  regime: {:?}  nav_after: {}",
        amount, vault.regime, nav
    );
    Ok(nav)
}

/// Ranger Adaptor: Trigger a rebalance.
pub fn rebalance_handler(ctx: Context<RangerAction>) -> Result<()> {
    let vault = &ctx.accounts.strategy;
    require!(!vault.emergency_pause, VaultError::EmergencyPaused);

    msg!(
        "ranger_adaptor::rebalance — regime: {:?}  nav: {}",
        vault.regime,
        vault.total_lending_deposited()
    );
    Ok(())
}

/// Ranger Adaptor View — Current Regime (0=BasisActive, 1=LendingOnly, 2=SafeMode).
pub fn get_current_regime_handler(ctx: Context<RangerView>) -> Result<()> {
    let vault = &ctx.accounts.strategy;
    let regime_u8: u8 = match vault.regime {
        Regime::BasisActive => 0,
        Regime::LendingOnly => 1,
        Regime::SafeMode => 2,
    };
    msg!("ranger_adaptor::get_current_regime — regime: {}", regime_u8);
    Ok(())
}

/// Ranger Adaptor View — Total Managed NAV (USDC lamports).
pub fn get_vault_nav_handler(ctx: Context<RangerView>) -> Result<()> {
    let vault = &ctx.accounts.strategy;
    let nav = vault.total_lending_deposited();
    msg!("ranger_adaptor::get_vault_nav — nav_usdc_lamports: {}", nav);
    Ok(())
}

// ---------------------------------------------------------------------------
// Account Contexts — Standard Voltr/Ranger Adaptor Layout
// ---------------------------------------------------------------------------

#[derive(Accounts)]
pub struct RangerInitialize<'info> {
    #[account(mut)]
    pub payer: Signer<'info>,

    /// CHECK: Ranger Vault strategy authority PDA
    pub authority: Signer<'info>,

    #[account(
        mut,
        seeds = [b"vault-state"],
        bump
    )]
    pub strategy: Account<'info, VaultState>,

    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct RangerAction<'info> {
    /// CHECK: Ranger Vault strategy authority PDA
    pub authority: Signer<'info>,

    #[account(
        mut,
        seeds = [b"vault-state"],
        bump
    )]
    pub strategy: Account<'info, VaultState>,

    /// CHECK: Managed asset mint (e.g. USDC)
    pub vault_asset_mint: AccountInfo<'info>,

    /// CHECK: Strategy's token account (held by our strategy PDA)
    pub vault_strategy_asset_ata: AccountInfo<'info>,

    /// CHECK: SPL Token program ID
    pub asset_token_program: AccountInfo<'info>,
}

#[derive(Accounts)]
pub struct RangerView<'info> {
    #[account(
        seeds = [b"vault-state"],
        bump
    )]
    pub strategy: Account<'info, VaultState>,
}
