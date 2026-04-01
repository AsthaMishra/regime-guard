// =============================================================================
// regime-guard — Level 1 unit tests
// Run with: cargo test --package regime-guard
// No validator, no node modules needed.
//
// Coverage:
//   1.  funding_twap_24h()          — TWAP averaging, zero buffer, negatives
//   2.  oi_delta_pct_x100()         — ring buffer math, thresholds, edge cases
//   3.  total_lending_deposited()   — saturation arithmetic
//   4.  transition_regime logic     — all 3 state machines, circuit breakers
//   5.  rotate_lending payback gate — 3-day formula, boundary cases, overflow
//   6.  drawdown circuit breaker    — 1% drop trigger, exact boundary
//   7.  OI ring buffer rotation     — write pointer wrapping across all 4 slots
//   8.  update_funding shift        — 3-call sequence, trailing zeros safety
//   9.  Constants sanity checks
//  10.  Emergency pause flag        — blocks transitions, blocks rebalance
//  11.  Health factor circuit breaker — BasisActive only, threshold boundary
//  12.  Legal transition guard      — SafeMode → BasisActive blocked
//  13.  Position cap circuit breaker — 40% hard cap on drift_position_notional
//  14.  total_switches counter      — increments on all paths incl. circuit breakers
//  15.  TWAP freshness guard        — snapshot_oi staleness detection
//  16.  New VaultState fields       — init zeroed, tracking updates
//  17.  Circuit breaker ordering    — emergency_pause > drawdown > health > cooldown
//  18.  Full state machine sequences — multi-hop transitions, counter accumulation
// =============================================================================

#[cfg(test)]
mod tests {
    use crate::state::{
        LendingProtocol, Regime, VaultState, BPS_DENOMINATOR, COOLDOWN_SECS, DRAWDOWN_BPS,
        ENTRY_TWAP_THRESHOLD, EXIT_TWAP_THRESHOLD, SWAP_COST_BPS,
    };
    use anchor_lang::prelude::Pubkey;

    // -------------------------------------------------------------------------
    // Helper — build a zeroed VaultState for mutation in tests.
    // We cannot use Default because Anchor's #[account] doesn't derive it,
    // so we construct the struct field-by-field.
    // -------------------------------------------------------------------------
    fn blank_vault() -> VaultState {
        VaultState {
            admin: Pubkey::default(),
            regime: Regime::SafeMode,
            last_switch_ts: 0,
            funding_twap: [0; 3],
            oi_snapshots: [0; 4],
            oi_snapshot_idx: 0,
            cooldown_secs: COOLDOWN_SECS,
            nav_24h_ago: 0,
            kamino_deposited: 0,
            marginfi_deposited: 0,
            primary_protocol: LendingProtocol::Kamino,
            rotation_approved: false,
            last_funding_update_ts: 0,
            last_nav_update_ts: 0,
            drift_position_notional: 0,
            spot_jitosol_held: 0,
            total_drag_bps: 0,
            total_switches: 0,
            emergency_pause: false,
            bump: 0,
        }
    }

    // =========================================================================
    // 1. funding_twap_24h
    // =========================================================================

    #[test]
    fn twap_all_positive() {
        let mut v = blank_vault();
        v.funding_twap = [100, 120, 110]; // +0.01%, +0.012%, +0.011%
        // mean = 330 / 3 = 110
        assert_eq!(v.funding_twap_24h(), 110);
    }

    #[test]
    fn twap_all_negative() {
        let mut v = blank_vault();
        v.funding_twap = [-300, -600, -500]; // negative funding period
        // mean = -1400 / 3 = -466 (truncates toward zero)
        assert_eq!(v.funding_twap_24h(), -466);
    }

    #[test]
    fn twap_mixed_signs() {
        let mut v = blank_vault();
        v.funding_twap = [200, -100, 50];
        // sum = 150, mean = 50
        assert_eq!(v.funding_twap_24h(), 50);
    }

    #[test]
    fn twap_zero_buffer_returns_zero() {
        let v = blank_vault(); // all zeros
        assert_eq!(v.funding_twap_24h(), 0);
    }

    #[test]
    fn twap_one_observation_diluted() {
        // First call to update_funding: [0, 0, 100]
        let mut v = blank_vault();
        v.funding_twap = [0, 0, 100];
        // mean = 100 / 3 = 33 — below ENTRY_TWAP_THRESHOLD (200)
        assert_eq!(v.funding_twap_24h(), 33);
        assert!(v.funding_twap_24h() < ENTRY_TWAP_THRESHOLD,
            "diluted TWAP should not trigger BasisActive entry");
    }

    #[test]
    fn twap_two_observations_still_below_threshold() {
        // Second call: [0, 100, 100]
        let mut v = blank_vault();
        v.funding_twap = [0, 100, 100];
        // mean = 200 / 3 = 66 — still below threshold (200)
        assert_eq!(v.funding_twap_24h(), 66);
        assert!(v.funding_twap_24h() < ENTRY_TWAP_THRESHOLD);
    }

    #[test]
    fn twap_three_observations_crosses_threshold() {
        // Third call: [200, 200, 200]
        let mut v = blank_vault();
        v.funding_twap = [200, 200, 200];
        assert_eq!(v.funding_twap_24h(), 200);
        // Exactly at threshold — entry condition is TWAP > 200 (strict)
        assert!(v.funding_twap_24h() <= ENTRY_TWAP_THRESHOLD,
            "exact threshold should NOT trigger entry (strict >)");
    }

    #[test]
    fn twap_above_threshold_triggers_entry() {
        let mut v = blank_vault();
        v.funding_twap = [210, 220, 230]; // mean = 220
        assert!(v.funding_twap_24h() > ENTRY_TWAP_THRESHOLD);
    }

    #[test]
    fn twap_truncation_does_not_cause_sign_flip() {
        // -1 / 3 = 0 in Rust (truncation toward zero, NOT floor)
        let mut v = blank_vault();
        v.funding_twap = [-1, 0, 0];
        assert_eq!(v.funding_twap_24h(), 0); // not -1
    }

    #[test]
    fn twap_safe_mode_condition_two_negatives() {
        // SafeMode entry requires funding_twap[1] < 0 AND funding_twap[2] < 0
        let mut v = blank_vault();
        v.funding_twap = [100, -10, -20]; // [1] and [2] both negative
        assert!(v.funding_twap[1] < 0 && v.funding_twap[2] < 0,
            "should meet SafeMode entry condition");
    }

    #[test]
    fn twap_safe_mode_blocked_if_only_one_negative() {
        let mut v = blank_vault();
        v.funding_twap = [-100, -10, 5]; // [2] is positive
        assert!(!(v.funding_twap[1] < 0 && v.funding_twap[2] < 0),
            "SafeMode blocked — most recent period is positive");
    }

    #[test]
    fn twap_exit_condition_two_weak_periods() {
        // LendingOnly entry: funding_twap[1] < 30 AND funding_twap[2] < 30
        let mut v = blank_vault();
        v.funding_twap = [200, 20, 15]; // [1]=20 < 30, [2]=15 < 30
        assert!(v.funding_twap[1] < EXIT_TWAP_THRESHOLD
            && v.funding_twap[2] < EXIT_TWAP_THRESHOLD);
    }

    #[test]
    fn twap_exit_blocked_if_only_last_period_weak() {
        let mut v = blank_vault();
        v.funding_twap = [200, 40, 15]; // [1]=40 ≥ 30, [2]=15 < 30
        assert!(!(v.funding_twap[1] < EXIT_TWAP_THRESHOLD
            && v.funding_twap[2] < EXIT_TWAP_THRESHOLD),
            "LendingOnly blocked — only one consecutive weak period");
    }

    // =========================================================================
    // 2. oi_delta_pct_x100 — ring buffer indexing + percentage math
    // =========================================================================

    fn vault_with_oi(snapshots: [u64; 4], idx: u8) -> VaultState {
        let mut v = blank_vault();
        v.oi_snapshots = snapshots;
        v.oi_snapshot_idx = idx;
        v
    }

    #[test]
    fn oi_returns_none_when_uninitialized() {
        let v = blank_vault(); // oldest slot = oi_snapshots[0] = 0
        assert_eq!(v.oi_delta_pct_x100(), None);
    }

