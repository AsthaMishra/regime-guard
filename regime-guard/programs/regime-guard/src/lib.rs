use anchor_lang::prelude::*;

pub mod drift;
pub mod error;
pub mod events;
pub mod instructions;
pub mod jupiter;
pub mod state;
#[cfg(test)]
mod tests;

use instructions::{
    deposit_kamino::*, deposit_marginfi::*, drift_close_short::*, drift_open_short::*,
    emergency_pause::*, execute_rebalance::*, initialize::*, jupiter_swap::*, ranger_adaptor::*,
    rotate_lending::*, snapshot_oi::*, transition_regime::*, update_funding::*, update_nav::*,
    user_deposit::*, user_withdraw::*, withdraw_kamino::*, withdraw_marginfi::*,
};
use jupiter::SwapDirection;
use state::{LendingProtocol, Regime};

declare_id!("Xaa95fbcKxPffiTzGJgxxs4LbXVdY4SXb7fCZuW16mj");

#[program]
pub mod regime_guard {
    use super::*;

    /// One-time vault setup. Sets regime = SafeMode (matching current market).
    pub fn initialize(ctx: Context<Initialize>) -> Result<()> {
        instructions::initialize::handler(ctx)
    }

    /// Push one 8h funding rate into the TWAP buffer.
    /// `rate` = rate_in_percent * 10_000  (e.g. +0.007%/8h → 70).
    /// Called by the bot every 8h using data from:
    ///   https://data.api.drift.trade/fundingRates?symbol=SOL-PERP
    /// Records last_funding_update_ts for the snapshot_oi freshness guard.
    pub fn update_funding(ctx: Context<UpdateFunding>, rate: i64) -> Result<()> {
        instructions::update_funding::handler(ctx, rate)
    }

    /// Record a 6h OI snapshot from the Drift PerpMarket account.
    /// Called by the bot every 6h via Railway cron.
    /// Requires funding data to be fresh (< 3h old).
    pub fn snapshot_oi(ctx: Context<SnapshotOi>, oi: u64) -> Result<()> {
        instructions::snapshot_oi::handler(ctx, oi)
    }

    /// Checkpoint vault NAV for the 24h drawdown circuit breaker.
    /// `nav` = total vault value in USDC lamports (6 decimal places).
    pub fn update_nav(ctx: Context<UpdateNav>, nav: u64) -> Result<()> {
        instructions::update_nav::handler(ctx, nav)
    }

    /// Evaluate and execute a regime transition.
    ///
    /// ALL transition conditions are enforced on-chain — cannot be bypassed
    /// by restarting the bot or passing crafted arguments.
    ///
    /// Hard circuit breakers (non-bypassable):
    ///   • Emergency pause: vault locked until admin unpauses.
    ///   • 12h cooldown between any switch (last_switch_ts check).
    ///   • Drawdown: NAV drops > 1% in 24h → force SafeMode.
    ///   • Health factor: < 1.15 (11 500 bps) → force SafeMode.
    ///   • Position cap: each leg ≤ 40% of nav_current.
    ///   • Legal transition: SafeMode → BasisActive blocked (must go via LendingOnly).
    ///
    /// `nav_current`       — vault total value in USDC lamports.
    /// `health_factor_bps` — Drift margin ratio * 10_000 (pass u64::MAX if no position open).
    pub fn transition_regime(
        ctx: Context<TransitionRegime>,
        target: Regime,
        nav_current: u64,
        health_factor_bps: u64,
    ) -> Result<()> {
        instructions::transition_regime::handler(ctx, target, nav_current, health_factor_bps)
    }

    /// Deposit USDC into Kamino Lend via CPI (vault PDA signs).
    /// Capital flow: vault USDC ATA → Kamino reserve liquidity vault.
    pub fn deposit_kamino(ctx: Context<DepositKamino>, amount: u64) -> Result<()> {
        instructions::deposit_kamino::handler(ctx, amount)
    }

