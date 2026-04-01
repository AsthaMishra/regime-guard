// ---------------------------------------------------------------------------
// Jupiter v6 CPI constants
//
// Program: JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4
//
// Route data is constructed off-chain via the Jupiter Swap API:
//   POST https://quote-api.jup.ag/v6/swap
// and passed as `route_data: Vec<u8>` to the instruction.
//
// Route accounts are passed as `ctx.remaining_accounts` — the bot slices
// them from the Jupiter API response's `addressLookupTableAddresses` field.
//
// Reference: https://station.jup.ag/docs/apis/swap-api
// ---------------------------------------------------------------------------

/// Jupiter v6 Aggregator program ID (mainnet).
pub const JUPITER_PROGRAM_ID: &str = "JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4";

// ---------------------------------------------------------------------------
// Instruction discriminators
// Verified: sha256("global:shared_accounts_route")[..8]
// ---------------------------------------------------------------------------

/// Discriminator for `sharedAccountsRoute`.
/// sha256("global:shared_accounts_route")[..8]
pub const SHARED_ACCOUNTS_ROUTE_DISCRIMINATOR: [u8; 8] =
    [0xc1, 0x20, 0x9b, 0x33, 0x41, 0xd6, 0x9c, 0x81];

// ---------------------------------------------------------------------------
// Swap cost in basis points — used by total_drag_bps accounting.
// 8 bps = 0.08% flat, calibrated to Jupiter v6 SOL/USDC routing fees + slippage.
// Reduced from 15 bps based on observed Jupiter v6 execution on liquid pairs.
// ---------------------------------------------------------------------------
pub const SWAP_COST_BPS: u64 = 8;

// ---------------------------------------------------------------------------
// SwapDirection — used by jupiter_swap instruction.
// ---------------------------------------------------------------------------
use anchor_lang::prelude::*;

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum SwapDirection {
    /// USDC → JitoSOL: BasisActive entry. Produces JitoSOL for price hedge
    /// while earning ~7-8% staking + MEV yield on the spot leg.
    UsdcToJitosol,
    /// JitoSOL → USDC: BasisActive exit. Liquidates JitoSOL hedge back to USDC.
    JitosolToUsdc,
}
