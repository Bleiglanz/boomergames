//! Standalone wire protocol DTOs for Backgammon.

use serde::{Deserialize, Serialize};

use crate::checkers::CheckersClockModeDto;
use crate::envelope::SeatDto;

/// Configurable Backgammon match clock settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgammonSettingsDto {
    /// Active clock mode (`move`, `game`, or `unlimited`).
    pub clock_mode: CheckersClockModeDto,
    /// Seconds per turn when `clock_mode == Move`.
    pub move_timer_secs: u32,
    /// Minutes per player when `clock_mode == Game`.
    pub game_minutes: u32,
}

impl Default for BackgammonSettingsDto {
    fn default() -> Self {
        Self {
            clock_mode: CheckersClockModeDto::Unlimited,
            move_timer_secs: 45,
            game_minutes: 10,
        }
    }
}

/// Wire representation of Backgammon checker color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgammonColorDto {
    /// Light / Ivory checkers (moves 24 -> 1 -> off).
    White,
    /// Dark / Walnut checkers (moves 1 -> 24 -> off).
    Black,
}

/// Wire representation of a single die-step checker move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgammonStepDto {
    /// Origin point (`1..=24`), or `25` (`BAR`) when entering from the bar.
    pub from: u8,
    /// Destination point (`1..=24`), or `0` (`OFF`) when bearing off.
    pub to: u8,
    /// Die face (`1..=6`) consumed by this step.
    pub die: u8,
    /// `true` if this step hits an opponent's blot.
    pub is_hit: bool,
}

/// Terminal win reason in Backgammon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgammonWinReasonDto {
    /// Winner bore off all 15 checkers; opponent bore off at least 1.
    Single,
    /// Winner bore off all 15 checkers; opponent bore off 0.
    Gammon,
    /// Winner bore off all 15 checkers; opponent bore off 0 with checker on bar or in winner's home.
    Backgammon,
    /// Opponent resigned.
    Resign,
    /// Opponent ran out of time.
    Timeout,
}

/// Terminal draw reason in Backgammon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgammonDrawReasonDto {
    /// Mutual draw agreement.
    Agreement,
    /// Mutual blockade deadlock.
    Deadlock,
}

/// Terminal Backgammon match outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BackgammonOutcomeDto {
    /// Decisive victory.
    Win {
        /// Winning checker color.
        winner: BackgammonColorDto,
        /// Winning seat (`1` or `2`).
        winner_seat: SeatDto,
        /// Win reason.
        reason: BackgammonWinReasonDto,
    },
    /// Drawn match.
    Draw {
        /// Draw reason.
        reason: BackgammonDrawReasonDto,
    },
}

/// Complete Backgammon game state snapshot synchronized from transport to client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgammonStateDto {
    /// 24 signed checker counts for points `1..=24` (`> 0` White, `< 0` Black, `0` empty).
    pub points: Vec<i8>,
    /// Checkers currently on the bar (`[White, Black]`).
    pub bar: [u8; 2],
    /// Checkers already borne off (`[White, Black]`).
    pub off: [u8; 2],
    /// Remaining pip counts (`[White, Black]`).
    pub pips: [u16; 2],
    /// Color whose turn it currently is.
    pub turn: BackgammonColorDto,
    /// Seat whose turn it currently is.
    pub active_seat: SeatDto,
    /// Color assigned to `[Seat 1, Seat 2]` (alternates on rematch).
    pub seat_colors: [BackgammonColorDto; 2],
    /// Active dice rolled for the current turn (`[1..=6, 1..=6]`).
    pub dice: [u8; 2],
    /// Monotonic turn counter (starts at 1).
    pub turn_number: u32,
    /// Move log in classic Backgammon notation (`"W 6-1: 13/7 8/7"`, ...).
    pub moves: Vec<String>,
    /// Steps executed during the previous turn (for highlighting/animation).
    pub last_turn_steps: Vec<BackgammonStepDto>,
    /// Optional status banner note when one or more rolls were auto-passed (blocked).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_pass_note: Option<String>,
    /// Legal first steps available from the current position and dice.
    pub legal_first_steps: Vec<BackgammonStepDto>,
    /// Active clock settings.
    pub settings: BackgammonSettingsDto,
    /// Remaining milliseconds per seat (`[Seat 1, Seat 2]`).
    pub clocks_ms: [u32; 2],
    /// Remaining milliseconds for the active turn in `Move` clock mode.
    pub turn_ms_left: u32,
    /// Seat that currently has an unanswered draw offer pending.
    pub draw_offered_by: Option<SeatDto>,
    /// `true` while the computer opponent is thinking.
    pub bot_thinking: bool,
    /// Match outcome, or `None` while in progress.
    pub outcome: Option<BackgammonOutcomeDto>,
}