    /// Withdraw USDC from Kamino Lend via CPI (vault PDA signs).
    /// Capital flow: Kamino reserve → vault USDC ATA (cTokens redeemed).
    pub fn withdraw_kamino(
        ctx: Context<WithdrawKamino>,
        collateral_amount: u64,
        withdraw_all: bool,
        usdc_amount: u64,
    ) -> Result<()> {
        instructions::withdraw_kamino::handler(ctx, collateral_amount, withdraw_all, usdc_amount)
    }

    /// Deposit USDC into Marginfi v2 via CPI (vault PDA signs).
    /// Capital flow: vault USDC ATA → Marginfi bank liquidity vault.
    pub fn deposit_marginfi(ctx: Context<DepositMarginfi>, amount: u64) -> Result<()> {
        instructions::deposit_marginfi::handler(ctx, amount)
    }

    /// Withdraw USDC from Marginfi v2 via CPI (vault PDA signs).
    /// Capital flow: Marginfi bank → vault USDC ATA.
    pub fn withdraw_marginfi(
        ctx: Context<WithdrawMarginfi>,
        amount: u64,
        withdraw_all: bool,
    ) -> Result<()> {
        instructions::withdraw_marginfi::handler(ctx, amount, withdraw_all)
    }

    /// Gate for lending protocol rotation — 3-day payback rule enforced on-chain.
    pub fn rotate_lending(
        ctx: Context<RotateLending>,
        new_protocol: LendingProtocol,
        kamino_apy_bps: u64,
        marginfi_apy_bps: u64,
        capital: u64,
    ) -> Result<()> {
        instructions::rotate_lending::handler(
            ctx,
            new_protocol,
            kamino_apy_bps,
            marginfi_apy_bps,
            capital,
        )
    }

    /// Admin killswitch — pause or unpause the vault.
    /// When pausing: forces regime to SafeMode, zeroes position tracking.
    /// Emits EmergencyPause event.
    pub fn emergency_pause(ctx: Context<EmergencyPauseCtx>, paused: bool) -> Result<()> {
        instructions::emergency_pause::handler(ctx, paused)
    }

    /// Dispatch capital flows for the current regime.
    /// Bot calls this after a regime transition to move USDC into the
    /// correct position (lending split, Drift short, etc.).
    pub fn execute_rebalance(ctx: Context<ExecuteRebalance>) -> Result<()> {
        instructions::execute_rebalance::handler(ctx)
    }

    // -----------------------------------------------------------------------
    // Drift CPI instructions (Day 4)
    // -----------------------------------------------------------------------

    /// Open a delta-neutral short SOL-PERP on Drift (BasisActive entry, step 2).
    ///
    /// Capital flow: vault USDC margin → Drift → short SOL-PERP position.
    /// `usdc_amount`      — USDC notional of the position (lamports, 6 decimals).
    /// `base_asset_amount`— SOL to short in Drift base units (10^9 per SOL);
    ///                      should equal the SOL received from the prior jupiter_swap.
    pub fn drift_open_short(
        ctx: Context<DriftOpenShort>,
        usdc_amount: u64,
        base_asset_amount: u64,
    ) -> Result<()> {
        instructions::drift_open_short::handler(ctx, usdc_amount, base_asset_amount)
    }

    /// Close the delta-neutral short SOL-PERP on Drift (BasisActive exit, step 1).
    ///
    /// Capital flow: Drift short position → USDC returned to Drift margin.
    /// `base_asset_amount`— SOL to close in Drift base units; pass u64::MAX for full close.
    pub fn drift_close_short(
        ctx: Context<DriftCloseShort>,
        base_asset_amount: u64,
    ) -> Result<()> {
        instructions::drift_close_short::handler(ctx, base_asset_amount)
    }

    // -----------------------------------------------------------------------
    // Jupiter CPI instruction (Day 4)
    // -----------------------------------------------------------------------