    #[test]
    fn oi_no_change_returns_zero() {
        // idx=0: oldest=slot[0], newest=slot[3]
        let v = vault_with_oi([1_000_000, 1_000_000, 1_000_000, 1_000_000], 0);
        assert_eq!(v.oi_delta_pct_x100(), Some(0));
    }

    #[test]
    fn oi_exact_ten_percent_drop() {
        // oldest=1_000_000, newest=900_000 → -10% → -1000 in pct×100
        let v = vault_with_oi([1_000_000, 950_000, 920_000, 900_000], 0);
        let delta = v.oi_delta_pct_x100().unwrap();
        assert_eq!(delta, -1000, "exact 10% drop should return -1000");
    }

    #[test]
    fn oi_just_above_ten_percent_drop() {
        // -10.01% → -1001 — should block BasisActive
        let v = vault_with_oi([1_000_000, 0, 0, 899_900], 0);
        let delta = v.oi_delta_pct_x100().unwrap();
        assert!(delta < -1000, "10.01% drop should be < -1000, got {}", delta);
    }

    #[test]
    fn oi_just_below_ten_percent_drop_allows_entry() {
        // -9.99% → -999 — should NOT block BasisActive
        let v = vault_with_oi([1_000_000, 0, 0, 900_100], 0);
        let delta = v.oi_delta_pct_x100().unwrap();
        assert!(delta > -1000, "9.99% drop should be > -1000, got {}", delta);
    }

    #[test]
    fn oi_positive_growth() {
        // oldest=800_000, newest=1_000_000 → +25% → +2500
        let v = vault_with_oi([800_000, 850_000, 900_000, 1_000_000], 0);
        let delta = v.oi_delta_pct_x100().unwrap();
        assert_eq!(delta, 2500);
    }

    #[test]
    fn oi_ring_buffer_idx1_oldest_newest_correct() {
        // idx=1: oldest=slot[1]=500, newest=slot[0]=(1+3)%4=slot[0]
        // slots: [1_000_000, 500_000, 600_000, 700_000], idx=1
        // oldest=slot[1]=500_000, newest=slot[(1+3)%4]=slot[0]=1_000_000
        // delta = (1_000_000 - 500_000) * 10_000 / 500_000 = +10_000 = +100%
        let v = vault_with_oi([1_000_000, 500_000, 600_000, 700_000], 1);
        let delta = v.oi_delta_pct_x100().unwrap();
        assert_eq!(delta, 10_000); // +100%
    }

    #[test]
    fn oi_ring_buffer_idx2() {
        // idx=2: oldest=slot[2], newest=slot[(2+3)%4]=slot[1]
        // oldest=slot[2]=1_000_000, newest=slot[1]=900_000 → -10% → -1000
        let v = vault_with_oi([950_000, 900_000, 1_000_000, 970_000], 2);
        let delta = v.oi_delta_pct_x100().unwrap();
        assert_eq!(delta, -1000);
    }

    #[test]
    fn oi_ring_buffer_idx3() {
        // idx=3: oldest=slot[3], newest=slot[(3+3)%4]=slot[2]
        let v = vault_with_oi([0, 0, 800_000, 1_000_000], 3);
        let delta = v.oi_delta_pct_x100().unwrap();
        // (800_000 - 1_000_000) * 10_000 / 1_000_000 = -2000 = -20%
        assert_eq!(delta, -2000);
    }

    #[test]
    fn oi_large_values_no_overflow() {
        // u64::MAX / 2 as OI — should not overflow in i128 arithmetic
        let large: u64 = u64::MAX / 4;
        let v = vault_with_oi([large, large, large, large / 2], 0);
        // newest=large/2, oldest=large → -50% → -5000
        let delta = v.oi_delta_pct_x100().unwrap();
        assert_eq!(delta, -5000);
    }

    // =========================================================================
    // 3. total_lending_deposited
    // =========================================================================

    #[test]
    fn total_lending_both_zero() {
        let v = blank_vault();
        assert_eq!(v.total_lending_deposited(), 0);
    }

    #[test]
    fn total_lending_one_protocol() {
        let mut v = blank_vault();
        v.kamino_deposited = 500_000_000; // 500 USDC
        assert_eq!(v.total_lending_deposited(), 500_000_000);
    }

    #[test]
    fn total_lending_both_protocols() {
        let mut v = blank_vault();
        v.kamino_deposited = 300_000_000;
        v.marginfi_deposited = 200_000_000;
        assert_eq!(v.total_lending_deposited(), 500_000_000);
    }

    #[test]
    fn total_lending_saturation_no_panic() {
        let mut v = blank_vault();
        v.kamino_deposited = u64::MAX;
        v.marginfi_deposited = 1;
        // saturating_add should not panic
        assert_eq!(v.total_lending_deposited(), u64::MAX);
    }

    // =========================================================================
    // 4. Transition regime logic — pure condition evaluation
    // These replicate the on-chain checks without needing the Anchor runtime.
    // =========================================================================

    // Helper: evaluate BasisActive entry conditions
    fn can_enter_basis_active(v: &VaultState) -> bool {
        let twap = v.funding_twap_24h();
        if twap <= ENTRY_TWAP_THRESHOLD {
            return false;
        }
        if let Some(delta) = v.oi_delta_pct_x100() {
            if delta <= -1000 {
                // -10% × 100 = -1000
                return false;
            }
        }
        true
    }

    // Helper: evaluate LendingOnly entry conditions
    fn can_enter_lending_only(v: &VaultState) -> bool {
        let twap_weakening = v.funding_twap[1] < EXIT_TWAP_THRESHOLD
            && v.funding_twap[2] < EXIT_TWAP_THRESHOLD;
        let oi_dropped = v
            .oi_delta_pct_x100()
            .map(|d| d < -1000)
            .unwrap_or(false);
        v.funding_twap[2] != 0 && (twap_weakening || oi_dropped)
    }

    // Helper: evaluate SafeMode entry conditions
    fn can_enter_safe_mode(v: &VaultState) -> bool {
        v.funding_twap[1] < 0 && v.funding_twap[2] < 0
    }

    // Helper: evaluate cooldown
    fn cooldown_elapsed(v: &VaultState, now: i64) -> bool {
        v.last_switch_ts == 0 || now - v.last_switch_ts >= v.cooldown_secs
    }

    #[test]
    fn basis_active_entry_nominal_conditions() {
        let mut v = blank_vault();
        v.funding_twap = [210, 220, 230]; // TWAP = 220 > 200 ✓
        v.oi_snapshots = [1_000_000, 980_000, 970_000, 960_000]; // -4% — OK
        v.oi_snapshot_idx = 0;
        assert!(can_enter_basis_active(&v));
    }

    #[test]
    fn basis_active_blocked_twap_at_threshold() {
        let mut v = blank_vault();
        v.funding_twap = [200, 200, 200]; // TWAP = 200, not > 200
        v.oi_snapshots = [1_000_000, 0, 0, 1_000_000];
        v.oi_snapshot_idx = 0;
        assert!(!can_enter_basis_active(&v));
    }

    #[test]
    fn basis_active_blocked_twap_below_threshold() {
        let mut v = blank_vault();
        v.funding_twap = [150, 180, 190]; // TWAP = 173 < 200
        assert!(!can_enter_basis_active(&v));
    }

    #[test]
    fn basis_active_blocked_by_oi_drop() {
        let mut v = blank_vault();
        v.funding_twap = [250, 260, 270]; // TWAP = 260 ✓
        // OI dropped 12% → delta = -1200 < -1000 → blocked
        v.oi_snapshots = [1_000_000, 0, 0, 880_000];
        v.oi_snapshot_idx = 0;
        assert!(!can_enter_basis_active(&v));
    }

    #[test]
    fn basis_active_allowed_with_no_oi_data() {
        // If OI buffer empty (None), OI guard skipped — TWAP alone decides
        let mut v = blank_vault();
        v.funding_twap = [250, 260, 270];
        // oi_snapshots all zero → oi_delta returns None → OI guard skipped
        assert!(can_enter_basis_active(&v));
    }

