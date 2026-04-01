import { Connection } from "@solana/web3.js";
import { AnchorProvider, Wallet } from "@coral-xyz/anchor";
import { VoltrClient } from "@voltr/vault-sdk";
import { config } from "./config";

// Single shared connection — reused across all calls.
export const connection = new Connection(config.rpcEndpoint, {
  commitment: "confirmed",
  confirmTransactionInitialTimeout: 60_000,
});

// Anchor provider using admin keypair (for RegimeGuard CPI calls).
export const adminProvider = new AnchorProvider(
  connection,
  new Wallet(config.adminKp),
  { commitment: "confirmed" }
);

// Anchor provider using manager keypair (for Voltr strategy calls).
export const managerProvider = new AnchorProvider(
  connection,
  new Wallet(config.managerKp),
  { commitment: "confirmed" }
);

// Voltr client for Ranger Earn vault operations.
export const voltrClient = new VoltrClient(connection, new Wallet(config.managerKp));
