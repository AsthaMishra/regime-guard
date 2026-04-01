import axios from "axios";
import { config } from "./config";

// ---------------------------------------------------------------
// Structured logger — timestamp + message. Railway captures stdout.
// ---------------------------------------------------------------
export function log(msg: string, data?: unknown): void {
  const ts = new Date().toISOString();
  if (data !== undefined) {
    console.log(`[${ts}] ${msg}`, JSON.stringify(data, null, 2));
  } else {
    console.log(`[${ts}] ${msg}`);
  }
}

// ---------------------------------------------------------------
// Send an alert to the configured webhook (Slack/Discord).
// Fails silently — never let alerting crash the bot.
// ---------------------------------------------------------------
export async function sendAlert(message: string): Promise<void> {
  if (!config.alertWebhookUrl) return;
  try {
    await axios.post(config.alertWebhookUrl, { text: message }, { timeout: 5_000 });
  } catch {
    // Intentionally swallowed — alert failure must not crash the bot.
  }
}

// ---------------------------------------------------------------
// Sleep helper.
// ---------------------------------------------------------------
export function sleep(ms: number): Promise<void> {
  return new Promise((r) => setTimeout(r, ms));
}

// ---------------------------------------------------------------
// Format USDC lamports as human-readable string.
// ---------------------------------------------------------------
export function formatUsdc(lamports: bigint | number): string {
  const n = typeof lamports === "bigint" ? Number(lamports) : lamports;
  return `$${(n / 1_000_000).toFixed(2)} USDC`;
}