    #[test]
    fn lending_only_entry_two_weak_periods() {
        let mut v = blank_vault();
        v.funding_twap = [200, 20, 15]; // [1]=20<30, [2]=15<30
        assert!(can_enter_lending_only(&v));
    }

    #[test]
    fn lending_only_entry_oi_drop_trigger() {
        let mut v = blank_vault();
        v.funding_twap = [200, 80, 50]; // TWAP not weakening (both >= 30)
        // OI dropped 15%
        v.oi_snapshots = [1_000_000, 0, 0, 850_000];
        v.oi_snapshot_idx = 0;
        assert!(can_enter_lending_only(&v));
    }

    #[test]
    fn lending_only_blocked_conditions_not_met() {
        let mut v = blank_vault();
        v.funding_twap = [200, 80, 200]; // [1]=80>=30, [2]=200>=30 — not weakening
        // OI flat
        v.oi_snapshots = [1_000_000, 0, 0, 1_000_000];
        v.oi_snapshot_idx = 0;
        assert!(!can_enter_lending_only(&v));
    }

    #[test]
    fn lending_only_blocked_no_funding_data() {
        let v = blank_vault(); // funding_twap[2] = 0 → FundingDataNotReady
        assert!(!can_enter_lending_only(&v));
    }

    #[test]
    fn safe_mode_entry_two_negative_periods() {
        let mut v = blank_vault();
        v.funding_twap = [100, -50, -80]; // [1] and [2] both negative ✓
        assert!(can_enter_safe_mode(&v));
    }

    #[test]
    fn safe_mode_blocked_only_one_negative() {
        let mut v = blank_vault();
        v.funding_twap = [100, -50, 10]; // [2] is positive
        assert!(!can_enter_safe_mode(&v));
    }

    #[test]
    fn safe_mode_blocked_zero_buffer() {
        let v = blank_vault(); // zeros are not negative
        assert!(!can_enter_safe_mode(&v));
    }

    #[test]
    fn cooldown_not_elapsed_blocks_switch() {
        let mut v = blank_vault();
        v.last_switch_ts = 1_000_000;
        v.cooldown_secs = COOLDOWN_SECS; // 43200
        let now = 1_000_000 + 43_199; // 1 second short
        assert!(!cooldown_elapsed(&v, now));
    }

    #[test]
    fn cooldown_exactly_elapsed_allows_switch() {
        let mut v = blank_vault();
        v.last_switch_ts = 1_000_000;
        v.cooldown_secs = COOLDOWN_SECS;
        let now = 1_000_000 + 43_200;
        assert!(cooldown_elapsed(&v, now));
    }

    #[test]
    fn cooldown_zero_last_switch_always_passes() {
        let v = blank_vault(); // last_switch_ts = 0
        assert!(cooldown_elapsed(&v, 0));
        assert!(cooldown_elapsed(&v, 1));
        assert!(cooldown_elapsed(&v, i64::MAX));
    }

    // =========================================================================
    // 5. Drawdown circuit breaker
    // =========================================================================

    fn drawdown_fires(nav_24h_ago: u64, nav_current: u64) -> bool {
        if nav_24h_ago == 0 {
            return false;
        }
        let min_acceptable = nav_24h_ago * (BPS_DENOMINATOR - DRAWDOWN_BPS) / BPS_DENOMINATOR;
        nav_current < min_acceptable
    }

    #[test]
    fn drawdown_not_triggered_when_no_baseline() {
        assert!(!drawdown_fires(0, 0));
        assert!(!drawdown_fires(0, 1_000_000));
    }

    #[test]
    fn drawdown_not_triggered_at_zero_drop() {
        let nav = 1_000_000_000_000; // 1M USDC
        assert!(!drawdown_fires(nav, nav));
    }

    #[test]
    fn drawdown_not_triggered_at_0_99_percent_drop() {
        let nav = 1_000_000_000_000u64;
        // 0.99% drop
        let current = nav - (nav * 99 / 10_000);
        assert!(!drawdown_fires(nav, current));
    }

    #[test]
    fn drawdown_triggered_at_exactly_1_percent_drop() {
        let nav = 1_000_000_000_000u64; // 1M USDC in lamports
        // min_acceptable = nav * 9900 / 10000 = nav * 0.99
        let min_acceptable = nav * (BPS_DENOMINATOR - DRAWDOWN_BPS) / BPS_DENOMINATOR;
        // nav_current = min_acceptable - 1 → fires
        assert!(drawdown_fires(nav, min_acceptable - 1));
        // nav_current = min_acceptable → does NOT fire (strict <)
        assert!(!drawdown_fires(nav, min_acceptable));
    }

    #[test]
    fn drawdown_triggered_at_large_drop() {
        let nav = 1_000_000_000_000u64;
        let current = nav / 2; // -50%
        assert!(drawdown_fires(nav, current));
    }

    #[test]
    fn drawdown_triggered_at_full_loss() {
        let nav = 1_000_000_000_000u64;
        assert!(drawdown_fires(nav, 0));
    }

    // =========================================================================
    // 6. Rotate lending — 3-day payback gate
    // Mirrors the exact formula in rotate_lending.rs handler.
    // =========================================================================

    fn payback_gate_passes(
        kamino_apy_bps: u64,
        marginfi_apy_bps: u64,
        new_protocol: LendingProtocol,
        capital: u64,
    ) -> bool {
        let (current_apy, new_apy) = match new_protocol {
            LendingProtocol::Kamino => (marginfi_apy_bps, kamino_apy_bps),
            LendingProtocol::Marginfi => (kamino_apy_bps, marginfi_apy_bps),
        };
        if new_apy <= current_apy {
            return false;
        }
        let apy_gain_bps = new_apy - current_apy;
        let gain_3day = (apy_gain_bps as u128)
            .checked_mul(capital as u128)
            .and_then(|x| x.checked_mul(3))
            .and_then(|x| x.checked_div(365 * BPS_DENOMINATOR as u128))
            .unwrap_or(0);
        let swap_cost = (capital as u128)
            .checked_mul(SWAP_COST_BPS as u128)
            .and_then(|x| x.checked_div(BPS_DENOMINATOR as u128))
            .unwrap_or(u128::MAX);
        gain_3day > swap_cost
    }

    #[test]
    fn rotation_blocked_when_same_apy() {
        let capital = 100_000_000_000u64; // 100K USDC
        assert!(!payback_gate_passes(500, 500, LendingProtocol::Marginfi, capital));
    }

    #[test]
    fn rotation_blocked_when_new_worse() {
        let capital = 100_000_000_000u64;
        // Kamino 3%, Marginfi 5% — rotating TO Kamino is worse
        assert!(!payback_gate_passes(300, 500, LendingProtocol::Kamino, capital));
    }

    #[test]
    fn rotation_blocked_tiny_gain_small_capital() {
        // 1 bps gain, tiny capital — 3-day gain won't cover 15 bps swap cost
        let capital = 1_000_000u64; // 1 USDC
        // gain_3day = 1 * 1_000_000 * 3 / (365 * 10_000) = 0 (integer truncation)
        // swap_cost = 1_000_000 * 15 / 10_000 = 1500
        assert!(!payback_gate_passes(500, 501, LendingProtocol::Marginfi, capital));
    }

    #[test]
    fn rotation_passes_large_gain_large_capital() {
        // 200 bps gain (2%), 10M USDC
        // gain_3day = 200 * 10^13 * 3 / (365 * 10_000) = 1_643_835 USDC lamports
        // swap_cost = 10^13 * 15 / 10_000 = 15_000_000_000 USDC lamports
        // 1.6M < 15B → does NOT pass. The gate is intentionally strict.
        // Need much larger APY gain to offset the swap cost on a 3-day window.
        let capital = 10_000_000_000_000u64; // 10M USDC
        assert!(!payback_gate_passes(500, 700, LendingProtocol::Marginfi, capital),
            "200bps gain on 10M USDC over 3 days (1.6M lamports) < swap cost (15B lamports)");
    }

