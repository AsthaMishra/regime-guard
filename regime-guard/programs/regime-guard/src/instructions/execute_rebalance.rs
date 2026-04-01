use anchor_lang::prelude::*;

use crate::error::VaultError;
use crate::events::RebalanceExecuted;
use crate::state::{Regime, VaultState};

// ---------------------------------------------------------------------------
// execute_rebalance — dispatch capital flows for the current regime.
//
// Capital flow per regime (from strategy doc):
//
//   BasisActive entry:
//     40% USDC → Jupiter swap → SOL spot (price hedge)
//     40% notional short SOL-PERP on Drift (1:1 delta-neutral)
//     20% stays in lending (liquidity buffer)
//     Max per leg: 40% of vault capital (hard cap, enforced on-chain)
//
//   BasisActive exit (on transition to LendingOnly/SafeMode):
//     Close Drift short → Jupiter SOL → USDC → deposit into lending
//
//   LendingOnly:
//     USDC split across Kamino + Marginfi at best APY.
//     Rotation gated by the 3-day payback rule (enforce via rotate_lending).
//
//   SafeMode:
//     100% USDC in single highest-APY lending protocol.
//     No perp exposure, no Jupiter swaps.
//
// NOTE: Capital movement is performed by the TypeScript bot calling the
// individual instructions (drift_open_short, deposit_marginfi, etc.) via
// Voltr SDK. This instruction is the on-chain dispatch signal used by the
// Ranger adaptor path.
// ---------------------------------------------------------------------------

/// Action tag constants — stored in the RebalanceExecuted event.
/// Fixed 32-byte arrays so events are easily parseable off-chain.
const ACTION_DEPOSIT_KAMINO: [u8; 32] = *b"deposit_kamino\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00";
const ACTION_DEPOSIT_MARGINFI: [u8; 32] = *b"deposit_marginfi\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00";
const ACTION_OPEN_DRIFT_SHORT: [u8; 32] = *b"open_drift_short\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00";
const ACTION_CLOSE_DRIFT_SHORT: [u8; 32] = *b"close_drift_short\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00";
const ACTION_SAFE_DEPOSIT: [u8; 32] = *b"safe_deposit\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00";

pub fn handler(ctx: Context<ExecuteRebalance>) -> Result<()> {
    let vault = &mut ctx.accounts.vault_state;

    // Admin identity enforced by has_one = admin on the account constraint.
    // Emergency pause blocks rebalance (no capital movement while paused).
    require!(!vault.emergency_pause, VaultError::EmergencyPaused);

    match vault.regime {
        // -------------------------------------------------------------------
        // BasisActive: Jupiter USDC→SOL + Drift open short.
        //
        // Capital flow:
        //   40% USDC → Jupiter swap → SOL spot (held as 1:1 price hedge)
        //   40% notional short SOL-PERP on Drift
        //   20% remains in Kamino/Marginfi as liquidity buffer
        // -------------------------------------------------------------------
        Regime::BasisActive => {
            // Bot calls: jupiter_swap (USDC→SOL) then drift_open_short.
            // 40% USDC → SOL spot hedge, 40% notional short on Drift.
            msg!("execute_rebalance: BasisActive — bot dispatches jupiter_swap + drift_open_short");
            emit!(RebalanceExecuted {
                regime: Regime::BasisActive,
                action: ACTION_OPEN_DRIFT_SHORT,
                amount_usdc: vault.drift_position_notional,
                drag_bps_this_op: 0,
            });
        }

        // -------------------------------------------------------------------
        // LendingOnly: route USDC to Kamino + Marginfi.
        // Rotation gated by 3-day payback require!() in rotate_lending.rs.
        // -------------------------------------------------------------------
        Regime::LendingOnly => {
            // Bot calls: deposit_kamino and/or deposit_marginfi.
            msg!("execute_rebalance: LendingOnly — bot dispatches deposit_kamino / deposit_marginfi");
            emit!(RebalanceExecuted {
                regime: Regime::LendingOnly,
                action: ACTION_DEPOSIT_KAMINO,
                amount_usdc: vault.kamino_deposited.saturating_add(vault.marginfi_deposited),
                drag_bps_this_op: 0,
            });
        }

        // -------------------------------------------------------------------
        // SafeMode: 100% USDC in single highest-APY protocol.
        // No perp exposure. No Jupiter swaps.
        // -------------------------------------------------------------------
        Regime::SafeMode => {
            // Bot calls: deposit_marginfi (primary) or deposit_kamino.
            msg!("execute_rebalance: SafeMode — bot dispatches deposit into primary lending protocol");
            emit!(RebalanceExecuted {
                regime: Regime::SafeMode,
                action: ACTION_SAFE_DEPOSIT,
                amount_usdc: vault.marginfi_deposited.saturating_add(vault.kamino_deposited),
                drag_bps_this_op: 0,
            });
        }
    }

    Ok(())
}

#[derive(Accounts)]
pub struct ExecuteRebalance<'info> {
    pub admin: Signer<'info>,

    #[account(
        mut,
        seeds = [b"vault-state"],
        bump,
        has_one = admin @ VaultError::Unauthorized
    )]
    pub vault_state: Account<'info, VaultState>,
}

// Suppress unused-constant warnings — these are emitted in events.
#[allow(dead_code)]
const _: () = {
    let _ = ACTION_DEPOSIT_MARGINFI;
    let _ = ACTION_CLOSE_DRIFT_SHORT;
};
