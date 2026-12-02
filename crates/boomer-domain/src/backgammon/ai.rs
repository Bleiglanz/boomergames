//! Pure Rust deterministic Backgammon AI (Easy / Medium 1-ply / Hard 2-ply Expectiminimax).
//!
//! Resumable via [`BackgammonSearch::step`] for smooth frame-budgeted WASM execution
//! and synchronously runnable via [`BackgammonSearch::run_to_completion`] on server workers.

use crate::BotLevel;
use crate::backgammon::board::{BackgammonBoard, BackgammonColor, CHECKERS_PER_PLAYER};
use crate::backgammon::rules::{
    BackgammonTurn, BackgammonWinReason, classify_bear_off_win, generate_unique_turns,
};
use crate::rng::SplitMix64;

/// All 21 unique unordered dice rolls with their exact probability weight out of 36
/// (`1` for doubles, `2` for non-doubles; sum of weights = `36`).
const ALL_21_ROLLS: [([u8; 2], i32); 21] = [
    ([1, 1], 1),
    ([2, 2], 1),
    ([3, 3], 1),
    ([4, 4], 1),
    ([5, 5], 1),
    ([6, 6], 1),
    ([1, 2], 2),
    ([1, 3], 2),
    ([1, 4], 2),
    ([1, 5], 2),
    ([1, 6], 2),
    ([2, 3], 2),
    ([2, 4], 2),
    ([2, 5], 2),
    ([2, 6], 2),
    ([3, 4], 2),
    ([3, 5], 2),
    ([3, 6], 2),
    ([4, 5], 2),
    ([4, 6], 2),
    ([5, 6], 2),
];

/// Maximum top-ranked 1-ply candidate turns evaluated by 2-ply Expectiminimax on Hard.
const HARD_TOP_CANDIDATES: usize = 10;

/// Progress returned by [`BackgammonSearch::step`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackgammonSearchProgress {
    /// Search needs more `step` calls to finish evaluating candidates.
    InProgress,
    /// Search completed and selected the turn (or `None` if no legal moves exist).
    Done(Option<BackgammonTurn>),
}

/// Resumable deterministic Backgammon AI search.
#[derive(Debug, Clone)]
pub struct BackgammonSearch {
    perspective: BackgammonColor,
    candidates: Vec<(BackgammonTurn, BackgammonBoard, i32)>,
    eval_index: usize,
    best_index: Option<usize>,
    best_score: i32,
    rng: SplitMix64,
    finished: bool,
    chosen: Option<BackgammonTurn>,
}

impl BackgammonSearch {
    /// Creates a new resumable Backgammon search from `board` with rolled `dice`.
    #[must_use]
    pub fn new(board: &BackgammonBoard, dice: [u8; 2], level: BotLevel, seed: u64) -> Self {
        let perspective = board.turn;
        let mut rng = SplitMix64::new(seed);
        let raw_turns = generate_unique_turns(board, dice);

        if raw_turns.is_empty() {
            return Self {
                perspective,
                candidates: Vec::new(),
                eval_index: 0,
                best_index: None,
                best_score: i32::MIN,
                rng,
                finished: true,
                chosen: None,
            };
        }

        if raw_turns.len() == 1 {
            let only = raw_turns.into_iter().next().map(|(turn, _)| turn);
            return Self {
                perspective,
                candidates: Vec::new(),
                eval_index: 0,
                best_index: Some(0),
                best_score: 0,
                rng,
                finished: true,
                chosen: only,
            };
        }

        // Pre-score all unique turns with the fast 1-ply heuristic.
        let mut scored: Vec<(BackgammonTurn, BackgammonBoard, i32)> = raw_turns
            .into_iter()
            .map(|(turn, next_board)| {
                let mut score = evaluate_position(&next_board, perspective);
                // Add deterministic level-appropriate noise for Easy/Medium.
                match level {
                    BotLevel::Easy => {
                        let jitter = i32::try_from(rng.next_u64() % 131).unwrap_or(0) - 65;
                        score = score.saturating_add(jitter);
                    }
                    BotLevel::Medium => {
                        let jitter = i32::try_from(rng.next_u64() % 9).unwrap_or(0) - 4;
                        score = score.saturating_add(jitter);
                    }
                    BotLevel::Hard => {}
                }
                (turn, next_board, score)
            })
            .collect();

        // Sort descending by 1-ply heuristic score.
        scored.sort_by_key(|a| std::cmp::Reverse(a.2));

        // Immediate terminal win check: take the best winning turn without further search.
        if let Some((best_turn, best_board, _)) = scored.first()
            && best_board.off_count(perspective) >= CHECKERS_PER_PLAYER
        {
            return Self {
                perspective,
                candidates: Vec::new(),
                eval_index: 0,
                best_index: Some(0),
                best_score: i32::MAX,
                rng,
                finished: true,
                chosen: Some(best_turn.clone()),
            };
        }

        match level {
            BotLevel::Easy | BotLevel::Medium => {
                let best_turn = scored.into_iter().next().map(|(turn, _, _)| turn);
                Self {
                    perspective,
                    candidates: Vec::new(),
                    eval_index: 0,
                    best_index: Some(0),
                    best_score: 0,
                    rng,
                    finished: true,
                    chosen: best_turn,
                }
            }
            BotLevel::Hard => {
                scored.truncate(HARD_TOP_CANDIDATES);
                Self {
                    perspective,
                    candidates: scored,
                    eval_index: 0,
                    best_index: None,
                    best_score: i32::MIN,
                    rng,
                    finished: false,
                    chosen: None,
                }
            }
        }
    }

