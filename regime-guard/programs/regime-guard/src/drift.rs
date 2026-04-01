// ---------------------------------------------------------------------------
// Drift CPI types and constants
//
// Program: dRiftyHA39MWEi3m9aunc5MzRF1JYuBsbn6VPcn33UH
// SOL-PERP market index: 0
//
// Discriminators verified against Drift v2 IDL (place_and_take_perp_order).
// ---------------------------------------------------------------------------

use anchor_lang::prelude::*;

/// Drift v2 program ID (mainnet + devnet).
pub const DRIFT_PROGRAM_ID: &str = "dRiftyHA39MWEi3m9aunc5MzRF1JYuBsbn6VPcn33UH";

/// SOL-PERP market index in Drift v2.
pub const SOL_PERP_MARKET_INDEX: u16 = 0;

/// SOL USDC spot market index in Drift v2 (needed for collateral accounting).
pub const USDC_SPOT_MARKET_INDEX: u16 = 0;

// ---------------------------------------------------------------------------
// Instruction discriminators
// Anchor: sha256("global:<snake_case_instruction_name>")[..8]
// ---------------------------------------------------------------------------

/// Discriminator for `placeAndTakePerpOrder`.
/// sha256("global:place_and_take_perp_order")[..8]
pub const PLACE_AND_TAKE_PERP_ORDER_DISCRIMINATOR: [u8; 8] =
    [0xd5, 0x33, 0x01, 0xbb, 0x6c, 0xdc, 0xe6, 0xe0];

// ---------------------------------------------------------------------------
// OrderType — mirrors drift::state::order::OrderType
// ---------------------------------------------------------------------------
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum OrderType {
    Market,
    Limit,
    TriggerMarket,
    TriggerLimit,
    Oracle,
}

// ---------------------------------------------------------------------------
// MarketType — mirrors drift::state::order::MarketType
// ---------------------------------------------------------------------------
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum MarketType {
    Spot,
    Perp,
}

// ---------------------------------------------------------------------------
// PositionDirection — mirrors drift::state::order::PositionDirection
// ---------------------------------------------------------------------------
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum PositionDirection {
    Long,
    Short,
}

// ---------------------------------------------------------------------------
// PostOnlyParam — mirrors drift::state::order::PostOnlyParam
// ---------------------------------------------------------------------------
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum PostOnlyParam {
    None,
    MustPostOnly,
    TryPostOnly,
    Slide,
}

// ---------------------------------------------------------------------------
// OrderTriggerCondition — mirrors drift::state::order::OrderTriggerCondition
// ---------------------------------------------------------------------------
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum OrderTriggerCondition {
    Above,
    Below,
    TriggeredAbove,
    TriggeredBelow,
}

// ---------------------------------------------------------------------------
// OrderParams — mirrors drift::state::order::OrderParams
//
// Serialised with Borsh (Anchor's default) and appended after the
// instruction discriminator in the instruction data.
// ---------------------------------------------------------------------------
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Debug)]
pub struct OrderParams {
    pub order_type: OrderType,
    pub market_type: MarketType,
    pub direction: PositionDirection,
    pub user_order_id: u8,
    /// Drift base units: SOL with 9 decimal places (SOL_PRECISION = 10^9).
    pub base_asset_amount: u64,
    /// 0 for market orders (price set by oracle).
    pub price: u64,
    pub market_index: u16,
    /// If true, order only reduces an existing position.
    pub reduce_only: bool,
    pub post_only: PostOnlyParam,
    pub immediate_or_cancel: bool,
    pub max_ts: Option<i64>,
    pub trigger_price: Option<u64>,
    pub trigger_condition: OrderTriggerCondition,
    pub oracle_price_offset: Option<i32>,
    pub auction_duration: Option<u8>,
    pub auction_start_price: Option<i64>,
    pub auction_end_price: Option<i64>,
}

impl OrderParams {
    // -----------------------------------------------------------------------
    // Build a market short for BasisActive entry.
    //
    // `base_asset_amount` — SOL to short, in Drift base units (10^9 per SOL).
    //   e.g. 1 SOL = 1_000_000_000
    //
    // Capital flow: 40% of vault USDC → Drift margin → open 1:1 short vs SOL spot hedge.
    // -----------------------------------------------------------------------
    pub fn market_short(base_asset_amount: u64) -> Self {
        OrderParams {
            order_type: OrderType::Market,
            market_type: MarketType::Perp,
            direction: PositionDirection::Short,
            user_order_id: 0,
            base_asset_amount,
            price: 0, // market order — price determined by oracle
            market_index: SOL_PERP_MARKET_INDEX,
            reduce_only: false,
            post_only: PostOnlyParam::None,
            immediate_or_cancel: true, // fill or kill for market orders
            max_ts: None,
            trigger_price: None,
            trigger_condition: OrderTriggerCondition::Above,
            oracle_price_offset: None,
            auction_duration: None,
            auction_start_price: None,
            auction_end_price: None,
        }
    }

    // -----------------------------------------------------------------------
    // Build a reduce-only market close for BasisActive exit.
    //
    // `base_asset_amount` — SOL to close, in Drift base units.
    //   Pass u64::MAX to close the full position (Drift interprets this as 100%).
    //   Or pass `drift_position_notional / sol_price_usdc` for exact sizing.
    //
    // Capital flow: close Drift short → USDC returned to drift user account.
    // -----------------------------------------------------------------------
    pub fn market_close_short(base_asset_amount: u64) -> Self {
        OrderParams {
            order_type: OrderType::Market,
            market_type: MarketType::Perp,
            direction: PositionDirection::Long, // closing a short = go long
            user_order_id: 0,
            base_asset_amount,
            price: 0,
            market_index: SOL_PERP_MARKET_INDEX,
            reduce_only: true, // safety: only reduces the short, won't flip
            post_only: PostOnlyParam::None,
            immediate_or_cancel: true,
            max_ts: None,
            trigger_price: None,
            trigger_condition: OrderTriggerCondition::Above,
            oracle_price_offset: None,
            auction_duration: None,
            auction_start_price: None,
            auction_end_price: None,
        }
    }
}
