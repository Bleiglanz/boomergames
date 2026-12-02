//! Core board representation for standard Backgammon.
//!
//! Point numbering follows standard Backgammon convention (`1..=24`):
//! - **White** moves from point `24` down to `1` and bears off to `0`
//!   (home board `1..=6`, starting checkers: 2@24, 5@13, 3@8, 5@6).
//! - **Black** moves from point `1` up to `24` and bears off to `0` (`BEAR_OFF_POINT`)
//!   (home board `19..=24`, starting checkers: 2@1, 5@12, 3@17, 5@19).
//! - Both colors re-enter from the bar using `BAR_POINT` (`25`).

/// Total number of points on a Backgammon board.
pub const NUM_POINTS: usize = 24;

/// Total checkers per player in standard Backgammon.
pub const CHECKERS_PER_PLAYER: u8 = 15;

/// Sentinel origin index representing a player's bar.
pub const BAR_POINT: u8 = 25;

/// Sentinel destination index representing bearing a checker off the board.
pub const BEAR_OFF_POINT: u8 = 0;

/// Side color in Backgammon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BackgammonColor {
    /// Light / Ivory checkers (moves `24 -> 1 -> off`).
    White,
    /// Dark / Walnut checkers (moves `1 -> 24 -> off`).
    Black,
}

impl BackgammonColor {
    /// Returns the opposing color.
    #[must_use]
    pub const fn opponent(self) -> Self {
        match self {
            Self::White => Self::Black,
            Self::Black => Self::White,
        }
    }

    /// Returns `0` for White and `1` for Black.
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::White => 0,
            Self::Black => 1,
        }
    }

    /// Short algebraic prefix (`"W"` / `"B"`).
    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::White => "W",
            Self::Black => "B",
        }
    }
}

/// Complete, copyable Backgammon board position.
///
/// Positive entries in `points[p - 1]` are White checkers on point `p`;
/// negative entries are Black checkers on point `p`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BackgammonBoard {
    /// Checker counts for points `1..=24` (`> 0` White, `< 0` Black, `0` empty).
    pub points: [i8; NUM_POINTS],
    /// Checkers currently on the bar (`[White, Black]`).
    pub bar: [u8; 2],
    /// Checkers already borne off (`[White, Black]`).
    pub off: [u8; 2],
    /// Side whose turn it currently is.
    pub turn: BackgammonColor,
}

impl Default for BackgammonBoard {
    fn default() -> Self {
        Self::starting(BackgammonColor::White)
    }
}

impl BackgammonBoard {
    /// Creates the standard Backgammon starting position with `first_turn` to move.
    #[must_use]
    pub const fn starting(first_turn: BackgammonColor) -> Self {
        let mut points = [0_i8; NUM_POINTS];
        // White (moves 24 -> 1): 2@24, 5@13, 3@8, 5@6
        points[23] = 2;
        points[12] = 5;
        points[7] = 3;
        points[5] = 5;
        // Black (moves 1 -> 24): 2@1, 5@12, 3@17, 5@19
        points[0] = -2;
        points[11] = -5;
        points[16] = -3;
        points[18] = -5;
        Self {
            points,
            bar: [0, 0],
            off: [0, 0],
            turn: first_turn,
        }
    }

    /// Creates an empty board (useful for tests and custom setups).
    #[must_use]
    pub const fn empty(turn: BackgammonColor) -> Self {
        Self {
            points: [0; NUM_POINTS],
            bar: [0, 0],
            off: [0, 0],
            turn,
        }
    }

    /// Raw signed count at `point` (`1..=24`), or `0` if out of range.
    #[must_use]
    pub fn raw_point(&self, point: u8) -> i8 {
        if !(1..=24).contains(&point) {
            return 0;
        }
        self.points
            .get(usize::from(point - 1))
            .copied()
            .unwrap_or(0)
    }

    /// Number of checkers belonging to `color` on `point` (`1..=24`).
    #[must_use]
    pub fn count_at(&self, point: u8, color: BackgammonColor) -> u8 {
        let v = self.raw_point(point);
        match color {
            BackgammonColor::White if v > 0 => v.unsigned_abs(),
            BackgammonColor::Black if v < 0 => v.unsigned_abs(),
            _ => 0,
        }
    }

    /// Sets the checker count at `point` (`1..=24`) to `count` checkers of `color`
    /// (or clears it when `count == 0`).
    pub fn set_point(&mut self, point: u8, color: BackgammonColor, count: u8) {
        if !(1..=24).contains(&point) {
            return;
        }
        let clamped = count.min(CHECKERS_PER_PLAYER);
        let signed = i8::try_from(clamped).unwrap_or(15);
        if let Some(slot) = self.points.get_mut(usize::from(point - 1)) {
            *slot = if clamped == 0 {
                0
            } else {
                match color {
                    BackgammonColor::White => signed,
                    BackgammonColor::Black => -signed,
                }
            };
        }
    }

    /// Number of checkers of `color` on the bar.
    #[must_use]
    pub const fn bar_count(&self, color: BackgammonColor) -> u8 {
        match color {
            BackgammonColor::White => self.bar[0],
            BackgammonColor::Black => self.bar[1],
        }
    }

    /// Number of checkers of `color` already borne off.
    #[must_use]
    pub const fn off_count(&self, color: BackgammonColor) -> u8 {
        match color {
            BackgammonColor::White => self.off[0],
            BackgammonColor::Black => self.off[1],
        }
    }

