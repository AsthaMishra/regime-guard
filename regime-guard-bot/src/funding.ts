import axios from "axios";
import { config } from "./config";
import { THRESHOLDS } from "../constants";
import { log, sendAlert } from "./utils";

// ---------------------------------------------------------------
// Drift funding rate API response shape.
// Endpoint: https://data.api.drift.trade/fundingRates?symbol=SOL-PERP
// ---------------------------------------------------------------
interface FundingRateEntry {
  recordId: string;
  ts: number;           // Unix timestamp of the 8h period end
  fundingRate: string;  // Raw funding rate as a decimal string (e.g. "0.000100")
  fundingRateLong: string;
  fundingRateShort: string;
  oraclePriceTwap: string;
  markPriceTwap: string;
}

interface FundingApiResponse {
  data: FundingRateEntry[];
}

// ---------------------------------------------------------------
// Encode a funding rate for on-chain storage.
//
// On-chain unit: rate_bps_scaled = rate_in_percent * 10_000
//   e.g.  fundingRate=0.0001 (0.01%/8h) → rate_in_percent=0.01 → scaled=100
//         fundingRate=-0.0005 (−0.05%/8h) → −500
//
// The API returns the rate as a fraction (not percent), so multiply by 100
// to get percent first, then by 10_000 for the on-chain encoding.
// ---------------------------------------------------------------
export function encodeRate(fundingRateDecimal: number): number {
  // fundingRateDecimal: e.g. 0.0001 for 0.01%
  const rateInPercent = fundingRateDecimal * 100;
  const rateBpsScaled = Math.round(rateInPercent * 10_000);
  return rateBpsScaled;
}

// ---------------------------------------------------------------
// Fetch the latest 8h funding rate from the Drift API.
// Returns the MOST RECENT completed period rate in rate_bps_scaled units.
// ---------------------------------------------------------------
export async function fetchLatestFundingRate(): Promise<{
  rateBpsScaled: number;
  timestamp: number;
  rawRate: number;
}> {
  const response = await axios.get<FundingApiResponse>(config.driftFundingApi, {
    timeout: 10_000,
    headers: { "Accept": "application/json" },
  });

  const entries = response.data.data;
  if (!entries || entries.length === 0) {
    throw new Error("Drift funding API returned empty response");
  }

  // Sort descending by timestamp, take the most recent completed period.
  const sorted = [...entries].sort((a, b) => b.ts - a.ts);
  const latest = sorted[0];

  const rawRate = parseFloat(latest.fundingRate);
  if (isNaN(rawRate)) {
    throw new Error(`Invalid fundingRate value: ${latest.fundingRate}`);
  }

  const rateBpsScaled = encodeRate(rawRate);

  log(`Funding rate: raw=${rawRate} (${(rawRate * 100).toFixed(4)}%/8h) → encoded=${rateBpsScaled}`);

  return {
    rateBpsScaled,
    timestamp: latest.ts,
    rawRate,
  };
}

// ---------------------------------------------------------------
// Compute the 3-period TWAP in rate_bps_scaled units.
// Used for pre-flight regime evaluation BEFORE writing to chain.
// ---------------------------------------------------------------
export async function fetchTwap(): Promise<{
  twapBpsScaled: number;
  rates: number[];
}> {
  const response = await axios.get<FundingApiResponse>(config.driftFundingApi, {
    timeout: 10_000,
    headers: { "Accept": "application/json" },
  });

  const entries = response.data.data;
  if (!entries || entries.length < 3) {
    throw new Error("Drift funding API returned fewer than 3 periods");
  }

  const sorted = [...entries].sort((a, b) => b.ts - a.ts);
  const latest3 = sorted.slice(0, 3);
  const rates = latest3.map((e) => encodeRate(parseFloat(e.fundingRate)));
  const twap = Math.round(rates.reduce((a, b) => a + b, 0) / 3);

  log(`TWAP: rates=${rates.join(",")} → twap=${twap} (threshold=${THRESHOLDS.ENTRY_TWAP})`);

  return { twapBpsScaled: twap, rates };
}

// ---------------------------------------------------------------
// Retry wrapper for API calls — 3 attempts with exponential backoff.
// ---------------------------------------------------------------
export async function withRetry<T>(
  fn: () => Promise<T>,
  label: string,
  maxAttempts = 3
): Promise<T> {
  for (let attempt = 1; attempt <= maxAttempts; attempt++) {
    try {
      return await fn();
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      if (attempt === maxAttempts) {
        const alertMsg = `❌ ${label} failed after ${maxAttempts} attempts: ${msg}`;
        log(alertMsg);
        await sendAlert(alertMsg);
        throw err;
      }
      const waitMs = 2 ** attempt * 1_000; // 2s, 4s, 8s
      log(`⚠️  ${label} attempt ${attempt} failed: ${msg}. Retrying in ${waitMs}ms...`);
      await new Promise((r) => setTimeout(r, waitMs));
    }
  }
  throw new Error("unreachable");
}