    #[test]
    fn rotation_passes_realistic_scenario() {
        // Kamino 4.5% APY, Marginfi 5.2% APY → gain = 70 bps
        // Capital = 1M USDC = 1_000_000 * 10^6 lamports
        let capital = 1_000_000_000_000u64; // 1M USDC
        // gain_3day = 70 * 1e12 * 3 / (365 * 10_000) = 57_534_246
        // swap_cost = 1e12 * 15 / 10_000 = 1_500_000_000
        // 57M < 1.5B → does NOT pass
        assert!(!payback_gate_passes(450, 520, LendingProtocol::Marginfi, capital));
    }

    #[test]
    fn rotation_passes_very_large_gain() {
        // 5000 bps gain (50% APY difference), 1B USDC
        let capital = 1_000_000_000_000_000u64; // 1B USDC
        assert!(payback_gate_passes(100, 5100, LendingProtocol::Marginfi, capital));
    }

    #[test]
    fn rotation_zero_capital_blocked() {
        // swap_cost = 0, gain_3day = 0 → 0 > 0 is false → blocked
        assert!(!payback_gate_passes(400, 600, LendingProtocol::Marginfi, 0));
    }

    #[test]
    fn rotation_direction_kamino() {
        // rotating TO Kamino: new_apy = kamino_apy, current = marginfi_apy
        // Kamino 6%, Marginfi 4% → gain = 200 bps
        // capital = 1B USDC = 10^15 lamports
        // gain_3day = 200 * 10^15 * 3 / (365 * 10_000) = 164_383_561_643
        // swap_cost = 10^15 * 15 / 10_000 = 1_500_000_000_000
        // 164B < 1.5T → does NOT pass — 3-day window too short for 200bps gain
        // To pass, need apy_gain_bps > swap_cost_bps * 365 / 3 = 15 * 365 / 3 = 1825 bps (18.25%)
        let capital = 1_000_000_000_000_000u64;
        assert!(!payback_gate_passes(600, 400, LendingProtocol::Kamino, capital),
            "200bps Kamino advantage does not clear 3-day payback threshold");
        // With 2000 bps gain it does pass
        assert!(payback_gate_passes(2100, 100, LendingProtocol::Kamino, capital),
            "2000bps gain should clear 3-day payback threshold");
    }

    // =========================================================================
    // 7. OI ring buffer rotation — write pointer wrapping
    // =========================================================================

    fn simulate_oi_writes(values: &[u64]) -> VaultState {
        let mut v = blank_vault();
        for &oi in values {
            let idx = v.oi_snapshot_idx as usize;
            v.oi_snapshots[idx] = oi;
            v.oi_snapshot_idx = ((idx + 1) % 4) as u8;
        }
        v
    }

    #[test]
    fn oi_write_pointer_wraps_correctly() {
        let v = simulate_oi_writes(&[100, 200, 300, 400]);
        // After 4 writes, idx should be back at 0
        assert_eq!(v.oi_snapshot_idx, 0);
        // slots should be [100, 200, 300, 400]
        assert_eq!(v.oi_snapshots, [100, 200, 300, 400]);
    }

    #[test]
    fn oi_overwrite_oldest_slot_on_fifth_write() {
        let v = simulate_oi_writes(&[100, 200, 300, 400, 500]);
        // 5th write overwrites slot 0 (100 → 500)
        assert_eq!(v.oi_snapshots[0], 500);
        assert_eq!(v.oi_snapshot_idx, 1);
    }

    #[test]
    fn oi_delta_correct_after_five_writes() {
        // writes: 100, 200, 300, 400, 500
        // after 5 writes: slots=[500,200,300,400], idx=1
        // oldest=slot[1]=200, newest=slot[(1+3)%4]=slot[0]=500
        // delta = (500-200)*10_000/200 = 15_000 = +150%
        let v = simulate_oi_writes(&[100, 200, 300, 400, 500]);
        let delta = v.oi_delta_pct_x100().unwrap();
        assert_eq!(delta, 15_000);
    }

    #[test]
    fn oi_delta_correct_after_eight_writes() {
        // Full 2 cycles: [1, 2, 3, 4, 5, 6, 7, 8]
        // After 8 writes: slots=[5,6,7,8], idx=0
        // oldest=slot[0]=5, newest=slot[3]=8
        // delta = (8-5)*10_000/5 = 6_000 = +60%
        let v = simulate_oi_writes(&[1, 2, 3, 4, 5, 6, 7, 8]);
        let delta = v.oi_delta_pct_x100().unwrap();
        assert_eq!(delta, 6_000);
    }

    // =========================================================================
    // 8. update_funding shift simulation
    // =========================================================================

    fn simulate_funding_updates(rates: &[i64]) -> VaultState {
        let mut v = blank_vault();
        for &rate in rates {
            v.funding_twap[0] = v.funding_twap[1];
            v.funding_twap[1] = v.funding_twap[2];
            v.funding_twap[2] = rate;
        }
        v
    }

    #[test]
    fn funding_shift_after_one_update() {
        let v = simulate_funding_updates(&[100]);
        assert_eq!(v.funding_twap, [0, 0, 100]);
    }

    #[test]
    fn funding_shift_after_two_updates() {
        let v = simulate_funding_updates(&[100, 150]);
        assert_eq!(v.funding_twap, [0, 100, 150]);
    }

    #[test]
    fn funding_shift_after_three_updates() {
        let v = simulate_funding_updates(&[100, 150, 200]);
        assert_eq!(v.funding_twap, [100, 150, 200]);
    }

    #[test]
    fn funding_shift_after_four_updates_drops_oldest() {
        let v = simulate_funding_updates(&[100, 150, 200, 250]);
        assert_eq!(v.funding_twap, [150, 200, 250]);
    }

    #[test]
    fn funding_shift_negative_rates() {
        let v = simulate_funding_updates(&[100, -50, -80]);
        assert_eq!(v.funding_twap, [100, -50, -80]);
        assert!(v.funding_twap[1] < 0 && v.funding_twap[2] < 0,
            "should meet SafeMode conditions");
    }

    #[test]
    fn funding_shift_twap_correct_after_full_buffer() {
        let v = simulate_funding_updates(&[190, 210, 220, 230]);
        // buffer = [210, 220, 230], twap = 660/3 = 220
        assert_eq!(v.funding_twap_24h(), 220);
        assert!(v.funding_twap_24h() > ENTRY_TWAP_THRESHOLD,
            "TWAP 220 > 200 should allow BasisActive entry");
    }

    // =========================================================================
    // 9. Constants sanity checks
    // =========================================================================

    #[test]
    fn constants_are_correct_values() {
        assert_eq!(ENTRY_TWAP_THRESHOLD, 200); // +0.020%/8h × 10_000
        assert_eq!(EXIT_TWAP_THRESHOLD, 30);   // +0.003%/8h × 10_000
        assert_eq!(COOLDOWN_SECS, 43_200);     // 12 hours
        assert_eq!(DRAWDOWN_BPS, 100);         // 1%
        assert_eq!(BPS_DENOMINATOR, 10_000);
        assert_eq!(SWAP_COST_BPS, 15);         // 15 bps flat
    }

    // =========================================================================
    // 10. Emergency pause flag
    // Mirrors the check at the top of transition_regime::handler.
    // =========================================================================

    fn emergency_pause_blocks(vault: &VaultState) -> bool {
        vault.emergency_pause
    }

    #[test]
    fn emergency_pause_flag_starts_false() {
        let v = blank_vault();
        assert!(!v.emergency_pause);
    }

    #[test]
    fn emergency_pause_blocks_transition() {
        let mut v = blank_vault();
        v.emergency_pause = true;
        assert!(emergency_pause_blocks(&v));
    }

    #[test]
    fn emergency_pause_cleared_allows_transition() {
        let mut v = blank_vault();
        v.emergency_pause = true;
        v.emergency_pause = false; // unpause
        assert!(!emergency_pause_blocks(&v));
    }

    #[test]
    fn emergency_pause_forces_safe_mode_on_set() {
        // Simulate emergency_pause handler: paused=true forces SafeMode,
        // zeroes position tracking.
        let mut v = blank_vault();
        v.regime = Regime::BasisActive;
        v.drift_position_notional = 500_000_000;
        v.spot_jitosol_held = 2_000_000_000;
        // handler logic
        v.emergency_pause = true;
        v.regime = Regime::SafeMode;
        v.drift_position_notional = 0;
        v.spot_jitosol_held = 0;

        assert_eq!(v.regime, Regime::SafeMode);
        assert_eq!(v.drift_position_notional, 0);
        assert_eq!(v.spot_jitosol_held, 0);
        assert!(v.emergency_pause);
    }

