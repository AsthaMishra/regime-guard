use anchor_lang::prelude::*;

#[error_code]
pub enum VaultError {
    // --- Cooldown / timing ---
    #[msg("Regime switch rejected: 12-hour cooldown has not elapsed")]
    CooldownNotElapsed,

    // --- BasisActive entry conditions ---
    #[msg("24h funding TWAP is below the +0.007%/8h entry threshold")]
    TwapBelowEntryThreshold,

    #[msg("Open interest dropped more than 10% in 24h — BasisActive entry blocked")]
    OiDropTooLarge,

    // --- LendingOnly entry conditions ---
    #[msg("LendingOnly conditions not met: TWAP not weakening and OI not dropping")]
    LendingOnlyConditionsNotMet,

    // --- SafeMode entry conditions ---
    #[msg("SafeMode conditions not met: TWAP not negative for 2 consecutive 8h periods")]
    SafeModeConditionsNotMet,

    // --- Data readiness ---
    #[msg("Funding buffer is not yet populated — call update_funding at least once first")]
    FundingDataNotReady,

    // --- Input validation ---
    #[msg("Amount must be greater than zero")]
    ZeroAmount,

    #[msg("Vault token account has insufficient balance for this operation")]
    InsufficientBalance,

    #[msg("Arithmetic overflow in payback gate calculation")]
    MathOverflow,

    // --- Lending rotation gate ---
    #[msg("Lending rotation blocked: APY gain does not cover swap cost within 3 days")]
    RotationNotProfitable,

    #[msg("Deposit during LendingOnly requires rotate_lending approval first")]
    RotationNotApproved,

    #[msg("Vault is already deposited into the requested lending protocol")]
    AlreadyInTargetProtocol,

    #[msg("rotate_lending is only valid when the vault is in LendingOnly regime")]
    WrongRegimeForRotation,

    // --- No-op guard ---
    #[msg("Vault is already in the requested regime — transition rejected to preserve cooldown")]
    AlreadyInTargetRegime,

    // --- Access control ---
    #[msg("Signer is not the vault admin")]
    Unauthorized,

    // --- Emergency pause ---
    #[msg("Vault is in emergency pause — all operations rejected")]
    EmergencyPaused,

    // --- Health factor circuit breaker ---
    #[msg("Drift health factor < 1.15 — only SafeMode transition allowed")]
    HealthFactorTooLow,

    // --- Position cap circuit breaker ---
    #[msg("Position leg would exceed 40% of vault capital — rejected")]
    PositionCapExceeded,

    // --- Legal transition guard ---
    #[msg("Illegal transition: SafeMode → BasisActive must go through LendingOnly first")]
    IllegalTransition,

    // --- TWAP freshness ---
    #[msg("Funding data is stale: last update was more than 3h ago")]
    TwapDataStale,

    // --- Drift / Jupiter CPI ---
    #[msg("CPI program ID does not match expected Drift/Jupiter program")]
    InvalidProgramId,

    #[msg("No open Drift position to close — drift_position_notional is zero")]
    NoPositionToClose,

    #[msg("Instruction requires a specific regime to be active")]
    WrongRegime,

    // --- User lockup ---
    #[msg("Lockup period has not elapsed — withdrawals are locked for 3 months after deposit")]
    LockupNotElapsed,

    #[msg("User receipt already exists — withdraw first before making a new deposit")]
    ReceiptAlreadyExists,
}
