import { PublicKey } from "@solana/web3.js";

// ============================================================
// Ranger Earn — deployed adaptor program IDs (mainnet)
// Source: https://docs.ranger.finance/security/deployed-programs
// ============================================================
export const RANGER = {
  VAULT_PROGRAM: new PublicKey("vVoLTRjQmtFpiYoegx285Ze4gsLJ8ZxgFKVcuvmG1a8"),
  LENDING_ADAPTOR: new PublicKey("aVoLTRCRt3NnnchvLYH6rMYehJHwM5m45RmLBZq7PGz"),
  DRIFT_ADAPTOR: new PublicKey("EBN93eXs5fHGBABuajQqdsKRkCgaqtJa8vEFD6vKXiP"),
  KAMINO_ADAPTOR: new PublicKey("to6Eti9CsC5FGkAtqiPphvKD2hiQiLsS8zWiDBqBPKR"),
};

// ============================================================
// Marginfi v2 — USDC bank (mainnet)
// Used for LendingOnly and SafeMode regimes.
// ============================================================
export const MARGINFI = {
  PROGRAM_ID: new PublicKey("MFv2hWf31Z9kbCa1snEPdcnevYKFR4JKAn7dHvnNDLe"),
  LOOKUP_TABLE: new PublicKey("HGmknUTUmeovMc9ryERNWG6UFZDFDVr9xrum3ZhyL4fC"),
  MAIN_MARKET: {
    GROUP: new PublicKey("4qp6Fx6tnZkY5Wropq9wUYgtFxXKwE6viZxFHg3rdAG8"),
    USDC: {
      BANK: new PublicKey("2s37akK2eyBbp8DZgCm7RtsaEz8eJP3Nxd4urLHQv7yB"),
      ORACLE: new PublicKey("Gnt27xtC473ZT2Mw5u8wZ68Z3gULkSTb5DuxJy7eJotD"),
    },
  },
};

// ============================================================
// Kamino Lend (klend) — USDC reserve (mainnet)
// Backup lending protocol for LendingOnly rotation.
// ============================================================
export const KLEND = {
  PROGRAM_ID: new PublicKey("KLend2g3cP87fffoy8q1mQqGKjrL9iPMRoUzTQLNMnk"),
  SCOPE_ORACLE: new PublicKey("3NJYftD5sjVfxSnUdZ1wVML8f3aC6mp1CXCL6L7TnU8C"),
  LOOKUP_TABLE: new PublicKey("284iwGtA9X9aLy3KsyV8uT2pXLARhYbiSi5SiM2g47M2"),
  MAIN_MARKET: {
    LENDING_MARKET: new PublicKey("7u3HeHxYDLhnCoErrtycNokbQYbWGzLs6JSDqGAv5PfF"),
    USDC: {
      RESERVE: new PublicKey("D6q6wuQSrifJKZYpR1M8R4YawnLDtDsMmWM1NbBmgJ59"),
    },
  },
};

// ============================================================
// Drift v2 — SOL-PERP market (mainnet)
// Used for BasisActive regime short position.
// ============================================================
export const DRIFT = {
  PROGRAM_ID: new PublicKey("dRiftyHA39MWEi3m9aunc5MzRF1JYuBsbn6VPcn33UH"),
  LOOKUP_TABLE: new PublicKey("Fpys8GRa5RBWfyeN7AaDUwFGD1zkDCA4z3t4CJLV8dfL"),
  STATE: new PublicKey("5zpq7DvB6UdFFvpmBPspGPNfUGoBRRCE2HHg5u3gxcsN"),
  SOL_PERP_MARKET_INDEX: 0,
  SPOT: {
    USDC: { MARKET_INDEX: 0 },
  },
};

// ============================================================
// Token mints (mainnet)
// ============================================================
export const MINTS = {
  USDC: new PublicKey("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"),
};

// ============================================================
// Funding rate thresholds — must match on-chain state.rs constants.
// ============================================================
export const THRESHOLDS = {
  ENTRY_TWAP: 200,   // +0.020%/8h in rate_bps_scaled units (calibrated optimum)
  EXIT_TWAP: 30,      // +0.003%/8h
  OI_DROP_PCT: -1000, // -10% OI delta (oi_delta_pct_x100 units)
  COOLDOWN_SECS: 43_200, // 12h
};

// ============================================================
// Regime enum — mirrors on-chain Regime enum (Borsh ordinal).
// ============================================================
export enum Regime {
  BasisActive = 0,
  LendingOnly = 1,
  SafeMode = 2,
}