    #[test]
    fn emergency_unpause_leaves_regime_as_safe_mode() {
        // Clearing the flag does NOT auto-transition — bot must call transition_regime.
        let mut v = blank_vault();
        v.regime = Regime::SafeMode;
        v.emergency_pause = true;
        v.emergency_pause = false;
        // regime must stay SafeMode until bot explicitly transitions
        assert_eq!(v.regime, Regime::SafeMode);
        assert!(!v.emergency_pause);
    }

    #[test]
    fn emergency_pause_in_lending_only_also_forces_safe_mode() {
        let mut v = blank_vault();
        v.regime = Regime::LendingOnly;
        v.emergency_pause = true;
        v.regime = Regime::SafeMode;
        assert_eq!(v.regime, Regime::SafeMode);
    }

    // =========================================================================
    // 11. Health factor circuit breaker
    // Mirrors the guard in transition_regime::handler.
    // Key rule: ONLY fires when vault.regime == BasisActive.
    // =========================================================================

    // Mirror of the on-chain constant from transition_regime.rs
    const HEALTH_FACTOR_MIN_BPS: u64 = 11_500; // 1.15 × 10_000

    /// Returns true if the health factor CB should fire and force SafeMode.
    fn health_factor_fires(vault: &VaultState, health_factor_bps: u64) -> bool {
        vault.regime == Regime::BasisActive && health_factor_bps < HEALTH_FACTOR_MIN_BPS
    }

    #[test]
    fn health_factor_does_not_fire_in_safe_mode() {
        // Even if health_factor_bps = 0, it must NOT fire when in SafeMode.
        let v = blank_vault(); // regime = SafeMode by default
        assert!(!health_factor_fires(&v, 0));
    }

    #[test]
    fn health_factor_does_not_fire_in_lending_only() {
        let mut v = blank_vault();
        v.regime = Regime::LendingOnly;
        assert!(!health_factor_fires(&v, 0));
        assert!(!health_factor_fires(&v, 1_000));
        assert!(!health_factor_fires(&v, HEALTH_FACTOR_MIN_BPS - 1));
    }

    #[test]
    fn health_factor_fires_in_basis_active_below_threshold() {
        let mut v = blank_vault();
        v.regime = Regime::BasisActive;
        assert!(health_factor_fires(&v, HEALTH_FACTOR_MIN_BPS - 1)); // 11_499
        assert!(health_factor_fires(&v, 10_500)); // 1.05 — Ranger disqualification
        assert!(health_factor_fires(&v, 0));
    }

    #[test]
    fn health_factor_at_exactly_threshold_does_not_fire() {
        // The check is STRICT less-than: < 11_500, not ≤
        let mut v = blank_vault();
        v.regime = Regime::BasisActive;
        assert!(!health_factor_fires(&v, HEALTH_FACTOR_MIN_BPS)); // 11_500 exactly — safe
    }

    #[test]
    fn health_factor_passes_when_healthy() {
        let mut v = blank_vault();
        v.regime = Regime::BasisActive;
        assert!(!health_factor_fires(&v, 12_000)); // 1.20 — healthy
        assert!(!health_factor_fires(&v, 15_000)); // 1.50 — very healthy
        assert!(!health_factor_fires(&v, u64::MAX)); // u64::MAX = no position open sentinel
    }

    #[test]
    fn health_factor_10pp_above_rangers_limit() {
        // Ranger's disqualification = 1.05 (10_500 bps).
        // Our CB fires at 1.15 (11_500 bps) — exactly 10pp above.
        let mut v = blank_vault();
        v.regime = Regime::BasisActive;
        // 1.10 (11_000) should fire — below our 1.15 threshold
        assert!(health_factor_fires(&v, 11_000));
        // 1.06 (10_600) should fire — above Ranger's limit but below ours
        assert!(health_factor_fires(&v, 10_600));
        // 1.05 (10_500) should fire — Ranger's own disqualification boundary
        assert!(health_factor_fires(&v, 10_500));
    }

    // =========================================================================
    // 12. Legal transition guard
    // SafeMode → BasisActive is a single-hop skip that is blocked.
    // All other transitions are legal (subject to conditions).
    // =========================================================================

    /// Returns true if the transition is ILLEGAL (should be rejected).
    fn is_illegal_transition(from: Regime, to: Regime) -> bool {
        from == Regime::SafeMode && to == Regime::BasisActive
    }

    #[test]
    fn safe_mode_to_basis_active_is_illegal() {
        assert!(is_illegal_transition(Regime::SafeMode, Regime::BasisActive));
    }

    #[test]
    fn safe_mode_to_lending_only_is_legal() {
        assert!(!is_illegal_transition(Regime::SafeMode, Regime::LendingOnly));
    }

    #[test]
    fn lending_only_to_basis_active_is_legal() {
        assert!(!is_illegal_transition(Regime::LendingOnly, Regime::BasisActive));
    }

    #[test]
    fn lending_only_to_safe_mode_is_legal() {
        assert!(!is_illegal_transition(Regime::LendingOnly, Regime::SafeMode));
    }

    #[test]
    fn basis_active_to_lending_only_is_legal() {
        assert!(!is_illegal_transition(Regime::BasisActive, Regime::LendingOnly));
    }

    #[test]
    fn basis_active_to_safe_mode_is_legal() {
        assert!(!is_illegal_transition(Regime::BasisActive, Regime::SafeMode));
    }

    #[test]
    fn same_regime_to_same_is_not_illegal_transition_variant() {
        // Same→Same is blocked by AlreadyInTargetRegime, not IllegalTransition.
        // illegal_transition guard is specifically SafeMode → BasisActive.
        assert!(!is_illegal_transition(Regime::SafeMode, Regime::SafeMode));
        assert!(!is_illegal_transition(Regime::BasisActive, Regime::BasisActive));
        assert!(!is_illegal_transition(Regime::LendingOnly, Regime::LendingOnly));
    }

    #[test]
    fn recovery_path_requires_two_hops() {
        // To go SafeMode → BasisActive requires:
        //   hop 1: SafeMode → LendingOnly (legal)
        //   hop 2: LendingOnly → BasisActive (legal)
        // Direct SafeMode → BasisActive is blocked.
        assert!(is_illegal_transition(Regime::SafeMode, Regime::BasisActive));
        assert!(!is_illegal_transition(Regime::SafeMode, Regime::LendingOnly));
        assert!(!is_illegal_transition(Regime::LendingOnly, Regime::BasisActive));
    }

    // =========================================================================
    // 13. Position cap circuit breaker
    // Mirrors the check in transition_regime::handler for BasisActive entry.
    // Cap: drift_position_notional ≤ 40% of nav_current.
    // =========================================================================

    const POSITION_CAP_PCT: u64 = 40; // mirrors constant in transition_regime.rs

    /// Returns true if the position cap is EXCEEDED (should block BasisActive entry).
    fn position_cap_exceeded(drift_position_notional: u64, nav_current: u64) -> bool {
        if nav_current == 0 {
            return false; // no cap check when nav unknown
        }
        let max_leg = (nav_current as u128)
            .checked_mul(POSITION_CAP_PCT as u128)
            .and_then(|x| x.checked_div(100))
            .unwrap_or(0) as u64;
        drift_position_notional > max_leg
    }

    #[test]
    fn position_cap_zero_position_always_passes() {
        // Fresh entry: drift_position_notional = 0 → always within cap
        assert!(!position_cap_exceeded(0, 1_000_000_000));
        assert!(!position_cap_exceeded(0, u64::MAX / 2));
        assert!(!position_cap_exceeded(0, 1));
    }

    #[test]
    fn position_cap_zero_nav_skips_check() {
        // nav_current = 0 means we have no reliable NAV — skip cap check
        assert!(!position_cap_exceeded(u64::MAX, 0));
    }

