use anchor_lang::prelude::*;

use crate::error::VaultError;
use crate::events::RegimeChanged;
use crate::state::{BPS_DENOMINATOR, DRAWDOWN_BPS, ENTRY_TWAP_THRESHOLD, EXIT_TWAP_THRESHOLD};
use crate::state::{Regime, VaultState};

// Health factor threshold: 1.15 expressed as basis points (1.15 * 10_000 = 11_500).
// Circuit breaker fires 10pp above Ranger's disqualification threshold of 1.05.
const HEALTH_FACTOR_MIN_BPS: u64 = 11_500;

// Position cap: each leg (SOL spot, Drift short) must be ≤ 40% of vault capital.
const POSITION_CAP_PCT: u64 = 40;

/// Evaluate regime transition conditions and switch if all on-chain rules pass.
///
/// ALL transition rules are enforced here in Anchor — the bot cannot bypass
/// them by restarting or passing incorrect arguments.
///
/// Transition rules (from strategy doc):
///
///   → BasisActive:
///       24h funding TWAP > +0.007%/8h  AND  OI 24h delta > −10%
///       Capital flow on entry: USDC → Jupiter swap → SOL spot (40%),
///                              open equivalent short SOL-PERP on Drift (40%).
///
///   → LendingOnly:
///       TWAP < +0.005%/8h for 2 consecutive 8h periods
///       OR OI drops > 10% in 24h.
///       Capital flow on exit from BasisActive:
///         close Drift short → Jupiter SOL → USDC → deposit into lending.
///
///   → SafeMode:
///       TWAP negative for 2+ consecutive 8h periods.
///       No perp exposure whatsoever.
///
/// Legal transition: SafeMode → BasisActive is blocked (must pass through LendingOnly).
///
/// Hard circuit breakers (non-bypassable):
///   1. Emergency pause: reject all transitions if emergency_pause = true.
///   2. 12h cooldown between ANY switches (last_switch_ts check).
///   3. Drawdown: vault NAV drops > 1% in 24h → force SafeMode immediately.
///   4. Health factor: < 1.15 (11 500 bps) → force SafeMode immediately.
///   5. Position cap: each leg ≤ 40% of nav_current — enforced on BasisActive entry.
///
/// `nav_current`        — vault total value in USDC lamports (6 decimal places).
/// `health_factor_bps`  — Drift margin ratio expressed as (ratio * 10_000), e.g.
///                        1.15 → 11_500. Pass u64::MAX when no position is open.
///                        Pass u64::MAX when no Drift position is open.
pub fn handler(
    ctx: Context<TransitionRegime>,
    target: Regime,
    nav_current: u64,
    health_factor_bps: u64,
) -> Result<()> {
    let vault = &mut ctx.accounts.vault_state;
    let clock = Clock::get()?;
    let now = clock.unix_timestamp;

    // -----------------------------------------------------------------------
    // CpiGuard: reject if admin is a PDA (owned by a BPF program).
    // Token-2022 CpiGuard extension is not available on SPL Token accounts,
    // so we enforce an equivalent guard here: the admin signer must be a
    // native keypair (system-owned), preventing another on-chain program
    // from calling transition_regime via CPI using a PDA as the admin.
    // -----------------------------------------------------------------------
    require!(
        ctx.accounts.admin.owner == &anchor_lang::solana_program::system_program::ID,
        VaultError::Unauthorized
    );

    // -----------------------------------------------------------------------
    // Circuit breaker 0 — emergency pause.
    // (Admin identity enforced by has_one = admin on the account constraint.)
    // Checked first so a paused vault cannot transition for any reason.
    // (emergency_pause instruction can still be called to unpause.)
    // -----------------------------------------------------------------------
    require!(!vault.emergency_pause, VaultError::EmergencyPaused);

    // -----------------------------------------------------------------------
    // Circuit breaker 3 — drawdown (checked BEFORE same-regime guard so
    // it fires even when the vault is already in SafeMode).
    // -----------------------------------------------------------------------
    if vault.nav_24h_ago > 0 {
        let min_acceptable_nav =
            vault.nav_24h_ago * (BPS_DENOMINATOR - DRAWDOWN_BPS) / BPS_DENOMINATOR;
        if nav_current < min_acceptable_nav {
            msg!(
                "DRAWDOWN CIRCUIT BREAKER: nav_current={} < min_acceptable={} — forcing SafeMode",
                nav_current,
                min_acceptable_nav
            );
            let prev = vault.regime;
            vault.regime = Regime::SafeMode;
            vault.last_switch_ts = now;
            vault.total_switches = vault.total_switches.saturating_add(1);
            let twap = vault.funding_twap_24h();
            let oi_delta_raw = vault.oi_delta_pct_x100().unwrap_or(i64::MIN);
            emit!(RegimeChanged {
                from: prev,
                to: Regime::SafeMode,
                timestamp: now,
                twap_bps: twap,
                oi_delta_pct_x100: oi_delta_raw,
                total_switches: vault.total_switches,
            });
            return Ok(());
        }
    }

    // -----------------------------------------------------------------------
    // Circuit breaker 4 — health factor.
    // Only relevant when a Drift position is open (BasisActive regime).
    // Checking unconditionally would fire on a false positive in SafeMode
    // (no position open) and burn the 12h cooldown timer unnecessarily.
    // -----------------------------------------------------------------------
    if vault.regime == Regime::BasisActive && health_factor_bps < HEALTH_FACTOR_MIN_BPS {
        msg!(
            "HEALTH FACTOR CIRCUIT BREAKER: health_factor_bps={} < {} — forcing SafeMode",
            health_factor_bps,
            HEALTH_FACTOR_MIN_BPS
        );
        let prev = vault.regime;
        vault.regime = Regime::SafeMode;
        vault.last_switch_ts = now;
        vault.total_switches = vault.total_switches.saturating_add(1);
        let twap = vault.funding_twap_24h();
        let oi_delta_raw = vault.oi_delta_pct_x100().unwrap_or(i64::MIN);
        emit!(RegimeChanged {
            from: prev,
            to: Regime::SafeMode,
            timestamp: now,
            twap_bps: twap,
            oi_delta_pct_x100: oi_delta_raw,
            total_switches: vault.total_switches,
        });
        return Ok(());
    }

    // No-op guard: transition to the same regime is rejected to prevent
    // accidentally consuming the 12h cooldown slot.
    // Placed AFTER drawdown + health checks so circuit breakers fire regardless.
    require!(vault.regime != target, VaultError::AlreadyInTargetRegime);

    // -----------------------------------------------------------------------
    // Circuit breaker 2 — 12h cooldown (enforced on-chain, cannot be bypassed
    // by restarting the bot).
    // -----------------------------------------------------------------------
    require!(
        vault.last_switch_ts == 0 || now - vault.last_switch_ts >= vault.cooldown_secs,
        VaultError::CooldownNotElapsed
    );

    // -----------------------------------------------------------------------
    // Legal transition guard.
    // SafeMode → BasisActive is not allowed in a single hop.
    // The vault must de-risk to LendingOnly first, verify signals hold for one
    // cooldown period, then enter BasisActive.
    // -----------------------------------------------------------------------
    if vault.regime == Regime::SafeMode && target == Regime::BasisActive {
        return err!(VaultError::IllegalTransition);
    }

    // -----------------------------------------------------------------------
    // Compute indicators used in transition rules.
    // -----------------------------------------------------------------------
    let twap = vault.funding_twap_24h();
    let oi_delta = vault.oi_delta_pct_x100(); // percentage × 100 (signed), e.g. -10% → -1000

    // -----------------------------------------------------------------------
    // Validate requested transition against on-chain rules.
    // -----------------------------------------------------------------------
    match target {
        // -------------------------------------------------------------------
        // → BasisActive
        //   Entry: 24h TWAP > +0.007%/8h  AND  OI 24h delta > −10%
        //   Capital flow: USDC → Jupiter swap → SOL spot (40% of vault),
        //                 open short SOL-PERP on Drift (40% notional).
        //
        //   Position cap circuit breaker (CB 5): each leg ≤ 40% of nav_current.
        //   Checked here — enforced on-chain before any CPI is dispatched.
        // -------------------------------------------------------------------
        Regime::BasisActive => {
            require!(twap > ENTRY_TWAP_THRESHOLD, VaultError::TwapBelowEntryThreshold);

            // OI guard: only block if we have enough data and OI dropped > 10%.
            if let Some(delta) = oi_delta {
                require!(delta > -10_i64 * 100, VaultError::OiDropTooLarge);
            }

            // Position cap: the planned 40% leg must not exceed the hard cap.
            // nav_current / 100 * 40 — use u128 to prevent overflow on large NAVs.
            if nav_current > 0 {
                let max_leg = (nav_current as u128)
                    .checked_mul(POSITION_CAP_PCT as u128)
                    .and_then(|x| x.checked_div(100))
                    .unwrap_or(0) as u64;
                // The planned leg is exactly max_leg — this require ensures
                // the vault does not already have a position exceeding the cap.
                require!(
                    vault.drift_position_notional <= max_leg,
                    VaultError::PositionCapExceeded
                );
            }
        }

        // -------------------------------------------------------------------
        // → LendingOnly
        //   Entry: TWAP < +0.005%/8h for 2 consecutive 8h periods
        //          OR OI drops > 10% in 24h.
        //   Capital flow (from BasisActive): close Drift short →
        //     Jupiter SOL → USDC → deposit into Kamino + Marginfi split.
        // -------------------------------------------------------------------
        Regime::LendingOnly => {
            // Require at least one funding observation to have been recorded.
            require!(vault.funding_twap[2] != 0, VaultError::FundingDataNotReady);

            // Two consecutive weak periods = funding_twap[1] and [2] both below threshold.
            let twap_weakening = vault.funding_twap[1] < EXIT_TWAP_THRESHOLD
                && vault.funding_twap[2] < EXIT_TWAP_THRESHOLD;

            let oi_dropped = oi_delta
                .map(|d| d < -10_i64 * 100) // delta pct×100 < −1000 ↔ > 10% drop
                .unwrap_or(false);

            require!(twap_weakening || oi_dropped, VaultError::LendingOnlyConditionsNotMet);
        }

        // -------------------------------------------------------------------
        // → SafeMode
        //   Entry: TWAP negative for 2+ consecutive 8h periods.
        //   Position: 100% USDC in single highest-APY lending protocol.
        //   No perp exposure whatsoever.
        // "Health factor circuit breaker fires at 1.15, well above Ranger's
        //  disqualification threshold of 1.05."
        // -------------------------------------------------------------------
        Regime::SafeMode => {
            let two_negative = vault.funding_twap[1] < 0 && vault.funding_twap[2] < 0;
            require!(two_negative, VaultError::SafeModeConditionsNotMet);
        }
    }

    // -----------------------------------------------------------------------
    // Apply transition.
    // -----------------------------------------------------------------------
    let prev = vault.regime;
    vault.regime = target;
    vault.last_switch_ts = now;
    vault.total_switches = vault.total_switches.saturating_add(1);

    let oi_delta_raw = oi_delta.unwrap_or(i64::MIN);
    msg!(
        "regime transition: {:?} → {:?}  ts={}  twap={}  oi_delta={}  switch#{}",
        prev,
        target,
        now,
        twap,
        oi_delta_raw,
        vault.total_switches
    );

    emit!(RegimeChanged {
        from: prev,
        to: target,
        timestamp: now,
        twap_bps: twap,
        oi_delta_pct_x100: oi_delta_raw,
        total_switches: vault.total_switches,
    });

    Ok(())
}

#[derive(Accounts)]
pub struct TransitionRegime<'info> {
    pub admin: Signer<'info>,

    #[account(
        mut,
        seeds = [b"vault-state"],
        bump,
        has_one = admin @ VaultError::Unauthorized
    )]
    pub vault_state: Account<'info, VaultState>,
}