    /// Runs the search to completion synchronously (for server House Bot workers).
    #[must_use]
    pub fn run_to_completion(&mut self) -> Option<BackgammonTurn> {
        loop {
            match self.step(u32::MAX) {
                BackgammonSearchProgress::InProgress => {}
                BackgammonSearchProgress::Done(turn) => return turn,
            }
        }
    }

    /// Advances 2-ply Expectiminimax by evaluating up to `candidate_budget` top candidates.
    pub fn step(&mut self, candidate_budget: u32) -> BackgammonSearchProgress {
        if self.finished {
            return BackgammonSearchProgress::Done(self.chosen.clone());
        }

        let mut evaluated = 0_u32;
        while self.eval_index < self.candidates.len() {
            if let Some((_, next_board, _)) = self.candidates.get(self.eval_index) {
                let mut opp_board = *next_board;
                opp_board.turn = self.perspective.opponent();
                let mut expect_score = expected_reply_score(&opp_board, self.perspective);
                // Tiny deterministic tie-breaker so identical positions remain reproducible.
                let tie = i32::try_from(self.rng.next_u64() % 3).unwrap_or(0);
                expect_score = expect_score.saturating_add(tie);

                if self.best_index.is_none() || expect_score > self.best_score {
                    self.best_score = expect_score;
                    self.best_index = Some(self.eval_index);
                }
            }

            self.eval_index += 1;
            evaluated = evaluated.saturating_add(1);
            if evaluated >= candidate_budget && self.eval_index < self.candidates.len() {
                return BackgammonSearchProgress::InProgress;
            }
        }

        self.finished = true;
        self.chosen = self
            .best_index
            .and_then(|idx| self.candidates.get(idx))
            .map(|(turn, _, _)| turn.clone());
        BackgammonSearchProgress::Done(self.chosen.clone())
    }
}

/// Evaluates the probability-weighted expected score (scaled by 36) across all
/// 21 opponent dice rolls, assuming the opponent picks their best 1-ply reply.
fn expected_reply_score(opp_board: &BackgammonBoard, perspective: BackgammonColor) -> i32 {
    let mut weighted_sum: i64 = 0;

    for (dice, weight) in ALL_21_ROLLS {
        let replies = generate_unique_turns(opp_board, dice);
        let worst_for_us = if replies.is_empty() {
            // Opponent is blocked on this roll — huge positive for us!
            evaluate_position(opp_board, perspective).saturating_add(28)
        } else {
            let mut min_score = i32::MAX;
            for (_, after_opp) in replies {
                let sc = evaluate_position(&after_opp, perspective);
                if sc < min_score {
                    min_score = sc;
                }
            }
            min_score
        };
        weighted_sum += i64::from(worst_for_us) * i64::from(weight);
    }

    // Divide by 36 with rounding toward zero.
    i32::try_from(weighted_sum / 36).unwrap_or(0)
}