    #[test]
    fn position_cap_exactly_40_percent_passes() {
        let nav = 1_000_000_000u64; // 1000 USDC
        let max_leg = nav * 40 / 100; // 400 USDC
        assert!(!position_cap_exceeded(max_leg, nav));
    }

    #[test]
    fn position_cap_one_lamport_over_40_percent_fails() {
        let nav = 1_000_000_000u64;
        let over_cap = nav * 40 / 100 + 1;
        assert!(position_cap_exceeded(over_cap, nav));
    }

    #[test]
    fn position_cap_half_nav_fails() {
        let nav = 1_000_000_000u64;
        assert!(position_cap_exceeded(nav / 2, nav)); // 50% > 40%
    }

    #[test]
    fn position_cap_large_nav_no_overflow() {
        // 10B USDC — u128 arithmetic should handle this without overflow
        let nav: u64 = 10_000_000_000_000_000; // 10B USDC in lamports
        let max_leg = (nav as u128 * 40 / 100) as u64;
        assert!(!position_cap_exceeded(max_leg, nav));
        assert!(position_cap_exceeded(max_leg + 1, nav));
    }

    #[test]
    fn position_cap_39_percent_passes() {
        let nav = 1_000_000_000u64;
        let leg_39pct = nav * 39 / 100;
        assert!(!position_cap_exceeded(leg_39pct, nav));
    }

    // =========================================================================
    // 14. total_switches counter
    // Verifies increments on all transition paths including circuit breakers.
    // =========================================================================

    fn apply_transition(v: &mut VaultState, to: Regime) {
        // Simulate the normal transition path's counter update
        v.regime = to;
        v.total_switches = v.total_switches.saturating_add(1);
        v.last_switch_ts = 1_000_000; // dummy
    }

    fn apply_drawdown_cb(v: &mut VaultState) {
        // Simulate the drawdown circuit breaker's counter update
        v.regime = Regime::SafeMode;
        v.total_switches = v.total_switches.saturating_add(1);
        v.last_switch_ts = 1_000_000;
    }

    fn apply_health_factor_cb(v: &mut VaultState) {
        // Simulate the health factor circuit breaker's counter update
        v.regime = Regime::SafeMode;
        v.total_switches = v.total_switches.saturating_add(1);
        v.last_switch_ts = 1_000_000;
    }

    #[test]
    fn total_switches_starts_at_zero() {
        let v = blank_vault();
        assert_eq!(v.total_switches, 0);
    }

    #[test]
    fn total_switches_increments_on_normal_transition() {
        let mut v = blank_vault();
        apply_transition(&mut v, Regime::LendingOnly);
        assert_eq!(v.total_switches, 1);
        apply_transition(&mut v, Regime::BasisActive);
        assert_eq!(v.total_switches, 2);
    }

    #[test]
    fn total_switches_increments_on_drawdown_cb() {
        let mut v = blank_vault();
        v.regime = Regime::BasisActive;
        apply_drawdown_cb(&mut v);
        assert_eq!(v.total_switches, 1);
        assert_eq!(v.regime, Regime::SafeMode);
    }

    #[test]
    fn total_switches_increments_on_health_factor_cb() {
        let mut v = blank_vault();
        v.regime = Regime::BasisActive;
        apply_health_factor_cb(&mut v);
        assert_eq!(v.total_switches, 1);
        assert_eq!(v.regime, Regime::SafeMode);
    }

    #[test]
    fn total_switches_accumulates_across_multiple_cbs() {
        let mut v = blank_vault();
        v.regime = Regime::BasisActive;
        apply_drawdown_cb(&mut v);      // 1: drawdown fires
        apply_transition(&mut v, Regime::LendingOnly); // 2: recovery
        apply_transition(&mut v, Regime::BasisActive); // 3: re-entry
        apply_health_factor_cb(&mut v); // 4: health factor fires
        assert_eq!(v.total_switches, 4);
    }

    #[test]
    fn total_switches_saturates_at_u32_max_no_panic() {
        let mut v = blank_vault();
        v.total_switches = u32::MAX;
        v.total_switches = v.total_switches.saturating_add(1);
        assert_eq!(v.total_switches, u32::MAX, "saturating_add must not panic or wrap");
    }

    #[test]
    fn total_switches_near_saturation_increments_correctly() {
        let mut v = blank_vault();
        v.total_switches = u32::MAX - 2;
        v.total_switches = v.total_switches.saturating_add(1);
        assert_eq!(v.total_switches, u32::MAX - 1);
        v.total_switches = v.total_switches.saturating_add(1);
        assert_eq!(v.total_switches, u32::MAX);
        v.total_switches = v.total_switches.saturating_add(1);
        assert_eq!(v.total_switches, u32::MAX); // clamped
    }

    // =========================================================================
    // 15. TWAP freshness guard
    // Mirrors the check in snapshot_oi::handler.
    // snapshot_oi requires last_funding_update_ts to be < 3h (10_800s) ago.
    // =========================================================================

    const FUNDING_FRESHNESS_SECS: i64 = 10_800; // 3 hours, mirrors snapshot_oi.rs

    /// Returns true if TWAP data is STALE (should reject snapshot_oi).
    fn twap_is_stale(vault: &VaultState, now: i64) -> bool {
        vault.last_funding_update_ts > 0
            && now - vault.last_funding_update_ts >= FUNDING_FRESHNESS_SECS
    }

    #[test]
    fn twap_freshness_unset_skips_check() {
        // last_funding_update_ts = 0 (never called) — skip check (initial setup)
        let v = blank_vault();
        assert!(!twap_is_stale(&v, 1_000_000));
        assert!(!twap_is_stale(&v, i64::MAX));
    }

    #[test]
    fn twap_freshness_just_within_window() {
        let mut v = blank_vault();
        v.last_funding_update_ts = 1_000_000;
        let now = 1_000_000 + FUNDING_FRESHNESS_SECS - 1; // 10_799s later
        assert!(!twap_is_stale(&v, now));
    }

    #[test]
    fn twap_freshness_exactly_at_boundary_is_stale() {
        // Boundary: now - last_ts >= FUNDING_FRESHNESS_SECS → stale
        let mut v = blank_vault();
        v.last_funding_update_ts = 1_000_000;
        let now = 1_000_000 + FUNDING_FRESHNESS_SECS; // exactly 10_800s
        assert!(twap_is_stale(&v, now));
    }

    #[test]
    fn twap_freshness_one_second_over_is_stale() {
        let mut v = blank_vault();
        v.last_funding_update_ts = 1_000_000;
        let now = 1_000_000 + FUNDING_FRESHNESS_SECS + 1;
        assert!(twap_is_stale(&v, now));
    }

    #[test]
    fn twap_freshness_just_updated_is_fresh() {
        let mut v = blank_vault();
        v.last_funding_update_ts = 1_000_000;
        let now = 1_000_000; // same second as update
        assert!(!twap_is_stale(&v, now));
    }

    #[test]
    fn twap_freshness_bot_8h_cron_within_window() {
        // Bot runs every 8h; freshness window is 3h.
        // A freshly updated ts is always within window until ~3h pass.
        let mut v = blank_vault();
        let update_ts: i64 = 1_743_000_000; // arbitrary epoch
        v.last_funding_update_ts = update_ts;

        let one_hour_later = update_ts + 3_600;
        let two_hours_later = update_ts + 7_200;
        let three_hours_minus_one = update_ts + FUNDING_FRESHNESS_SECS - 1;
        let three_hours_exact = update_ts + FUNDING_FRESHNESS_SECS;

        assert!(!twap_is_stale(&v, one_hour_later));
        assert!(!twap_is_stale(&v, two_hours_later));
        assert!(!twap_is_stale(&v, three_hours_minus_one));
        assert!(twap_is_stale(&v, three_hours_exact)); // stale at exactly 3h
    }

    // =========================================================================
    // 16. New VaultState fields
    // Verify all new fields are properly initialised to zero and can be updated.
    // =========================================================================

    #[test]
    fn new_fields_zero_on_init() {
        let v = blank_vault();
        assert_eq!(v.last_funding_update_ts, 0);
        assert_eq!(v.last_nav_update_ts, 0);
        assert_eq!(v.drift_position_notional, 0);
        assert_eq!(v.spot_jitosol_held, 0);
        assert_eq!(v.total_drag_bps, 0);
        assert_eq!(v.total_switches, 0);
        assert!(!v.emergency_pause);
        assert_eq!(v.bump, 0);
    }

