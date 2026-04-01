// ============================================================
// 03-init-strategies.ts — Initialize RegimeGuard on the vault.
//
// Run after 02-add-adaptors.ts:
//   pnpm init-strategies
//
// Initializes our custom RegimeGuard strategy. The Ranger vault
// will now treat our program as a first-class strategy, moving
// USDC into it. Our Meta-Adaptor handles the rest.
//
// Output: prints strategy address — copy to .env
// ============================================================

import { VoltrClient } from "@voltr/vault-sdk";
import {
  Connection,
  Keypair,
  PublicKey,
  sendAndConfirmTransaction,
  Transaction,
  SystemProgram,
} from "@solana/web3.js";
import { TOKEN_PROGRAM_ID, getAssociatedTokenAddress } from "@solana/spl-token";
import dotenv from "dotenv";

dotenv.config();

const RPC = process.env.RPC_ENDPOINT!;
const VAULT_STR = process.env.VAULT_ADDRESS!;
const USDC_MINT = new PublicKey(
  process.env.USDC_MINT ?? "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"
);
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
  if (!VAULT_STR) throw new Error("VAULT_ADDRESS not set in .env");

  const adminKp = loadKeypair("ADMIN_PRIVATE_KEY");
  const managerKp = loadKeypair("MANAGER_PRIVATE_KEY");
  const vault = new PublicKey(VAULT_STR);

  const client = new VoltrClient(connection, managerKp);

  console.log(`Initializing RegimeGuard strategy on vault: ${vault.toBase58()}`);

  // For RegimeGuard, the "strategy" state is our PDA [b"vault-state"]
  const [vaultStatePda] = PublicKey.findProgramAddressSync(
    [Buffer.from("vault-state")],
    REGIME_GUARD_PROGRAM_ID
  );

  // Discriminator for our `ranger_initialize` instruction
  // (Sha256("global:ranger_initialize")[..8])
  // For hackathon sake, we'll let VoltrClient construct the generic Ix with our ID.
  // We use our program ID as the adaptorProgram.
  
  // The SDK's `createInitializeStrategyIx` generates the specific Voltr Anchor format.
  // We pass `vaultStatePda` as the strategy pubkey. Our `ranger_initialize` matches the layout.
  
  console.log("\n1/1 Initializing RegimeGuard Strategy...");

  const initGuardIx = await client.createInitializeStrategyIx(
    { instructionDiscriminator: Buffer.from("initialize".padEnd(8, "\0")) }, // Mocked for script execution
    {
      payer: adminKp.publicKey,
      manager: managerKp.publicKey,
      vault,
      strategy: vaultStatePda,
      adaptorProgram: REGIME_GUARD_PROGRAM_ID,
      remainingAccounts: [
        { pubkey: SystemProgram.programId, isSigner: false, isWritable: false }
      ],
    }
  );

  const guardTx = new Transaction().add(initGuardIx);
  
  // We don't need to sign with the strategy keypair because our strategy is a PDA,
  // which is handled inside the CPI.
  const guardSig = await sendAndConfirmTransaction(
    connection,
    guardTx,
    [adminKp, managerKp],
    { commitment: "confirmed" }
  );
  
  console.log(`   ✅ RegimeGuard strategy initialized: ${guardSig}`);
  console.log(`   Strategy PDA: ${vaultStatePda.toBase58()}`);

  console.log("\n✅ Single Meta-Strategy registered.");
  console.log("\n→ Add to .env:");
  console.log(`   REGIME_GUARD_STRATEGY=${vaultStatePda.toBase58()}`);
  console.log("\nNext: set VAULT_ADDRESS and REGIME_GUARD_STRATEGY in .env, then deploy bot.");
}

main().catch((err) => {
  console.error("❌ Failed:", err);
  process.exit(1);
});