    /// Route a token swap through Jupiter v6.
    ///
    /// BasisActive ENTRY (UsdcToJitosol):
    ///   40% USDC → Jupiter → JitoSOL (price hedge + staking yield). Updates spot_jitosol_held.
    ///
    /// BasisActive EXIT (JitosolToUsdc):
    ///   JitoSOL → Jupiter → USDC. Clears spot_jitosol_held.
    ///
    /// `route_data`  — Jupiter sharedAccountsRoute instruction data (from Swap API,
    ///                  without the 8-byte discriminator — handler prepends it).
    /// `amount_in`   — lamports of the input token.
    /// `amount_out`  — expected output lamports (from Jupiter API quote).
    /// `direction`   — UsdcToJitosol or JitosolToUsdc.
    ///
    /// All route accounts must be passed as remaining_accounts in the order
    /// returned by the Jupiter v6 Swap API (including vault PDA as is_signer).
    pub fn jupiter_swap(
        ctx: Context<JupiterSwap>,
        route_data: Vec<u8>,
        amount_in: u64,
        amount_out: u64,
        direction: SwapDirection,
    ) -> Result<()> {
        instructions::jupiter_swap::handler(ctx, route_data, amount_in, amount_out, direction)
    }

    // -----------------------------------------------------------------------
    // User deposit / withdraw with 3-month lockup
    // -----------------------------------------------------------------------

    /// User deposits USDC into the vault. Creates a UserReceipt PDA that
    /// records the amount and timestamp. Funds are locked for 3 months.
    pub fn user_deposit(ctx: Context<UserDeposit>, amount: u64) -> Result<()> {
        instructions::user_deposit::handler(ctx, amount)
    }

    /// User withdraws USDC from the vault after the 3-month lock has elapsed.
    /// Closes the UserReceipt PDA and returns rent to the user.
    pub fn user_withdraw(ctx: Context<UserWithdraw>) -> Result<()> {
        instructions::user_withdraw::handler(ctx)
    }

    // -----------------------------------------------------------------------
    // Ranger (Voltr) adaptor interface
    // -----------------------------------------------------------------------

    /// Ranger adaptor: Initialize the strategy state.
    pub fn ranger_initialize(ctx: Context<RangerInitialize>) -> Result<()> {
        instructions::ranger_adaptor::initialize_handler(ctx)
    }

    /// Ranger adaptor: Deposit funds from vault into strategy.
    /// Returns the strategy's total NAV (USDC lamports) after the deposit.
    pub fn ranger_deposit(ctx: Context<RangerAction>, amount: u64) -> Result<u64> {
        instructions::ranger_adaptor::deposit_handler(ctx, amount)
    }

    /// Ranger adaptor: Withdraw funds from strategy back to vault.
    /// Returns the strategy's total NAV (USDC lamports) after the withdrawal.
    pub fn ranger_withdraw(ctx: Context<RangerAction>, amount: u64) -> Result<u64> {
        instructions::ranger_adaptor::withdraw_handler(ctx, amount)
    }

    /// Ranger adaptor: Trigger a rebalance from Ranger side.
    pub fn ranger_rebalance(ctx: Context<RangerAction>) -> Result<()> {
        instructions::ranger_adaptor::rebalance_handler(ctx)
    }

    /// Ranger adaptor view: current Regime as u8 (0=BasisActive, 1=LendingOnly, 2=SafeMode).
    pub fn ranger_get_current_regime(ctx: Context<RangerView>) -> Result<()> {
        instructions::ranger_adaptor::get_current_regime_handler(ctx)
    }

    /// Ranger adaptor view: total strategy NAV in USDC lamports.
    pub fn ranger_get_vault_nav(ctx: Context<RangerView>) -> Result<()> {
        instructions::ranger_adaptor::get_vault_nav_handler(ctx)
    }
}
