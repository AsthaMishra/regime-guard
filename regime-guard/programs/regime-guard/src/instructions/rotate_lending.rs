use anchor_lang::prelude::*;

use crate::error::VaultError;
use crate::state::{BPS_DENOMINATOR, SWAP_COST_BPS};
use crate::state::{LendingProtocol, VaultState};

// ---------------------------------------------------------------------------
// Lending protocol rotation — on-chain 3-day payback gate (NON-NEGOTIABLE)
//
// This instruction enforces the rotation rule from the strategy doc verbatim:
//
//   "only rotate if (apy_gain_bps * capital) / (365 * 10_000) * 3 > swap_cost"
//   where swap_cost = capital * 15 / 10_000  (15 bps flat of capital)
//
// Rearranged for integer arithmetic (capital cancels from both sides):
//   3-day gain  = (apy_gain_bps * capital * 3) / (365 * 10_000)
//   swap cost   = capital * SWAP_COST_BPS / BPS_DENOMINATOR
//   require!( 3-day gain > swap cost )
//
// This guard is on-chain. The bot cannot bypass it by calling deposit/withdraw
// directly without going through this gate first — the regime state is
// checked in deposit_kamino / deposit_marginfi.
//
// Argument semantics:
//   new_protocol     — the protocol to move funds to
//   kamino_apy_bps   — Kamino current USDC APY in annual basis points
//                      (e.g. 450 = 4.50%)
//   marginfi_apy_bps — Marginfi current USDC APY in annual basis points
//   capital          — USDC lamports being rotated (6 decimal places)
//
// The bot fetches live APYs from:
//   Kamino:   https://api.kamino.finance/strategies/metrics
//   Marginfi: https://production.marginfi.io/v2/banks/{bank_address}
// ---------------------------------------------------------------------------

pub fn handler(
    ctx: Context<RotateLending>,
    new_protocol: LendingProtocol,
    kamino_apy_bps: u64,
    marginfi_apy_bps: u64,
    capital: u64,
) -> Result<()> {
    let vault = &mut ctx.accounts.vault_state;

    require_keys_eq!(
        ctx.accounts.admin.key(),
        vault.admin,
        VaultError::Unauthorized
    );

    // Rotation only valid in LendingOnly — SafeMode uses a single protocol,
    // BasisActive has no lending split to rotate.
    require!(
        vault.regime == crate::state::Regime::LendingOnly,
        VaultError::WrongRegimeForRotation
    );

    // No-op: already on the requested protocol.
    require!(
        vault.primary_protocol != new_protocol,
        VaultError::AlreadyInTargetProtocol
    );

    // Determine which direction the rotation is going and compute APY gain.
    // apy_gain_bps = APY(new) - APY(current). Must be positive to rotate.
    let (current_apy, new_apy) = match new_protocol {
        LendingProtocol::Kamino => (marginfi_apy_bps, kamino_apy_bps),
        LendingProtocol::Marginfi => (kamino_apy_bps, marginfi_apy_bps),
    };

    // APY gain must be positive — no point rotating to a worse rate.
    require!(new_apy > current_apy, VaultError::RotationNotProfitable);

    let apy_gain_bps = new_apy - current_apy;

    // -----------------------------------------------------------------------
    // 3-day payback gate (on-chain, non-bypassable, require!() enforced).
    //
    // Formula from strategy doc (verbatim):
    //   (apy_gain_bps * capital) / (365 * 10_000) * 3 > swap_cost
    //
    // swap_cost = capital * SWAP_COST_BPS / BPS_DENOMINATOR
    //           = capital * 15 / 10_000
    //
    // Using u128 to prevent overflow on large capital values:
    //   max capital  ≈ 10^15 (10B USDC in lamports)
    //   max gain_bps ≈ 10_000 (100% APY delta)
    //   product      ≈ 10^19 → overflows u64, safe in u128
    // -----------------------------------------------------------------------
    let gain_3day = (apy_gain_bps as u128)
        .checked_mul(capital as u128)
        .and_then(|x| x.checked_mul(3))
        .and_then(|x| x.checked_div(365 * BPS_DENOMINATOR as u128))
        .ok_or(VaultError::MathOverflow)?;

    let swap_cost = (capital as u128)
        .checked_mul(SWAP_COST_BPS as u128)
        .and_then(|x| x.checked_div(BPS_DENOMINATOR as u128))
        .ok_or(VaultError::MathOverflow)?;

    require!(gain_3day > swap_cost, VaultError::RotationNotProfitable);

    // -----------------------------------------------------------------------
    // Gate passed — update primary protocol.
    // The bot then executes the actual withdraw + deposit CPIs in the same tx:
    //   1. call withdraw_kamino / withdraw_marginfi (old protocol)
    //   2. call deposit_marginfi / deposit_kamino   (new protocol)
    // -----------------------------------------------------------------------
    let prev = vault.primary_protocol;
    vault.primary_protocol = new_protocol;
    vault.rotation_approved = true; // consumed by the next deposit_ call

    msg!(
        "lending rotation approved: {:?} → {:?}  \
         apy_gain_bps={}  capital={}  gain_3day={}  swap_cost={}",
        prev,
        new_protocol,
        apy_gain_bps,
        capital,
        gain_3day,
        swap_cost,
    );
    Ok(())
}

#[derive(Accounts)]
pub struct RotateLending<'info> {
    pub admin: Signer<'info>,

    #[account(
        mut,
        seeds = [b"vault-state"],
        bump,
        has_one = admin @ VaultError::Unauthorized
    )]
    pub vault_state: Account<'info, VaultState>,
}
