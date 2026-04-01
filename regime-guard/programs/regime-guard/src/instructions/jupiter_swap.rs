use anchor_lang::prelude::*;
use anchor_lang::solana_program::instruction::Instruction;
use anchor_lang::solana_program::program::invoke_signed;
use anchor_spl::token::TokenAccount;

use crate::error::VaultError;
use crate::events::RebalanceExecuted;
use crate::jupiter::{SwapDirection, JUPITER_PROGRAM_ID, SHARED_ACCOUNTS_ROUTE_DISCRIMINATOR, SWAP_COST_BPS};
use crate::state::{VaultState, BPS_DENOMINATOR};

// ---------------------------------------------------------------------------
// jupiter_swap — Route a token swap through Jupiter v6.
//
// Used in two places:
//
//   BasisActive ENTRY (UsdcToJitosol):
//     Capital flow: vault USDC ATA → Jupiter → vault JitoSOL ATA
//     40% of vault USDC → JitoSOL (price hedge + ~7-8% staking yield)
//     Updates: vault.spot_jitosol_held += amount_out
//
//   BasisActive EXIT (JitosolToUsdc):
//     Capital flow: vault JitoSOL ATA → Jupiter → vault USDC ATA
//     Liquidates the full JitoSOL hedge back to USDC.
//     Updates: vault.spot_jitosol_held = 0
//
// Route data is constructed off-chain by the bot:
//   POST https://quote-api.jup.ag/v6/swap → extract swapInstruction.data
//   Pass as `route_data: Vec<u8>` (bot may omit the leading 8-byte discriminator;
//   this handler prepends SHARED_ACCOUNTS_ROUTE_DISCRIMINATOR).
//
// All route accounts (including vault token ATAs and vault PDA) are passed
// as ctx.remaining_accounts in the order returned by the Jupiter API.
// The vault PDA must be included as is_signer = true in remaining_accounts
// for the PDA signing to work via invoke_signed.
//
// `amount_out` is passed by the bot (taken from Jupiter API quote) because
// post-CPI account reload is not needed — the bot knows the expected output.
// A minimum-out slippage check can be added on the bot side using the quote.
//
// 8 bps swap cost is added to total_drag_bps on every successful swap.
// ---------------------------------------------------------------------------

/// Action tags for RebalanceExecuted events.
const ACTION_JUPITER_USDC_JITOSOL: [u8; 32] =
    *b"jupiter_usdc_to_jitosol\x00\x00\x00\x00\x00\x00\x00\x00\x00";
const ACTION_JUPITER_JITOSOL_USDC: [u8; 32] =
    *b"jupiter_jitosol_to_usdc\x00\x00\x00\x00\x00\x00\x00\x00\x00";