/// Static heuristic evaluator from `perspective`'s point of view (higher is better).
#[must_use]
pub fn evaluate_position(board: &BackgammonBoard, perspective: BackgammonColor) -> i32 {
    let opp = perspective.opponent();

    // Terminal win / loss evaluation.
    if board.off_count(perspective) >= CHECKERS_PER_PLAYER {
        return match classify_bear_off_win(board, perspective) {
            BackgammonWinReason::Gammon => 24_000,
            BackgammonWinReason::Backgammon => 28_000,
            BackgammonWinReason::Single
            | BackgammonWinReason::Resign
            | BackgammonWinReason::Timeout => 20_000,
        };
    }
    if board.off_count(opp) >= CHECKERS_PER_PLAYER {
        return match classify_bear_off_win(board, opp) {
            BackgammonWinReason::Gammon => -24_000,
            BackgammonWinReason::Backgammon => -28_000,
            BackgammonWinReason::Single
            | BackgammonWinReason::Resign
            | BackgammonWinReason::Timeout => -20_000,
        };
    }

    if !board.has_contact() {
        return evaluate_race(board, perspective);
    }

    evaluate_contact(board, perspective)
}

/// Pure race / bear-off evaluator (no further hitting possible).
fn evaluate_race(board: &BackgammonBoard, me: BackgammonColor) -> i32 {
    let opp = me.opponent();
    let my_pips = i32::from(board.pip_count(me));
    let opp_pips = i32::from(board.pip_count(opp));

    let mut score = (opp_pips - my_pips) * 14;
    // Reward bearing checkers off early to reduce wastage & chase gammons.
    score += i32::from(board.off_count(me)) * 22;
    score -= i32::from(board.off_count(opp)) * 22;

    // Slight smoothness bonus: penalize empty gaps & tall stacks in home board.
    score += race_distribution_score(board, me) - race_distribution_score(board, opp);
    score
}

fn race_distribution_score(board: &BackgammonBoard, color: BackgammonColor) -> i32 {
    let mut bonus = 0_i32;
    for d in 1_u8..=6 {
        let pt = point_at_distance(color, d);
        let c = i32::from(board.count_at(pt, color));
        if c > 0 {
            // Covered home points avoid wasted pips.
            bonus += 4;
            if c > 4 {
                bonus -= (c - 4) * 5;
            }
        }
    }
    bonus
}

/// Full contact-game heuristic: pip count, bar pressure, home-board points,
/// golden 5-point, primes, anchors, and exact direct/indirect blot exposure.
fn evaluate_contact(board: &BackgammonBoard, me: BackgammonColor) -> i32 {
    let opp = me.opponent();
    let my_pips = i32::from(board.pip_count(me));
    let opp_pips = i32::from(board.pip_count(opp));

    let mut score = (opp_pips - my_pips) * 3;
    score += side_structure_score(board, me) - side_structure_score(board, opp);
    score
}

