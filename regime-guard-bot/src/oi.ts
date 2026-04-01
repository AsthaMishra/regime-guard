import { PublicKey } from "@solana/web3.js";
import { connection } from "./connection";
import { DRIFT } from "../constants";
import { log } from "./utils";

// ---------------------------------------------------------------
// Drift PerpMarket account layout (partial).
//
// The PerpMarket account is defined in the Drift v2 program.
// We only need the openInterest field at a known offset.
//
// Drift PerpMarket layout (Anchor discriminator 8 bytes, then fields):
//   openInterest is a u128 at byte offset ~600 in the account.
//
// ⚠️  Verify offset against the live Drift IDL before mainnet:
//   anchor idl fetch dRiftyHA39MWEi3m9aunc5MzRF1JYuBsbn6VPcn33UH
//   then find perpetual_market.open_interest field offset
//
// Alternative (safer): use @drift-labs/sdk to parse the account
//   import { DriftClient } from "@drift-labs/sdk"
//   const market = driftClient.getPerpMarketAccount(0);
//   market.amm.baseAssetAmountWithAmm (proxy for open interest)
// ---------------------------------------------------------------

// SOL-PERP PerpMarket PDA — derivation from Drift program.
// seeds = [b"perp_market", market_index.to_le_bytes()]
function findPerpMarketPda(marketIndex: number): PublicKey {
  const [pda] = PublicKey.findProgramAddressSync(
    [
      Buffer.from("perp_market"),
      (() => {
        const buf = Buffer.alloc(2);
        buf.writeUInt16LE(marketIndex, 0);
        return buf;
      })(),
    ],
    DRIFT.PROGRAM_ID
  );
  return pda;
}

// ---------------------------------------------------------------
// Read the openInterest field from the Drift SOL-PERP market.
//
// Returns the raw on-chain value as bigint.
// This is passed directly to snapshot_oi — the on-chain program
// stores it in the ring buffer and computes the delta %.
//
// Implementation note: we read the raw account bytes and parse
// openInterest manually to avoid adding the full @drift-labs/sdk
// dependency (which is large and not Railway-friendly for cold starts).
//
// Offset 600 is an estimate — see ⚠️ note above.
// ---------------------------------------------------------------
const OI_FIELD_OFFSET = 600; // byte offset of openInterest in PerpMarket
const OI_FIELD_SIZE = 16;    // u128 = 16 bytes

export async function fetchSolPerpOpenInterest(): Promise<bigint> {
  const marketPda = findPerpMarketPda(DRIFT.SOL_PERP_MARKET_INDEX);
  const accountInfo = await connection.getAccountInfo(marketPda);

  if (!accountInfo) {
    throw new Error(`Drift SOL-PERP market account not found: ${marketPda.toBase58()}`);
  }

  const data = accountInfo.data;
  if (data.length < OI_FIELD_OFFSET + OI_FIELD_SIZE) {
    throw new Error(
      `PerpMarket account data too short: ${data.length} bytes, expected at least ${OI_FIELD_OFFSET + OI_FIELD_SIZE}`
    );
  }

  // Read u128 little-endian from offset.
  // Solana/Borsh encodes u128 as 16 bytes, little-endian:
  //   byte[0] = LSB, byte[15] = MSB
  // Each byte is OR'd into position: slice[i] goes to bit position (8*i).
  const slice = data.slice(OI_FIELD_OFFSET, OI_FIELD_OFFSET + OI_FIELD_SIZE);
  let oi = BigInt(0);
  for (let i = 0; i < OI_FIELD_SIZE; i++) {
    oi = oi | (BigInt(slice[i]) << BigInt(8 * i));
  }

  log(`SOL-PERP openInterest: ${oi.toString()} (market=${marketPda.toBase58()})`);
  return oi;
}