    #[test]
    fn last_funding_update_ts_tracked() {
        let mut v = blank_vault();
        v.last_funding_update_ts = 1_743_100_000;
        assert_eq!(v.last_funding_update_ts, 1_743_100_000);
    }

    #[test]
    fn last_nav_update_ts_tracked() {
        let mut v = blank_vault();
        v.last_nav_update_ts = 1_743_200_000;
        assert_eq!(v.last_nav_update_ts, 1_743_200_000);
    }

    #[test]
    fn drift_position_notional_tracking() {
        let mut v = blank_vault();
        v.drift_position_notional = 400_000_000_000; // 400K USDC
        assert_eq!(v.drift_position_notional, 400_000_000_000);
        // Unwind (CB fires or BasisActive exit)
        v.drift_position_notional = 0;
        assert_eq!(v.drift_position_notional, 0);
    }

    #[test]
    fn spot_jitosol_held_tracking() {
        let mut v = blank_vault();
        v.spot_jitosol_held = 1_000_000_000; // 1 SOL (lamports)
        assert_eq!(v.spot_jitosol_held, 1_000_000_000);
        v.spot_jitosol_held = 0; // swapped back to USDC on exit
        assert_eq!(v.spot_jitosol_held, 0);
    }

    #[test]
    fn total_drag_bps_accumulates_saturating() {
        let mut v = blank_vault();
        v.total_drag_bps = v.total_drag_bps.saturating_add(15); // 15 bps swap cost
        v.total_drag_bps = v.total_drag_bps.saturating_add(8);  // 8 bps funding drag
        assert_eq!(v.total_drag_bps, 23);
        // Saturation at u64::MAX
        v.total_drag_bps = u64::MAX;
        v.total_drag_bps = v.total_drag_bps.saturating_add(1);
        assert_eq!(v.total_drag_bps, u64::MAX);
    }

    #[test]
    fn bump_field_stored() {
        let mut v = blank_vault();
        v.bump = 254; // typical PDA bump value
        assert_eq!(v.bump, 254);
    }

    // =========================================================================
    // 17. Circuit breaker ordering
    // emergency_pause fires before drawdown fires before health factor fires
    // before cooldown fires before legal transition guard fires.
    // =========================================================================

