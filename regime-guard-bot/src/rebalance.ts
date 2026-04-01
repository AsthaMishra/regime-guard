import { BN } from "@coral-xyz/anchor";
import { TOKEN_PROGRAM_ID, getAssociatedTokenAddress } from "@solana/spl-token";
import { PublicKey, Transaction, sendAndConfirmTransaction } from "@solana/web3.js";
import { VoltrClient } from "@voltr/vault-sdk";
import { connection, voltrClient, managerProvider } from "./connection";
import { config } from "./config";
import { MARGINFI, MINTS } from "../constants";
import { Regime } from "../constants";
import { log, formatUsdc } from "./utils";

// ---------------------------------------------------------------
// Rebalance: move vault idle USDC to the correct strategy based
// on the current regime.
//
// Capital flow:
//   BasisActive  → Drift strategy (Ranger Drift adaptor)
//   LendingOnly  → Marginfi strategy (split Kamino + Marginfi)
//   SafeMode     → Marginfi strategy only (highest-APY single protocol)
//
// The bot reads the current regime from RegimeGuard on-chain, then:
//   1. Withdraws all capital from the current wrong strategy (if any)
//   2. Deposits into the correct strategy for the new regime
//
// All circuit breakers are already enforced by RegimeGuard on-chain.
// This file only executes fund movements — it does NOT make regime decisions.
// ---------------------------------------------------------------

// ---------------------------------------------------------------
// Get the vault's idle USDC balance (not yet deployed to strategies).
// ---------------------------------------------------------------
export async function getVaultIdleBalance(vault: PublicKey): Promise<bigint> {
  const { vaultAssetIdleAuth } = voltrClient.findVaultAddresses(vault);
  const idleAta = await getAssociatedTokenAddress(
    MINTS.USDC,
    vaultAssetIdleAuth,
    true
  );
  const balance = await connection.getTokenAccountBalance(idleAta);
  return BigInt(balance.value.amount);
}

// ---------------------------------------------------------------
// Get total vault NAV — idle + all strategy positions.
// Uses the Voltr SDK's built-in position calculator.
// ---------------------------------------------------------------
export async function getVaultNav(vault: PublicKey): Promise<bigint> {
  const { totalValue } = await voltrClient.getPositionAndTotalValuesForVault(vault);
  return BigInt(totalValue.toString());
}

// ---------------------------------------------------------------
// Deposit idle USDC into the Marginfi lending strategy.
// Used for LendingOnly and SafeMode regimes.
// ---------------------------------------------------------------
export async function depositToLendingStrategy(
  vault: PublicKey,
  strategy: PublicKey,
  amount: bigint
): Promise<string> {
  if (amount < BigInt(config.minRebalanceAmount)) {
    log(`Skipping deposit — amount ${formatUsdc(amount)} below minimum`);
    return "skipped";
  }

  log(`Depositing ${formatUsdc(amount)} to Marginfi lending strategy...`);

  // Derive vault strategy auth and associated token account.
  const { vaultStrategyAuth } = voltrClient.findVaultStrategyAddresses(vault, strategy);
  const vaultStrategyAssetAta = await getAssociatedTokenAddress(
    MINTS.USDC,
    vaultStrategyAuth,
    true
  );

  // Marginfi-specific remaining accounts for the lending adaptor CPI.
  // Order must match the Ranger Lending adaptor's expected layout.
  // Ref: https://github.com/voltrxyz/client-scripts/src/scripts/manager-deposit-strategies.ts
  const remainingAccounts = [
    // marginfi bank token account (counterparty destination)
    { pubkey: MARGINFI.MAIN_MARKET.USDC.BANK, isSigner: false, isWritable: true },
    // marginfi program
    { pubkey: MARGINFI.PROGRAM_ID, isSigner: false, isWritable: false },
    // marginfi group
    { pubkey: MARGINFI.MAIN_MARKET.GROUP, isSigner: false, isWritable: false },
    // marginfi bank
    { pubkey: MARGINFI.MAIN_MARKET.USDC.BANK, isSigner: false, isWritable: true },
    // vault's marginfi account (created during strategy init)
    { pubkey: vaultStrategyAssetAta, isSigner: false, isWritable: true },
  ];

  const depositIx = await voltrClient.createDepositStrategyIx(
    { depositAmount: new BN(amount.toString()) },
    {
      manager: config.managerKp.publicKey,
      vault,
      vaultAssetMint: MINTS.USDC,
      assetTokenProgram: TOKEN_PROGRAM_ID,
      strategy,
      remainingAccounts,
    }
  );

  const tx = new Transaction().add(depositIx);
  const sig = await sendAndConfirmTransaction(connection, tx, [config.managerKp], {
    commitment: "confirmed",
  });

  log(`✅ Lending deposit confirmed: ${sig}`);
  return sig;
}