    /// Mutable reference to `color`'s bar counter.
    pub const fn bar_count_mut(&mut self, color: BackgammonColor) -> &mut u8 {
        match color {
            BackgammonColor::White => &mut self.bar[0],
            BackgammonColor::Black => &mut self.bar[1],
        }
    }

    /// Mutable reference to `color`'s borne-off counter.
    pub const fn off_count_mut(&mut self, color: BackgammonColor) -> &mut u8 {
        match color {
            BackgammonColor::White => &mut self.off[0],
            BackgammonColor::Black => &mut self.off[1],
        }
    }

    /// Returns `true` if `point` (`1..=24`) is blocked for `mover`
    /// (opponent holds 2 or more checkers on it).
    #[must_use]
    pub fn is_blocked_for(&self, point: u8, mover: BackgammonColor) -> bool {
        self.count_at(point, mover.opponent()) >= 2
    }

    /// Returns `true` if `point` (`1..=24`) holds exactly one opponent checker (a blot).
    #[must_use]
    pub fn is_opponent_blot(&self, point: u8, mover: BackgammonColor) -> bool {
        self.count_at(point, mover.opponent()) == 1
    }

    /// Returns `true` if all remaining checkers of `color` are in their home board
    /// (and none are on the bar), making bearing off legal.
    #[must_use]
    pub fn can_bear_off(&self, color: BackgammonColor) -> bool {
        if self.bar_count(color) > 0 {
            return false;
        }
        match color {
            BackgammonColor::White => {
                // White home board is 1..=6; check 7..=24 are clear of White.
                (7..=24).all(|p| self.count_at(p, BackgammonColor::White) == 0)
            }
            BackgammonColor::Black => {
                // Black home board is 19..=24; check 1..=18 are clear of Black.
                (1..=18).all(|p| self.count_at(p, BackgammonColor::Black) == 0)
            }
        }
    }

    /// Returns the total pip count remaining for `color`.
    #[must_use]
    pub fn pip_count(&self, color: BackgammonColor) -> u16 {
        let mut total = u16::from(self.bar_count(color)) * 25;
        for point in 1_u8..=24 {
            let count = self.count_at(point, color);
            if count > 0 {
                let dist = match color {
                    BackgammonColor::White => u16::from(point),
                    BackgammonColor::Black => u16::from(25 - point),
                };
                total = total.saturating_add(u16::from(count) * dist);
            }
        }
        total
    }

    /// Returns `true` if `color` has at least one checker in `opponent`'s home board
    /// or on the bar (used for detecting a Backgammon win).
    #[must_use]
    pub fn has_checker_in_opponent_home_or_bar(&self, color: BackgammonColor) -> bool {
        if self.bar_count(color) > 0 {
            return true;
        }
        match color {
            // White in Black's home board (19..=24)
            BackgammonColor::White => {
                (19..=24).any(|p| self.count_at(p, BackgammonColor::White) > 0)
            }
            // Black in White's home board (1..=6)
            BackgammonColor::Black => (1..=6).any(|p| self.count_at(p, BackgammonColor::Black) > 0),
        }
    }

    /// Returns `true` if the two sides' checkers can still make contact
    /// (i.e., the position is NOT a pure non-contact race).
    #[must_use]
    pub fn has_contact(&self) -> bool {
        if self.bar[0] > 0 || self.bar[1] > 0 {
            return true;
        }
        // Highest point occupied by White (moves down toward 1).
        let max_white = (1_u8..=24)
            .rev()
            .find(|&p| self.count_at(p, BackgammonColor::White) > 0);
        // Lowest point occupied by Black (moves up toward 24).
        let min_black = (1_u8..=24).find(|&p| self.count_at(p, BackgammonColor::Black) > 0);
        match (max_white, min_black) {
            (Some(w), Some(b)) => w > b,
            _ => false,
        }
    }

    /// Entry target point (`1..=24`) when `color` enters from the bar with `die` (`1..=6`).
    #[must_use]
    pub const fn bar_entry_point(color: BackgammonColor, die: u8) -> u8 {
        match color {
            BackgammonColor::White => 25 - die,
            BackgammonColor::Black => die,
        }
    }

    /// Distance to bear off (`1..=24`) from `point` (`1..=24`) for `color`.
    #[must_use]
    pub const fn distance_to_off(color: BackgammonColor, point: u8) -> u8 {
        match color {
            BackgammonColor::White => point,
            BackgammonColor::Black => 25 - point,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starting_position_has_15_checkers_and_167_pips_each() {
        let board = BackgammonBoard::default();
        let white_total: u8 = (1..=24)
            .map(|p| board.count_at(p, BackgammonColor::White))
            .sum();
        let black_total: u8 = (1..=24)
            .map(|p| board.count_at(p, BackgammonColor::Black))
            .sum();
        assert_eq!(white_total, 15);
        assert_eq!(black_total, 15);
        assert_eq!(board.pip_count(BackgammonColor::White), 167);
        assert_eq!(board.pip_count(BackgammonColor::Black), 167);
        assert!(board.has_contact());
        assert!(!board.can_bear_off(BackgammonColor::White));
        assert!(!board.can_bear_off(BackgammonColor::Black));
    }
}