fn side_structure_score(board: &BackgammonBoard, color: BackgammonColor) -> i32 {
    let opp = color.opponent();
    let mut score = 0_i32;

    // 1. Checkers borne off.
    score += i32::from(board.off_count(color)) * 20;

    // 2. Count made home points for both sides (crucial for bar pressure).
    let my_home_made = count_home_made_points(board, color);
    let opp_home_made = count_home_made_points(board, opp);

    // Penalty for our own checkers on the bar, magnified by opponent's home board strength.
    let my_bar = i32::from(board.bar_count(color));
    if my_bar > 0 {
        score -= my_bar * (42 + opp_home_made * 16);
    }

    // Bonus when opponent is on the bar and we have a strong home board.
    let opp_bar = i32::from(board.bar_count(opp));
    if opp_bar > 0 {
        score += opp_bar * (18 + my_home_made * 12);
    }

    // 3. Made points, golden points, anchors, primes, over-stacking, and blot safety.
    let mut consecutive_made = 0_i32;
    let min_opp_dist = min_opponent_distance_in_my_coords(board, color);

    for d in 1_u8..=24 {
        let pt = point_at_distance(color, d);
        let count = board.count_at(pt, color);

        if count >= 2 {
            // Made point!
            consecutive_made += 1;
            score += made_point_value(d);

            // Prime bonus for 3..=6 consecutive made points (stronger if trapping opponent).
            if consecutive_made >= 3 {
                let prime_mult = if min_opp_dist < d { 2 } else { 1 };
                score += (consecutive_made - 1) * 10 * prime_mult;
            }

            // Discourage ugly candlesticks (> 4 checkers stacked on a non-home point).
            if count > 4 && d > 2 {
                score -= i32::from(count - 4) * 5;
            }
        } else {
            consecutive_made = 0;
            if count == 1 {
                // Exposed blot! Compute how many direct/indirect rolls opponent has to hit it.
                let hit_shots = count_opponent_hit_shots(board, color, d);
                if hit_shots > 0 {
                    // Losing a checker near our home board costs far more pips than in the outfield.
                    let pip_cost = i32::from(25 - d) + 6;
                    score -= (hit_shots * pip_cost * 3) / 14;
                } else {
                    // Unhittable blot still slightly prefers being covered if in home board.
                    if d <= 6 {
                        score -= 4;
                    }
                }
            }
        }
    }

    score
}

/// Positional value of owning a made point (`>= 2` checkers) at distance `d` (`1..=24`)
/// from bearing off.
const fn made_point_value(d: u8) -> i32 {
    match d {
        2 | 13 | 18 => 16, // Deuce / mid-point / opponent's bar point
        3 | 8 | 21 => 22,  // 3-point / 8-point / 4-point anchor
        4 | 20 => 28,      // 4-point / golden 5-point anchor
        5 => 36,           // Golden 5-point!
        6 => 26,           // 6-point
        7 => 30,           // Bar point!
        9..=12 | 22 => 14, // Outfield / 3-point anchor
        19 => 18,          // Opponent's 6-point
        24 => 6,           // Deepest anchor
        _ => 10,           // Ace / 2-point anchor / other outfield
    }
}

/// Converts a color-relative distance `d` (`1..=24`) to an absolute board point (`1..=24`).
const fn point_at_distance(color: BackgammonColor, dist: u8) -> u8 {
    match color {
        BackgammonColor::White => dist,
        BackgammonColor::Black => 25 - dist,
    }
}

/// Counts how many of the 6 home-board points (`dist 1..=6`) `color` owns (`>= 2` checkers).
fn count_home_made_points(board: &BackgammonBoard, color: BackgammonColor) -> i32 {
    let mut made = 0_i32;
    for d in 1_u8..=6 {
        let pt = point_at_distance(color, d);
        if board.count_at(pt, color) >= 2 {
            made += 1;
        }
    }
    made
}

/// Returns the smallest `color`-relative distance (`0` if opponent is on the bar,
/// `1..=24` for their deepest back checker, or `25` if none remain).
/// An opponent checker sits trapped *behind* a prime at distance `d` iff `min_opp_dist < d`.
fn min_opponent_distance_in_my_coords(board: &BackgammonBoard, color: BackgammonColor) -> u8 {
    let opp = color.opponent();
    if board.bar_count(opp) > 0 {
        return 0;
    }
    for d in 1_u8..=24 {
        let pt = point_at_distance(color, d);
        if board.count_at(pt, opp) > 0 {
            return d;
        }
    }
    25
}

