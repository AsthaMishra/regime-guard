// ============================================================
// 02-add-adaptors.ts — Register RegimeGuard as the Meta-Adaptor.
//
// Run after 01-create-vault.ts:
//   pnpm add-adaptors
//
// Registers our custom RegimeGuard Rust program as the primary
// strategy adaptor for the Ranger Earn vault.
// ============================================================

import { VoltrClient } from "@voltr/vault-sdk";
import {
  Connection,
  Keypair,
  PublicKey,
  sendAndConfirmTransaction,
  Transaction,
} from "@solana/web3.js";
import dotenv from "dotenv";

dotenv.config();

const RPC = process.env.RPC_ENDPOINT!;
const VAULT = process.env.VAULT_ADDRESS!;
const connection = new Connection(RPC, "confirmed");

function loadKeypair(envVar: string): Keypair {
  const key = process.env[envVar];
  if (!key) throw new Error(`${envVar} not set`);
  try {
    const arr = JSON.parse(key) as number[];
    return Keypair.fromSecretKey(Uint8Array.from(arr));
  } catch {
    const { default: bs58 } = require("bs58");
    return Keypair.fromSecretKey(bs58.decode(key));
  }
}

// Our custom RegimeGuard Adaptor Program (Meta-Adaptor)
const REGIME_GUARD_PROGRAM_ID = new PublicKey("Xaa95fbcKxPffiTzGJgxxs4LbXVdY4SXb7fCZuW16mj");

async function main() {
  if (!VAULT) throw new Error("VAULT_ADDRESS not set in .env");

  const adminKp = loadKeypair("ADMIN_PRIVATE_KEY");
  const vault = new PublicKey(VAULT);

  const client = new VoltrClient(connection, adminKp);

  console.log(`Adding adaptors to vault: ${vault.toBase58()}`);

  // Register RegimeGuard as the Meta-Adaptor
  console.log("\nAdding RegimeGuard Meta-Adaptor...");
  const guardIx = await client.createAddAdaptorIx({
    vault,
    admin: adminKp.publicKey,
    payer: adminKp.publicKey,
    adaptorProgram: REGIME_GUARD_PROGRAM_ID,
  });
  
  const guardTx = new Transaction().add(guardIx);
  const guardSig = await sendAndConfirmTransaction(connection, guardTx, [adminKp], {
    commitment: "confirmed",
  });
  console.log(`   ✅ RegimeGuard Adaptor added! Signature: ${guardSig}`);

  console.log("\n✅ All adaptors registered.");
  console.log("Next: run pnpm init-strategies");
}

main().catch((err) => {
  console.error("❌ Failed:", err);
  process.exit(1);
});