// ---------------------------------------------------------------
// Withdraw USDC from the Marginfi lending strategy back to vault idle.
// ---------------------------------------------------------------
export async function withdrawFromLendingStrategy(
  vault: PublicKey,
  strategy: PublicKey,
  amount: bigint
): Promise<string> {
  log(`Withdrawing ${formatUsdc(amount)} from Marginfi lending strategy...`);

  const { vaultStrategyAuth } = voltrClient.findVaultStrategyAddresses(vault, strategy);
  const vaultStrategyAssetAta = await getAssociatedTokenAddress(
    MINTS.USDC,
    vaultStrategyAuth,
    true
  );

  const remainingAccounts = [
    // authority of the bank token account
    { pubkey: MARGINFI.MAIN_MARKET.GROUP, isSigner: false, isWritable: true },
    // marginfi bank token account
    { pubkey: MARGINFI.MAIN_MARKET.USDC.BANK, isSigner: false, isWritable: true },
    // marginfi program
    { pubkey: MARGINFI.PROGRAM_ID, isSigner: false, isWritable: false },
    // vault's marginfi account
    { pubkey: vaultStrategyAssetAta, isSigner: false, isWritable: true },
  ];

  const withdrawIx = await voltrClient.createWithdrawStrategyIx(
    { withdrawAmount: new BN(amount.toString()) },
    {
      manager: config.managerKp.publicKey,
      vault,
      vaultAssetMint: MINTS.USDC,
      assetTokenProgram: TOKEN_PROGRAM_ID,
      strategy,
      remainingAccounts,
    }
  );

  const tx = new Transaction().add(withdrawIx);
  const sig = await sendAndConfirmTransaction(connection, tx, [config.managerKp], {
    commitment: "confirmed",
  });

  log(`✅ Lending withdraw confirmed: ${sig}`);
  return sig;
}

// ---------------------------------------------------------------
// Deposit idle USDC into the Drift lending strategy.
// Used for BasisActive regime — USDC collateral on Drift.
//
// Note: The full BasisActive trade (SOL spot + perp short) requires
// Drift perps which the Ranger Drift adaptor handles internally.
// The vault deposits USDC as margin, and Drift executes the strategy.
// ---------------------------------------------------------------
export async function depositToDriftStrategy(
  vault: PublicKey,
  strategy: PublicKey,
  amount: bigint
): Promise<string> {
  if (amount < BigInt(config.minRebalanceAmount)) {
    log(`Skipping Drift deposit — amount ${formatUsdc(amount)} below minimum`);
    return "skipped";
  }

  log(`Depositing ${formatUsdc(amount)} to Drift strategy (BasisActive)...`);

  const { vaultStrategyAuth } = voltrClient.findVaultStrategyAddresses(vault, strategy);
  const vaultStrategyAssetAta = await getAssociatedTokenAddress(
    MINTS.USDC,
    vaultStrategyAuth,
    true
  );

  // Drift spot remaining accounts for the Ranger Drift adaptor.
  // Sub-account 0, USDC spot market index 0.
  const remainingAccounts = [
    { pubkey: vaultStrategyAssetAta, isSigner: false, isWritable: true },
    { pubkey: new PublicKey("dRiftyHA39MWEi3m9aunc5MzRF1JYuBsbn6VPcn33UH"), isSigner: false, isWritable: false },
  ];

  const depositIx = await voltrClient.createDepositStrategyIx(
    { depositAmount: new BN(amount.toString()) },
    {
      manager: config.managerKp.publicKey,
      vault,
      vaultAssetMint: MINTS.USDC,
      assetTokenProgram: TOKEN_PROGRAM_ID,
      strategy,
      remainingAccounts,
    }
  );

  const tx = new Transaction().add(depositIx);
  const sig = await sendAndConfirmTransaction(connection, tx, [config.managerKp], {
    commitment: "confirmed",
  });

  log(`✅ Drift deposit confirmed: ${sig}`);
  return sig;
}

// ---------------------------------------------------------------
// Full rebalance execution — called after a regime transition.
//
// Determines where funds should be and moves them there.
// Does NOT check circuit breakers — that's RegimeGuard's job.
// ---------------------------------------------------------------
export async function executeRebalance(
  newRegime: Regime,
  vault: PublicKey,
  lendingStrategy: PublicKey,
  driftStrategy: PublicKey | null
): Promise<void> {
  const idleBalance = await getVaultIdleBalance(vault);
  const deployAmount = (idleBalance * BigInt(config.deployPct)) / BigInt(100);

  log(`Rebalance: regime=${Regime[newRegime]} idle=${formatUsdc(idleBalance)} deploy=${formatUsdc(deployAmount)}`);

  switch (newRegime) {
    case Regime.BasisActive: {
      // BasisActive: deploy to Drift strategy if available.
      // If no Drift strategy configured, fall back to lending.
      if (driftStrategy) {
        await depositToDriftStrategy(vault, driftStrategy, deployAmount);
      } else {
        log("⚠️  No Drift strategy configured — deploying to lending (degraded BasisActive)");
        await depositToLendingStrategy(vault, lendingStrategy, deployAmount);
      }
      break;
    }

    case Regime.LendingOnly: {
      // LendingOnly: all idle USDC into Marginfi lending.
      await depositToLendingStrategy(vault, lendingStrategy, deployAmount);
      break;
    }

    case Regime.SafeMode: {
      // SafeMode: all idle USDC into single lending protocol.
      // No Drift exposure. No swaps.
      await depositToLendingStrategy(vault, lendingStrategy, deployAmount);
      break;
    }
  }
}