/// Counts approximate hit shots (out of 36 dice rolls) that `color.opponent()` has
/// against a blot of `color` sitting at `color`-distance `blot_dist` (`1..=24`).
fn count_opponent_hit_shots(board: &BackgammonBoard, color: BackgammonColor, blot_dist: u8) -> i32 {
    let opp = color.opponent();
    let opp_bar = board.bar_count(opp);

    // If opponent is on the bar, they can only hit our blot if it sits in our home board
    // (`blot_dist` in `1..=6`), where they enter on `blot_dist`!
    if opp_bar > 0 {
        if blot_dist <= 6 {
            // Any roll containing `blot_dist` hits immediately (11 of 36 rolls).
            return 11;
        }
        return 0;
    }

    // Opponent moves in the direction of INCREASING `color`-distance (`1 -> 24` in `color`'s frame).
    // So an opponent checker at `color`-distance `src < blot_dist` needs delta `gap = blot_dist - src`
    // to hit our blot!
    let mut direct_mask = 0_u8; // bit (d-1) set if a direct die `d` (`1..=6`) hits
    let mut indirect_shots = 0_i32;

    for gap in 1_u8..=12 {
        if blot_dist <= gap {
            break;
        }
        let src_dist = blot_dist - gap;
        let src_pt = point_at_distance(color, src_dist);
        if board.count_at(src_pt, opp) > 0 {
            if gap <= 6 {
                direct_mask |= 1_u8 << (gap - 1);
            } else {
                // Indirect 2-die combination (7..=12), weighted lightly for speed.
                indirect_shots += match gap {
                    7 => 5,
                    8 => 4,
                    9 => 3,
                    10 | 11 => 2,
                    12 => 1,
                    _ => 0,
                };
            }
        }
    }

    // Exact count of the 36 rolls containing at least one die in `direct_mask`:
    // `36 - (6 - k)^2` where `k = direct_mask.count_ones()`.
    let k = i32::try_from(direct_mask.count_ones()).unwrap_or(0);
    let direct_shots = 36 - (6 - k) * (6 - k);

    (direct_shots + indirect_shots).min(36)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backgammon::rules::{apply_step_to_board, is_valid_complete_turn};

    #[test]
    fn all_21_rolls_weights_sum_to_36() {
        let sum: i32 = ALL_21_ROLLS.iter().map(|(_, w)| *w).sum();
        assert_eq!(sum, 36);
    }

    #[test]
    fn ai_returns_valid_turn_for_all_levels_and_is_deterministic() {
        let board = BackgammonBoard::starting(BackgammonColor::White);
        let dice = [6, 1]; // Classic bar-point opening!

        for level in [BotLevel::Easy, BotLevel::Medium, BotLevel::Hard] {
            let mut s1 = BackgammonSearch::new(&board, dice, level, 12345);
            let mut s2 = BackgammonSearch::new(&board, dice, level, 12345);
            let t1 = s1.run_to_completion().expect("must find move");
            // Step incrementally (1 candidate per call) to verify chunk parity!
            let t2 = loop {
                if let BackgammonSearchProgress::Done(res) = s2.step(1) {
                    break res.expect("must find move");
                }
            };
            assert_eq!(t1, t2);
            assert!(is_valid_complete_turn(&board, dice, &t1.steps));
        }
    }

    #[test]
    fn medium_and_hard_make_bar_point_on_opening_6_1() {
        let board = BackgammonBoard::starting(BackgammonColor::White);
        let dice = [6, 1];
        for level in [BotLevel::Medium, BotLevel::Hard] {
            let mut search = BackgammonSearch::new(&board, dice, level, 99);
            let turn = search.run_to_completion().expect("must find opening move");
            let mut after = board;
            for step in &turn.steps {
                after = apply_step_to_board(&after, *step);
            }
            // Standard textbook opening for 6-1 is 13/7 8/7 (making the 7 bar point).
            assert_eq!(after.count_at(7, BackgammonColor::White), 2);
        }
    }

    #[test]
    fn full_ai_vs_ai_match_completes_cleanly() {
        use crate::backgammon::rules::{BackgammonMatch, BackgammonSettings};

        let mut m =
            BackgammonMatch::new(BackgammonSettings::default(), 4242, BackgammonColor::White);
        let mut steps_taken = 0_u32;
        while m.outcome.is_none() && steps_taken < 300 {
            let mut search = BackgammonSearch::new(
                &m.board,
                m.dice,
                BotLevel::Medium,
                1000 + u64::from(m.turn_number),
            );
            let turn = search
                .run_to_completion()
                .expect("playable roll must have turn");
            m.submit_turn(m.turn_number, &turn.steps)
                .expect("AI turn must pass domain validation");
            steps_taken += 1;
        }
        assert!(
            m.outcome.is_some(),
            "match should complete within 300 turns"
        );
    }
}