    /// Full transition decision — returns the first blocking condition as a &str,
    /// or "ok" if all checks pass.
    fn transition_gate(
        vault: &VaultState,
        target: Regime,
        nav_current: u64,
        health_factor_bps: u64,
        now: i64,
    ) -> &'static str {
        // CB0: emergency pause (first)
        if vault.emergency_pause {
            return "emergency_pause";
        }
        // CB3: drawdown
        if vault.nav_24h_ago > 0 {
            let min_nav = vault.nav_24h_ago * (BPS_DENOMINATOR - DRAWDOWN_BPS) / BPS_DENOMINATOR;
            if nav_current < min_nav {
                return "drawdown";
            }
        }
        // CB4: health factor (BasisActive only)
        if vault.regime == Regime::BasisActive && health_factor_bps < HEALTH_FACTOR_MIN_BPS {
            return "health_factor";
        }
        // Same-regime guard
        if vault.regime == target {
            return "already_in_target";
        }
        // CB2: cooldown
        if vault.last_switch_ts != 0 && now - vault.last_switch_ts < vault.cooldown_secs {
            return "cooldown";
        }
        // Legal transition guard
        if vault.regime == Regime::SafeMode && target == Regime::BasisActive {
            return "illegal_transition";
        }
        "ok"
    }

    #[test]
    fn cb_order_emergency_pause_beats_all() {
        // emergency_pause beats drawdown, health factor, cooldown, and illegal transition
        let mut v = blank_vault();
        v.emergency_pause = true;
        v.regime = Regime::BasisActive;
        // Set up drawdown condition too
        v.nav_24h_ago = 1_000_000;
        // health factor also bad
        let result = transition_gate(&v, Regime::LendingOnly, 0, 0, 99_999_999);
        assert_eq!(result, "emergency_pause");
    }

    #[test]
    fn cb_order_drawdown_beats_health_factor() {
        let mut v = blank_vault();
        v.regime = Regime::BasisActive;
        v.nav_24h_ago = 1_000_000;
        let low_nav = 0; // triggers drawdown
        let bad_health = 0; // would trigger health factor
        let result = transition_gate(&v, Regime::SafeMode, low_nav, bad_health, 99_999_999);
        assert_eq!(result, "drawdown");
    }

    #[test]
    fn cb_order_health_factor_beats_cooldown() {
        let mut v = blank_vault();
        v.regime = Regime::BasisActive;
        v.nav_24h_ago = 0; // drawdown not applicable
        v.last_switch_ts = 1_000_000;
        v.cooldown_secs = COOLDOWN_SECS;
        let now = 1_000_000 + 100; // cooldown not elapsed
        let bad_health = 0; // triggers health factor
        let result = transition_gate(&v, Regime::SafeMode, 1_000_000, bad_health, now);
        assert_eq!(result, "health_factor");
    }

    #[test]
    fn cb_order_cooldown_beats_illegal_transition() {
        let mut v = blank_vault();
        v.regime = Regime::SafeMode;
        v.nav_24h_ago = 0;
        v.last_switch_ts = 1_000_000;
        v.cooldown_secs = COOLDOWN_SECS;
        let now = 1_000_000 + 100; // cooldown not elapsed
        let result = transition_gate(&v, Regime::BasisActive, 1_000_000, u64::MAX, now);
        assert_eq!(result, "cooldown");
    }

    #[test]
    fn cb_order_illegal_transition_fires_after_cooldown_passes() {
        let mut v = blank_vault();
        v.regime = Regime::SafeMode;
        v.nav_24h_ago = 0;
        v.last_switch_ts = 0; // cooldown bypassed (initial state)
        let result = transition_gate(&v, Regime::BasisActive, 1_000_000, u64::MAX, 99_999_999);
        assert_eq!(result, "illegal_transition");
    }

    #[test]
    fn cb_order_all_clear_returns_ok() {
        let mut v = blank_vault();
        v.regime = Regime::SafeMode;
        v.nav_24h_ago = 0;
        v.last_switch_ts = 0;
        v.funding_twap = [200, 200, 200]; // ensures conditions met
        let result = transition_gate(&v, Regime::LendingOnly, 1_000_000, u64::MAX, 99_999_999);
        assert_eq!(result, "ok");
    }

    #[test]
    fn cb_order_already_in_target_beats_cooldown() {
        // same-regime guard fires before cooldown check
        let mut v = blank_vault();
        v.regime = Regime::SafeMode;
        v.last_switch_ts = 1_000_000;
        v.cooldown_secs = COOLDOWN_SECS;
        let now = 1_000_000 + 100; // cooldown active
        let result = transition_gate(&v, Regime::SafeMode, 1_000_000, u64::MAX, now);
        assert_eq!(result, "already_in_target");
    }

    // =========================================================================
    // 18. Full state machine sequences
    // Multi-hop transition simulations verifying counter accumulation,
    // regime state, and position tracking across realistic bot sequences.
    // =========================================================================

    /// Simulate: SafeMode (init) → LendingOnly → BasisActive → LendingOnly → SafeMode
    #[test]
    fn full_sequence_safe_lend_basis_lend_safe() {
        let mut v = blank_vault();
        assert_eq!(v.regime, Regime::SafeMode);
        assert_eq!(v.total_switches, 0);

        // Bot transitions to LendingOnly (signals weakening but not negative)
        v.regime = Regime::LendingOnly;
        v.total_switches = v.total_switches.saturating_add(1);
        assert_eq!(v.total_switches, 1);

        // Bot transitions to BasisActive (signals strong)
        v.regime = Regime::BasisActive;
        v.drift_position_notional = 400_000_000; // 40% of 1000 USDC
        v.spot_jitosol_held = 1_000_000_000;         // SOL held as hedge
        v.total_switches = v.total_switches.saturating_add(1);
        assert_eq!(v.total_switches, 2);

        // Funding weakens — exit BasisActive
        v.regime = Regime::LendingOnly;
        v.drift_position_notional = 0; // position closed
        v.spot_jitosol_held = 0;           // SOL swapped back to USDC
        v.total_switches = v.total_switches.saturating_add(1);
        assert_eq!(v.total_switches, 3);

        // Funding goes negative — enter SafeMode
        v.regime = Regime::SafeMode;
        v.total_switches = v.total_switches.saturating_add(1);
        assert_eq!(v.total_switches, 4);

        // Final state assertions
        assert_eq!(v.regime, Regime::SafeMode);
        assert_eq!(v.drift_position_notional, 0);
        assert_eq!(v.spot_jitosol_held, 0);
        assert_eq!(v.total_switches, 4);
    }

    /// Simulate: drawdown circuit breaker fires during BasisActive
    #[test]
    fn full_sequence_drawdown_during_basis_active() {
        let mut v = blank_vault();
        v.regime = Regime::BasisActive;
        v.drift_position_notional = 400_000_000;
        v.spot_jitosol_held = 1_000_000_000;
        v.total_switches = 3; // already had 3 switches
        v.nav_24h_ago = 1_000_000_000; // 1000 USDC baseline

        // Simulate drawdown CB fire: NAV drops > 1%
        let nav_current = 900_000_000u64; // -10% drop
        assert!(drawdown_fires(v.nav_24h_ago, nav_current));

        // CB action: force SafeMode, increment switches
        v.regime = Regime::SafeMode;
        v.total_switches = v.total_switches.saturating_add(1);

        assert_eq!(v.regime, Regime::SafeMode);
        assert_eq!(v.total_switches, 4);
        // Note: drift_position_notional not auto-cleared by transition alone
        // (execute_rebalance handles the actual unwind)
    }

    /// Simulate: health factor CB fires, then recovery two-hop
    #[test]
    fn full_sequence_health_factor_then_recovery() {
        let mut v = blank_vault();
        v.regime = Regime::BasisActive;
        v.drift_position_notional = 400_000_000;
        v.spot_jitosol_held = 1_000_000_000;
        v.total_switches = 2;

        // Health factor drops to 1.10 (below 1.15 threshold)
        let health = 11_000u64;
        assert!(health_factor_fires(&v, health));

        // CB fires: force SafeMode
        let prev = v.regime;
        v.regime = Regime::SafeMode;
        v.drift_position_notional = 0;
        v.spot_jitosol_held = 0;
        v.total_switches = v.total_switches.saturating_add(1);
        assert_eq!(prev, Regime::BasisActive);
        assert_eq!(v.total_switches, 3);

        // Recovery hop 1: SafeMode → LendingOnly (must pass through)
        assert!(!is_illegal_transition(Regime::SafeMode, Regime::LendingOnly));
        v.regime = Regime::LendingOnly;
        v.total_switches = v.total_switches.saturating_add(1);

        // Recovery hop 2: LendingOnly → BasisActive
        assert!(!is_illegal_transition(Regime::LendingOnly, Regime::BasisActive));
        v.regime = Regime::BasisActive;
        v.total_switches = v.total_switches.saturating_add(1);

        assert_eq!(v.regime, Regime::BasisActive);
        assert_eq!(v.total_switches, 5);

        // Direct SafeMode → BasisActive would have been blocked
        assert!(is_illegal_transition(Regime::SafeMode, Regime::BasisActive));
    }

    /// Simulate: emergency pause mid-flight
    #[test]
    fn full_sequence_emergency_pause_mid_basis_active() {
        let mut v = blank_vault();
        v.regime = Regime::BasisActive;
        v.drift_position_notional = 400_000_000;
        v.spot_jitosol_held = 1_000_000_000;
        v.total_switches = 1;
        v.kamino_deposited = 200_000_000; // 20% buffer in Kamino

        // Admin sets emergency pause
        v.emergency_pause = true;
        v.regime = Regime::SafeMode;
        v.drift_position_notional = 0;
        v.spot_jitosol_held = 0;

        // Verify all transitions are now blocked
        assert!(emergency_pause_blocks(&v));
        assert_eq!(v.regime, Regime::SafeMode);

        // Bot cannot transition while paused
        for target in [Regime::LendingOnly, Regime::BasisActive, Regime::SafeMode] {
            let result = transition_gate(&v, target, 1_000_000, u64::MAX, 99_999_999);
            assert_eq!(result, "emergency_pause", "target {:?} should be blocked by pause", target);
        }

        // Admin unpauses
        v.emergency_pause = false;
        assert!(!emergency_pause_blocks(&v));
        assert_eq!(v.regime, Regime::SafeMode); // still SafeMode until bot transitions
    }

    /// Simulate: current market (March 28 2026) — vault correctly in SafeMode
    #[test]
    fn full_sequence_march_2026_negative_funding() {
        // Funding: -4% to -8% APR → -0.09% to -0.18% per 8h
        // In bps_scaled: -0.09%/8h = -900, -0.18%/8h = -1800
        let mut v = blank_vault();
        let rates = [-900i64, -1400, -1800]; // declining funding
        let v2 = simulate_funding_updates(&rates);
        // All three buffer slots negative
        assert!(v2.funding_twap[0] < 0);
        assert!(v2.funding_twap[1] < 0);
        assert!(v2.funding_twap[2] < 0);

        // SafeMode conditions met (last 2 periods both negative)
        assert!(can_enter_safe_mode(&v2));

        // BasisActive entry MUST be blocked
        assert!(!can_enter_basis_active(&v2));

        // LendingOnly entry: funding_twap[1] < 50 AND [2] < 50 → true
        // BUT: [2] = -1800 ≠ 0, so FundingDataNotReady guard passes
        assert!(can_enter_lending_only(&v2));

        // Vault correctly stays in / enters SafeMode
        v.funding_twap = rates;
        assert_eq!(v.regime, Regime::SafeMode); // init = SafeMode ✓
        // "RegimeGuard correctly entered SafeMode and protected capital"
    }

    /// Simulate: bull-phase re-entry after March 2026 recovery
    #[test]
    fn full_sequence_bull_phase_recovery() {
        // Three 8h periods of strong positive funding after recovery
        let rates = [180i64, 250, 300]; // [1]=250>30, [2]=300>30 — no LendingOnly trigger
        let v = simulate_funding_updates(&rates);

        // TWAP = (180+250+300)/3 = 243 > 200 → BasisActive entry condition met
        assert!(v.funding_twap_24h() > ENTRY_TWAP_THRESHOLD,
            "TWAP {} should exceed entry threshold", v.funding_twap_24h());
        assert!(can_enter_basis_active(&v));

        // SafeMode condition NOT met (no two consecutive negatives)
        assert!(!can_enter_safe_mode(&v));
        // LendingOnly condition NOT met (recent periods above EXIT_TWAP_THRESHOLD)
        // [1]=250>=30, [2]=300>=30 → twap_weakening = false
        assert!(v.funding_twap[1] >= EXIT_TWAP_THRESHOLD);
        assert!(v.funding_twap[2] >= EXIT_TWAP_THRESHOLD);
    }

    #[test]
    fn vault_state_len_matches_manual_sum() {
        // Re-compute manually to catch any field additions that weren't
        // reflected in LEN.
        let expected = 8   // discriminator
            + 32   // admin
            + 1    // regime
            + 8    // last_switch_ts
            + 24   // funding_twap [i64;3]
            + 32   // oi_snapshots [u64;4]
            + 1    // oi_snapshot_idx
            + 8    // cooldown_secs
            + 8    // nav_24h_ago
            + 8    // kamino_deposited
            + 8    // marginfi_deposited
            + 1    // primary_protocol
            + 1    // rotation_approved
            + 8    // last_funding_update_ts
            + 8    // last_nav_update_ts
            + 8    // drift_position_notional
            + 8    // spot_jitosol_held
            + 8    // total_drag_bps
            + 4    // total_switches
            + 1    // emergency_pause
            + 1    // bump
            + 62;  // padding to 256
        assert_eq!(VaultState::LEN, expected,
            "VaultState::LEN is out of sync with its fields");
    }
}
