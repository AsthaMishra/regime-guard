// ============================================================
// 01-create-vault.ts — Initialize a Ranger Earn vault.
//
// Run once before deploying the bot:
//   pnpm create-vault
//
// Output: prints vault address — copy to VAULT_ADDRESS in .env
// Cost: ~0.15 SOL for account rent (paid by admin keypair)
// ============================================================

import { BN } from "@coral-xyz/anchor";
import { VoltrClient } from "@voltr/vault-sdk";
import {
  Connection,
  Keypair,
  sendAndConfirmTransaction,
  Transaction,
} from "@solana/web3.js";
import dotenv from "dotenv";

dotenv.config();

const RPC = process.env.RPC_ENDPOINT!;
const connection = new Connection(RPC, "confirmed");

// Load admin and manager keypairs.
function loadKeypair(envVar: string): Keypair {
  const key = process.env[envVar];
  if (!key) throw new Error(`${envVar} not set`);
  try {
    const arr = JSON.parse(key) as number[];
    return Keypair.fromSecretKey(Uint8Array.from(arr));
  } catch {
    // base58
    const { default: bs58 } = require("bs58");
    return Keypair.fromSecretKey(bs58.decode(key));
  }
}

async function main() {
  const adminKp = loadKeypair("ADMIN_PRIVATE_KEY");
  const managerKp = loadKeypair("MANAGER_PRIVATE_KEY");
  const usdcMint = process.env.USDC_MINT ?? "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";

  // Generate a new keypair for the vault account.
  const vaultKp = Keypair.generate();

  console.log("Creating Ranger Earn vault...");
  console.log(`  Admin:   ${adminKp.publicKey.toBase58()}`);
  console.log(`  Manager: ${managerKp.publicKey.toBase58()}`);
  console.log(`  Vault:   ${vaultKp.publicKey.toBase58()}`);

  const client = new VoltrClient(connection, adminKp);

  // Vault configuration.
  // Performance fees: 10% manager + 5% admin = 15% total.
  // No issuance/redemption fees — cleaner UX for hackathon demo.
  const initIx = await client.createInitializeVaultIx(
    {
      config: {
        maxCap: new BN("18446744073709551615"), // u64::MAX = unlimited cap
        startAtTs: new BN(Math.floor(Date.now() / 1000)),
        lockedProfitDegradationDuration: new BN(86400), // 24h degradation
        managerPerformanceFee: 1000, // 10% in basis points
        adminPerformanceFee: 500,   // 5% in basis points
        managerManagementFee: 0,    // no management fee
        adminManagementFee: 0,      // no management fee
        issuanceFee: 0,             // no entry fee
        redemptionFee: 0,           // no exit fee
        withdrawalWaitingPeriod: new BN(259200), // 3-day rolling lock
      },
      name: "RegimeGuard",
      description: "3-state adaptive yield vault",
    },
    {
      admin: adminKp.publicKey,
      manager: managerKp.publicKey,
      payer: adminKp.publicKey,
      vault: vaultKp.publicKey,
      vaultAssetMint: new (await import("@solana/web3.js")).PublicKey(usdcMint),
    }
  );

  const tx = new Transaction().add(initIx);
  const sig = await sendAndConfirmTransaction(
    connection,
    tx,
    [adminKp, vaultKp],
    { commitment: "confirmed" }
  );

  console.log("\n✅ Vault created!");
  console.log(`   Signature: ${sig}`);
  console.log(`   Vault address: ${vaultKp.publicKey.toBase58()}`);
  console.log("\n→ Add to .env:");
  console.log(`   VAULT_ADDRESS=${vaultKp.publicKey.toBase58()}`);
  console.log("\nNext: run pnpm add-adaptors");
}

main().catch((err) => {
  console.error("❌ Failed:", err);
  process.exit(1);
});
