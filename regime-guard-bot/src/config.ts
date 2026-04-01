import { z } from "zod";
import dotenv from "dotenv";
import { Keypair, PublicKey } from "@solana/web3.js";
import bs58 from "bs58";

dotenv.config();

// ---------------------------------------------------------------
// Config schema — validated at startup. Bot crashes fast if any
// required env var is missing or malformed (fail-fast principle).
// ---------------------------------------------------------------
const ConfigSchema = z.object({
  RPC_ENDPOINT: z.string().url(),
  ADMIN_PRIVATE_KEY: z.string().min(32),
  MANAGER_PRIVATE_KEY: z.string().min(32),
  REGIME_GUARD_PROGRAM_ID: z.string(),
  VAULT_ADDRESS: z.string().optional(),
  LENDING_STRATEGY_ADDRESS: z.string().optional(),
  DRIFT_STRATEGY_ADDRESS: z.string().optional(),
  USDC_MINT: z.string().default("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"),
  DRIFT_FUNDING_API: z
    .string()
    .default("https://data.api.drift.trade/fundingRates?symbol=SOL-PERP"),
  ALERT_WEBHOOK_URL: z.string().optional(),
  DEPLOY_PCT: z.coerce.number().min(1).max(100).default(80),
  MIN_REBALANCE_AMOUNT: z.coerce.number().default(1_000_000),
});

function parsePrivateKey(key: string): Keypair {
  try {
    // Try base58 first (Phantom export format)
    const bytes = bs58.decode(key);
    return Keypair.fromSecretKey(bytes);
  } catch {
    // Fall back to JSON array format (Solana CLI format)
    const arr = JSON.parse(key) as number[];
    return Keypair.fromSecretKey(Uint8Array.from(arr));
  }
}

function loadConfig() {
  const parsed = ConfigSchema.safeParse(process.env);
  if (!parsed.success) {
    console.error("❌ Invalid configuration:");
    console.error(parsed.error.format());
    process.exit(1);
  }

  const env = parsed.data;

  return {
    rpcEndpoint: env.RPC_ENDPOINT,
    adminKp: parsePrivateKey(env.ADMIN_PRIVATE_KEY),
    managerKp: parsePrivateKey(env.MANAGER_PRIVATE_KEY),
    programId: new PublicKey(env.REGIME_GUARD_PROGRAM_ID),
    vaultAddress: env.VAULT_ADDRESS ? new PublicKey(env.VAULT_ADDRESS) : null,
    lendingStrategy: env.LENDING_STRATEGY_ADDRESS
      ? new PublicKey(env.LENDING_STRATEGY_ADDRESS)
      : null,
    driftStrategy: env.DRIFT_STRATEGY_ADDRESS
      ? new PublicKey(env.DRIFT_STRATEGY_ADDRESS)
      : null,
    usdcMint: new PublicKey(env.USDC_MINT),
    driftFundingApi: env.DRIFT_FUNDING_API,
    alertWebhookUrl: env.ALERT_WEBHOOK_URL,
    deployPct: env.DEPLOY_PCT,
    minRebalanceAmount: env.MIN_REBALANCE_AMOUNT,
  };
}

export type Config = ReturnType<typeof loadConfig>;
export const config = loadConfig();