pub fn handler(
    ctx: Context<JupiterSwap>,
    // Serialised Jupiter route instruction data from the Swap API.
    // Do NOT include the 8-byte discriminator — this handler prepends it.
    route_data: Vec<u8>,
    // Lamports of the input token (USDC lamports for UsdcToJitosol; JitoSOL lamports for JitosolToUsdc).
    amount_in: u64,
    // Lamports of the output token (from Jupiter API quote). Used for accounting only.
    amount_out: u64,
    // Direction of the swap.
    direction: SwapDirection,
) -> Result<()> {
    let vault = &ctx.accounts.vault_state;

    // Emergency pause blocks all capital movement.
    require!(!vault.emergency_pause, VaultError::EmergencyPaused);
    require!(amount_in > 0, VaultError::ZeroAmount);
    require!(amount_out > 0, VaultError::ZeroAmount);

    // Balance check on the input token account.
    require!(
        ctx.accounts.input_token_account.amount >= amount_in,
        VaultError::InsufficientBalance
    );

    // For UsdcToJitosol entry: enforce 40% position cap on the USDC input.
    if direction == SwapDirection::UsdcToJitosol {
        let max_leg = ctx.accounts.input_token_account.amount
            .checked_mul(4_000) // 40%
            .and_then(|v| v.checked_div(BPS_DENOMINATOR))
            .ok_or(VaultError::MathOverflow)?;
        require!(amount_in <= max_leg, VaultError::PositionCapExceeded);
    }

    // Build the Jupiter sharedAccountsRoute instruction.
    // Data: [discriminator 8 bytes][route_data from bot]
    let mut ix_data = SHARED_ACCOUNTS_ROUTE_DISCRIMINATOR.to_vec();
    ix_data.extend_from_slice(&route_data);

    // Build account metas from remaining_accounts only — avoids lifetime conflicts.
    // The bot passes ALL required accounts (vault token ATAs, vault PDA, etc.)
    // in remaining_accounts in the exact order the Jupiter API specifies.
    let account_metas: Vec<anchor_lang::solana_program::instruction::AccountMeta> =
        ctx.remaining_accounts
            .iter()
            .map(|acc| {
                if acc.is_writable {
                    anchor_lang::solana_program::instruction::AccountMeta::new(
                        acc.key(),
                        acc.is_signer,
                    )
                } else {
                    anchor_lang::solana_program::instruction::AccountMeta::new_readonly(
                        acc.key(),
                        acc.is_signer,
                    )
                }
            })
            .collect();

    let ix = Instruction {
        program_id: ctx.accounts.jupiter_program.key(),
        accounts: account_metas,
        data: ix_data,
    };

    // Vault PDA signs via invoke_signed.
    // The bot must include vault_state in remaining_accounts with is_signer = true.
    let vault_bump = ctx.bumps.vault_state;
    let bump_slice = [vault_bump];
    let seeds: &[&[u8]] = &[b"vault-state", &bump_slice];

    // Pass only ctx.remaining_accounts — avoids mixing lifetime groups in Vec<AccountInfo>.
    invoke_signed(&ix, ctx.remaining_accounts, &[seeds])?;

    // Compute drag: 15 bps of amount_in (flat swap cost estimate).
    let drag = amount_in
        .checked_mul(SWAP_COST_BPS)
        .and_then(|v| v.checked_div(BPS_DENOMINATOR))
        .unwrap_or(0);

    // Update vault state.
    let vault = &mut ctx.accounts.vault_state;
    vault.total_drag_bps = vault.total_drag_bps.saturating_add(drag);

    let action = match direction {
        SwapDirection::UsdcToJitosol => {
            // USDC → JitoSOL entry: record JitoSOL received as the spot hedge.
            vault.spot_jitosol_held = vault.spot_jitosol_held.saturating_add(amount_out);
            ACTION_JUPITER_USDC_JITOSOL
        }
        SwapDirection::JitosolToUsdc => {
            // JitoSOL → USDC exit: liquidate the full spot hedge.
            vault.spot_jitosol_held = 0;
            ACTION_JUPITER_JITOSOL_USDC
        }
    };

    emit!(RebalanceExecuted {
        regime: vault.regime,
        action,
        amount_usdc: match direction {
            SwapDirection::UsdcToJitosol => amount_in,
            SwapDirection::JitosolToUsdc => amount_out,
        },
        drag_bps_this_op: drag,
    });

    msg!(
        "Jupiter swap: direction={:?} amount_in={} amount_out={} drag_bps={} spot_jitosol_held={}",
        direction,
        amount_in,
        amount_out,
        drag,
        vault.spot_jitosol_held,
    );
    Ok(())
}

#[derive(Accounts)]
pub struct JupiterSwap<'info> {
    pub admin: Signer<'info>,

    #[account(
        mut,
        seeds = [b"vault-state"],
        bump,
        has_one = admin @ VaultError::Unauthorized
    )]
    pub vault_state: Account<'info, VaultState>,

    /// Input token account (USDC ATA for UsdcToJitosol; JitoSOL ATA for JitosolToUsdc).
    /// Owned by vault PDA. Used for pre-swap balance validation only.
    /// Must also be present in remaining_accounts for the CPI.
    pub input_token_account: Account<'info, TokenAccount>,

    /// CHECK: Jupiter v6 Aggregator program — verified by program ID constraint.
    #[account(
        constraint = jupiter_program.key().to_string() == JUPITER_PROGRAM_ID
            @ VaultError::InvalidProgramId
    )]
    pub jupiter_program: UncheckedAccount<'info>,

    pub token_program: Program<'info, anchor_spl::token::Token>,
    // remaining_accounts: ALL Jupiter route accounts in the order from the API,
    // including vault token ATAs and vault PDA (with is_signer = true for vault PDA).
}
