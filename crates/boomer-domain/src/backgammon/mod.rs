//! Pure, deterministic Backgammon game domain and AI.

pub mod ai;
pub mod board;
pub mod rules;

pub use ai::{BackgammonSearch, BackgammonSearchProgress, evaluate_position};
pub use board::{
    BAR_POINT, BEAR_OFF_POINT, BackgammonBoard, BackgammonColor, CHECKERS_PER_PLAYER, NUM_POINTS,
};
pub use rules::{
    BackgammonClockMode, BackgammonDrawReason, BackgammonMatch, BackgammonOutcome,
    BackgammonRuleError, BackgammonSettings, BackgammonStep, BackgammonTurn, BackgammonWinReason,
    apply_step_to_board, classify_bear_off_win, expand_dice, generate_single_steps,
    generate_unique_turns, is_valid_complete_turn, legal_next_steps,
};
