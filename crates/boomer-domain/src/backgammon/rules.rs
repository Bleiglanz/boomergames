//! Rules engine, legal move/turn generator, step validator, and match state machine
//! for standard Backgammon (single-game matches, no doubling cube).

use std::collections::HashSet;

use crate::Seat;
use crate::backgammon::board::{
    BAR_POINT, BEAR_OFF_POINT, BackgammonBoard, BackgammonColor, CHECKERS_PER_PLAYER,
};
use crate::rng::SplitMix64;

/// Maximum consecutive auto-passed blocked rolls before declaring a deadlock draw.
const MAX_CONSECUTIVE_BLOCKED_ROLLS: u8 = 24;

/// Clock mode for a Backgammon match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BackgammonClockMode {
    /// Fixed time per turn.
    Move,
    /// Fixed total time per player for the whole game.
    Game,
    /// Untimed casual play.
    Unlimited,
}

/// Configurable clock settings for a Backgammon match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BackgammonSettings {
    /// Clock mode (`Move`, `Game`, or `Unlimited`).
    pub clock_mode: BackgammonClockMode,
    /// Seconds per turn in `Move` mode.
    pub move_timer_secs: u32,
    /// Minutes per player in `Game` mode.
    pub game_minutes: u32,
}

impl Default for BackgammonSettings {
    fn default() -> Self {
        Self {
            clock_mode: BackgammonClockMode::Unlimited,
            move_timer_secs: 45,
            game_minutes: 10,
        }
    }
}

/// One individual die-step move of a checker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BackgammonStep {
    /// Origin point (`1..=24`), or `BAR_POINT` (`25`) when re-entering from the bar.
    pub from: u8,
    /// Destination point (`1..=24`), or `BEAR_OFF_POINT` (`0`) when bearing off.
    pub to: u8,
    /// Die face (`1..=6`) consumed by this step.
    pub die: u8,
    /// `true` if this step hits an opponent's blot.
    pub is_hit: bool,
}

impl BackgammonStep {
    /// Formats a single step in classic Backgammon notation (`bar/22`, `13/7*`, `6/off`).
    #[must_use]
    pub fn format_notation(&self) -> String {
        let from_str = if self.from == BAR_POINT {
            "bar".to_owned()
        } else {
            self.from.to_string()
        };
        let to_str = if self.to == BEAR_OFF_POINT {
            "off".to_owned()
        } else {
            self.to.to_string()
        };
        if self.is_hit {
            format!("{from_str}/{to_str}*")
        } else {
            format!("{from_str}/{to_str}")
        }
    }
}

/// A complete legal turn consisting of `0..=4` ordered checker steps.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BackgammonTurn {
    /// Ordered steps executed in this turn.
    pub steps: Vec<BackgammonStep>,
}

impl BackgammonTurn {
    /// Formats a full turn for the move log (e.g., `"W 6-4: 24/18 13/9"`).
    #[must_use]
    pub fn format_log(&self, color: BackgammonColor, dice: [u8; 2]) -> String {
        let prefix = format!("{} {}-{}:", color.short_label(), dice[0], dice[1]);
        if self.steps.is_empty() {
            return format!("{prefix} no moves");
        }
        let body = self
            .steps
            .iter()
            .map(BackgammonStep::format_notation)
            .collect::<Vec<_>>()
            .join(" ");
        format!("{prefix} {body}")
    }
}

/// Reason a Backgammon match ended in a decisive win.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BackgammonWinReason {
    /// Winner bore off all 15 checkers; opponent bore off at least 1.
    Single,
    /// Winner bore off all 15 checkers; opponent bore off 0 (none in winner's home/bar).
    Gammon,
    /// Winner bore off all 15 checkers; opponent bore off 0 and still has a checker on the bar or in winner's home board.
    Backgammon,
    /// Opponent resigned.
    Resign,
    /// Opponent ran out of time on the clock.
    Timeout,
}

/// Reason a Backgammon match ended in a draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BackgammonDrawReason {
    /// Mutual draw agreement.
    Agreement,
    /// Neither side could make any legal move (mutual blockade deadlock).
    Deadlock,
}

/// Terminal outcome of a Backgammon match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BackgammonOutcome {
    /// Decisive victory.
    Win {
        /// Winning checker color.
        winner: BackgammonColor,
        /// Winning seat.
        winner_seat: Seat,
        /// Win reason (Single, Gammon, Backgammon, Resign, Timeout).
        reason: BackgammonWinReason,
    },
    /// Drawn match.
    Draw {
        /// Draw reason.
        reason: BackgammonDrawReason,
    },
}

/// Validation errors when applying a submitted Backgammon turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackgammonRuleError {
    /// Match has already ended.
    MatchFinished,
    /// Provided turn number does not match current turn.
    StaleTurn,
    /// Submitted step sequence violates Backgammon rules or is incomplete.
    IllegalTurn,
}

/// Expands a 2-die roll into the playable die list (2 values for normal, 4 for doubles).
#[must_use]
pub fn expand_dice(dice: [u8; 2]) -> Vec<u8> {
    if dice[0] == dice[1] {
        vec![dice[0], dice[0], dice[0], dice[0]]
    } else {
        vec![dice[0], dice[1]]
    }
}

/// Generates all single legal steps on `board` for `board.turn` using a single die value `die`.
#[must_use]
pub fn generate_single_steps(board: &BackgammonBoard, die: u8) -> Vec<BackgammonStep> {
    let mut out = Vec::new();
    if !(1..=6).contains(&die) {
        return out;
    }
    let color = board.turn;

    // 1. Mandatory bar re-entry.
    if board.bar_count(color) > 0 {
        let target = BackgammonBoard::bar_entry_point(color, die);
        if !board.is_blocked_for(target, color) {
            out.push(BackgammonStep {
                from: BAR_POINT,
                to: target,
                die,
                is_hit: board.is_opponent_blot(target, color),
            });
        }
        return out;
    }

    let can_bear_off = board.can_bear_off(color);

    // 2. Normal point-to-point moves and bearing off.
    for point in 1_u8..=24 {
        if board.count_at(point, color) == 0 {
            continue;
        }
        let dist = BackgammonBoard::distance_to_off(color, point);
        if dist > die {
            // Normal move stays on the board.
            let target = match color {
                BackgammonColor::White => point - die,
                BackgammonColor::Black => point + die,
            };
            if !board.is_blocked_for(target, color) {
                out.push(BackgammonStep {
                    from: point,
                    to: target,
                    die,
                    is_hit: board.is_opponent_blot(target, color),
                });
            }
        } else if can_bear_off {
            if dist == die {
                // Exact bear-off is always legal when all checkers are home.
                out.push(BackgammonStep {
                    from: point,
                    to: BEAR_OFF_POINT,
                    die,
                    is_hit: false,
                });
            } else {
                // Over-roll bear-off (`die > dist`): legal ONLY if no checker sits on a
                // higher-distance point in the home board.
                let has_higher = match color {
                    BackgammonColor::White => {
                        ((point + 1)..=6).any(|p| board.count_at(p, BackgammonColor::White) > 0)
                    }
                    BackgammonColor::Black => {
                        (19..point).any(|p| board.count_at(p, BackgammonColor::Black) > 0)
                    }
                };
                if !has_higher {
                    out.push(BackgammonStep {
                        from: point,
                        to: BEAR_OFF_POINT,
                        die,
                        is_hit: false,
                    });
                }
            }
        }
    }

    out
}

/// Applies one already-validated [`BackgammonStep`] to `board` without flipping `board.turn`.
#[must_use]
pub fn apply_step_to_board(board: &BackgammonBoard, step: BackgammonStep) -> BackgammonBoard {
    let mut next = *board;
    let color = board.turn;
    let opp = color.opponent();

    // Remove checker from origin.
    if step.from == BAR_POINT {
        let bar_slot = next.bar_count_mut(color);
        *bar_slot = bar_slot.saturating_sub(1);
    } else {
        let cur = next.count_at(step.from, color);
        next.set_point(step.from, color, cur.saturating_sub(1));
    }

    // Place checker at destination.
    if step.to == BEAR_OFF_POINT {
        let off_slot = next.off_count_mut(color);
        *off_slot = off_slot.saturating_add(1);
    } else {
        if next.count_at(step.to, opp) == 1 {
            // Hit opponent's blot!
            next.set_point(step.to, opp, 0);
            let opp_bar = next.bar_count_mut(opp);
            *opp_bar = opp_bar.saturating_add(1);
        }
        let cur = next.count_at(step.to, color);
        next.set_point(step.to, color, cur.saturating_add(1));
    }

    next
}

/// Returns the maximum number of dice playable from `board` given `remaining_dice`,
/// stopping immediately if all 15 checkers are borne off.
fn max_playable_count(board: &BackgammonBoard, remaining_dice: &[u8]) -> usize {
    if remaining_dice.is_empty() || board.off_count(board.turn) >= CHECKERS_PER_PLAYER {
        return 0;
    }

    let mut best = 0_usize;
    let mut tried_dice = [false; 7];

    for (idx, &die) in remaining_dice.iter().enumerate() {
        let die_idx = usize::from(die);
        if die_idx == 0 || die_idx > 6 {
            continue;
        }
        if tried_dice.get(die_idx).copied().unwrap_or(true) {
            continue;
        }
        if let Some(slot) = tried_dice.get_mut(die_idx) {
            *slot = true;
        }

        let steps = generate_single_steps(board, die);
        if steps.is_empty() {
            continue;
        }

        let mut next_dice = Vec::with_capacity(remaining_dice.len().saturating_sub(1));
        for (j, &d) in remaining_dice.iter().enumerate() {
            if j != idx {
                next_dice.push(d);
            }
        }

        for step in steps {
            let next_board = apply_step_to_board(board, step);
            let sub = 1 + max_playable_count(&next_board, &next_dice);
            if sub > best {
                best = sub;
                // Early exit if we already proved all remaining dice can be played.
                if best == remaining_dice.len() {
                    return best;
                }
            }
        }
    }

    best
}

/// Computes the exact set of legal next single steps after applying `pending_steps`
/// from `start_board` with rolled `dice`.
///
/// Enforces:
/// 1. Mandatory bar re-entry.
/// 2. Using the maximum number of dice legally possible (or bearing off the final checker).
/// 3. For non-doubles, if only one die can be played, forcing the higher die.
#[must_use]
pub fn legal_next_steps(
    start_board: &BackgammonBoard,
    dice: [u8; 2],
    pending_steps: &[BackgammonStep],
) -> Vec<BackgammonStep> {
    let mut remaining = expand_dice(dice);
    let mut current = *start_board;

    // Replay already-staged pending steps and remove consumed dice.
    for &step in pending_steps {
        let Some(pos) = remaining.iter().position(|&d| d == step.die) else {
            return Vec::new();
        };
        let valid_now = generate_single_steps(&current, step.die);
        if !valid_now.contains(&step) {
            return Vec::new();
        }
        remaining.remove(pos);
        current = apply_step_to_board(&current, step);
        if current.off_count(current.turn) >= CHECKERS_PER_PLAYER {
            return Vec::new();
        }
    }

    if remaining.is_empty() {
        return Vec::new();
    }

    let max_from_here = max_playable_count(&current, &remaining);
    if max_from_here == 0 {
        return Vec::new();
    }

    // Standard higher-die rule: at the start of a non-double turn, if only 1 of the 2
    // distinct dice can be played, the player MUST play the higher die (if playable).
    let forced_die: Option<u8> =
        if pending_steps.is_empty() && dice[0] != dice[1] && max_from_here == 1 {
            let high = dice[0].max(dice[1]);
            if generate_single_steps(&current, high).is_empty() {
                None
            } else {
                Some(high)
            }
        } else {
            None
        };

    let mut legal = Vec::new();
    let mut tried_dice = [false; 7];

    for (idx, &die) in remaining.iter().enumerate() {
        if let Some(req) = forced_die
            && die != req
        {
            continue;
        }
        let die_idx = usize::from(die);
        if die_idx == 0 || die_idx > 6 {
            continue;
        }
        if tried_dice.get(die_idx).copied().unwrap_or(true) {
            continue;
        }
        if let Some(slot) = tried_dice.get_mut(die_idx) {
            *slot = true;
        }

        let mut next_dice = Vec::with_capacity(remaining.len().saturating_sub(1));
        for (j, &d) in remaining.iter().enumerate() {
            if j != idx {
                next_dice.push(d);
            }
        }

        for step in generate_single_steps(&current, die) {
            let next_board = apply_step_to_board(&current, step);
            let wins_immediately = next_board.off_count(next_board.turn) >= CHECKERS_PER_PLAYER;
            if wins_immediately || 1 + max_playable_count(&next_board, &next_dice) == max_from_here
            {
                legal.push(step);
            }
        }
    }

    // Deduplicate identical (from, to, die) tuples while preserving deterministic order.
    let mut deduped = Vec::with_capacity(legal.len());
    for step in legal {
        if !deduped.contains(&step) {
            deduped.push(step);
        }
    }
    deduped
}

/// Returns `true` if `pending_steps` constitutes a complete, valid full turn
/// from `start_board` with rolled `dice`.
#[must_use]
pub fn is_valid_complete_turn(
    start_board: &BackgammonBoard,
    dice: [u8; 2],
    steps: &[BackgammonStep],
) -> bool {
    // Validate each step sequentially against `legal_next_steps`.
    for i in 0..steps.len() {
        let Some(&step) = steps.get(i) else {
            return false;
        };
        let prefix = steps.get(..i).unwrap_or(&[]);
        let allowed = legal_next_steps(start_board, dice, prefix);
        if !allowed.contains(&step) {
            return false;
        }
    }
    // Turn is complete iff no further legal steps remain.
    legal_next_steps(start_board, dice, steps).is_empty()
}

/// Generates all legal full turns from `board` with `dice`, deduplicated by
/// resulting board position (ideal for AI search and move analysis).
#[must_use]
pub fn generate_unique_turns(
    board: &BackgammonBoard,
    dice: [u8; 2],
) -> Vec<(BackgammonTurn, BackgammonBoard)> {
    let mut results: Vec<(BackgammonTurn, BackgammonBoard)> = Vec::new();
    let mut seen_boards: HashSet<BackgammonBoard> = HashSet::new();
    let mut current_steps: Vec<BackgammonStep> = Vec::new();

    collect_unique_turns_dfs(
        board,
        board,
        dice,
        &mut current_steps,
        &mut seen_boards,
        &mut results,
    );

    results
}

fn collect_unique_turns_dfs(
    start_board: &BackgammonBoard,
    cur_board: &BackgammonBoard,
    dice: [u8; 2],
    pending: &mut Vec<BackgammonStep>,
    seen_boards: &mut HashSet<BackgammonBoard>,
    results: &mut Vec<(BackgammonTurn, BackgammonBoard)>,
) {
    let next_steps = legal_next_steps(start_board, dice, pending);
    if next_steps.is_empty() {
        if !pending.is_empty() && seen_boards.insert(*cur_board) {
            results.push((
                BackgammonTurn {
                    steps: pending.clone(),
                },
                *cur_board,
            ));
        }
        return;
    }

    // For doubles, avoid symmetric duplicate exploration by skipping steps whose
    // `from` point is strictly larger than the previous step's `from` ONLY when
    // no hit/bar interaction requires reordering? Actually, `seen_boards` at leaves
    // plus pruning duplicate `(depth, board)` states is 100% exact and avoids any
    // subtle ordering bugs with hitting/entering!
    let mut visited_at_step: HashSet<BackgammonBoard> = HashSet::new();
    for step in next_steps {
        let next_board = apply_step_to_board(cur_board, step);
        if !visited_at_step.insert(next_board) {
            continue;
        }
        pending.push(step);
        collect_unique_turns_dfs(
            start_board,
            &next_board,
            dice,
            pending,
            seen_boards,
            results,
        );
        pending.pop();
    }
}

/// Determines the win type (`Single`, `Gammon`, or `Backgammon`) once `winner`
/// has borne off all 15 checkers.
#[must_use]
pub fn classify_bear_off_win(
    board: &BackgammonBoard,
    winner: BackgammonColor,
) -> BackgammonWinReason {
    let loser = winner.opponent();
    if board.off_count(loser) > 0 {
        BackgammonWinReason::Single
    } else if board.has_checker_in_opponent_home_or_bar(loser) {
        BackgammonWinReason::Backgammon
    } else {
        BackgammonWinReason::Gammon
    }
}

/// Complete authoritative Backgammon match state machine.
#[derive(Debug, Clone)]
pub struct BackgammonMatch {
    /// Current board position.
    pub board: BackgammonBoard,
    /// Active dice for the current turn (`[1..=6, 1..=6]`).
    pub dice: [u8; 2],
    /// Deterministic PRNG used to generate dice rolls.
    rng: SplitMix64,
    /// Color assigned to `[Seat::One, Seat::Two]` (alternates on rematch).
    pub seat_colors: [BackgammonColor; 2],
    /// Monotonic turn counter (starts at 1).
    pub turn_number: u32,
    /// Number of human/bot turns actually played (for High Score activity gating).
    pub played_turns: u32,
    /// Move log in classic Backgammon notation.
    pub moves: Vec<String>,
    /// Steps executed on the most recent turn (for UI animation/highlighting).
    pub last_turn_steps: Vec<BackgammonStep>,
    /// Optional status note if the previous roll was auto-passed (blocked).
    pub last_pass_note: Option<String>,
    /// Active clock settings.
    pub settings: BackgammonSettings,
    /// Remaining milliseconds per seat (`[Seat::One, Seat::Two]`).
    pub clocks_ms: [u32; 2],
    /// Remaining milliseconds for the active turn in `Move` clock mode.
    pub turn_ms_left: u32,
    /// Seat that currently has an unanswered draw offer pending.
    pub draw_offered_by: Option<Seat>,
    /// Terminal outcome, or `None` while in progress.
    pub outcome: Option<BackgammonOutcome>,
}

impl BackgammonMatch {
    /// Creates a new Backgammon match with `settings`, deterministic `seed`,
    /// and `seat_one_color` assigned to `Seat::One`.
    #[must_use]
    pub fn new(settings: BackgammonSettings, seed: u64, seat_one_color: BackgammonColor) -> Self {
        let mut rng = SplitMix64::new(seed);
        let seat_colors = [seat_one_color, seat_one_color.opponent()];
        // Opening roll is guaranteed non-doubles (standard Backgammon opening).
        let dice = roll_opening_dice(&mut rng);
        let game_ms = settings.game_minutes.saturating_mul(60_000);
        let turn_ms = settings.move_timer_secs.saturating_mul(1_000);
        Self {
            board: BackgammonBoard::starting(seat_one_color),
            dice,
            rng,
            seat_colors,
            turn_number: 1,
            played_turns: 0,
            moves: Vec::new(),
            last_turn_steps: Vec::new(),
            last_pass_note: None,
            settings,
            clocks_ms: [game_ms, game_ms],
            turn_ms_left: turn_ms,
            draw_offered_by: None,
            outcome: None,
        }
    }

    /// Returns the seat whose turn it currently is.
    #[must_use]
    pub fn active_seat(&self) -> Seat {
        if self.seat_colors[0] == self.board.turn {
            Seat::One
        } else {
            Seat::Two
        }
    }

    /// Returns the color assigned to `seat`.
    #[must_use]
    pub const fn color_for_seat(&self, seat: Seat) -> BackgammonColor {
        match seat {
            Seat::One => self.seat_colors[0],
            Seat::Two => self.seat_colors[1],
        }
    }

    /// Returns the seat assigned to `color`.
    #[must_use]
    pub fn seat_for_color(&self, color: BackgammonColor) -> Seat {
        if self.seat_colors[0] == color {
            Seat::One
        } else {
            Seat::Two
        }
    }

    /// Returns the legal first steps from the current board and dice.
    #[must_use]
    pub fn legal_first_steps(&self) -> Vec<BackgammonStep> {
        if self.outcome.is_some() {
            return Vec::new();
        }
        legal_next_steps(&self.board, self.dice, &[])
    }

    /// Advances the active player's clock by `dt_ms` milliseconds.
    /// Returns `Some(outcome)` if a timeout occurred.
    pub fn tick_clock(&mut self, dt_ms: u32) -> Option<BackgammonOutcome> {
        if self.outcome.is_some() || dt_ms == 0 {
            return None;
        }
        let active_seat = self.active_seat();
        let timed_out = match self.settings.clock_mode {
            BackgammonClockMode::Unlimited => false,
            BackgammonClockMode::Move => {
                self.turn_ms_left = self.turn_ms_left.saturating_sub(dt_ms);
                self.turn_ms_left == 0
            }
            BackgammonClockMode::Game => {
                let clock = match active_seat {
                    Seat::One => &mut self.clocks_ms[0],
                    Seat::Two => &mut self.clocks_ms[1],
                };
                *clock = clock.saturating_sub(dt_ms);
                *clock == 0
            }
        };
        if timed_out {
            let winner_seat = active_seat.opponent();
            let winner = self.color_for_seat(winner_seat);
            let outcome = BackgammonOutcome::Win {
                winner,
                winner_seat,
                reason: BackgammonWinReason::Timeout,
            };
            self.outcome = Some(outcome);
            self.draw_offered_by = None;
            return Some(outcome);
        }
        None
    }

    /// Applies an atomic turn (`steps`) for the active side after verifying `expected_turn`
    /// and Backgammon rules.
    ///
    /// # Errors
    /// Returns [`BackgammonRuleError`] if the match is over, `expected_turn` is stale,
    /// or `steps` is illegal/incomplete.
    pub fn submit_turn(
        &mut self,
        expected_turn: u32,
        steps: &[BackgammonStep],
    ) -> Result<(), BackgammonRuleError> {
        if self.outcome.is_some() {
            return Err(BackgammonRuleError::MatchFinished);
        }
        if expected_turn != self.turn_number {
            return Err(BackgammonRuleError::StaleTurn);
        }
        if !is_valid_complete_turn(&self.board, self.dice, steps) {
            return Err(BackgammonRuleError::IllegalTurn);
        }

        let mover = self.board.turn;
        let mut next_board = self.board;
        for &step in steps {
            next_board = apply_step_to_board(&next_board, step);
        }

        let turn_record = BackgammonTurn {
            steps: steps.to_vec(),
        };
        self.moves.push(turn_record.format_log(mover, self.dice));
        self.last_turn_steps = steps.to_vec();
        self.last_pass_note = None;
        self.draw_offered_by = None;
        self.played_turns = self.played_turns.saturating_add(1);

        // Check immediate bear-off victory.
        if next_board.off_count(mover) >= CHECKERS_PER_PLAYER {
            self.board = next_board;
            let reason = classify_bear_off_win(&self.board, mover);
            let winner_seat = self.seat_for_color(mover);
            self.outcome = Some(BackgammonOutcome::Win {
                winner: mover,
                winner_seat,
                reason,
            });
            return Ok(());
        }

        // Advance to opponent and roll fresh dice, auto-passing any completely blocked rolls.
        next_board.turn = mover.opponent();
        self.board = next_board;
        self.turn_number = self.turn_number.saturating_add(1);
        self.turn_ms_left = self.settings.move_timer_secs.saturating_mul(1_000);
        self.roll_until_playable();
        Ok(())
    }

    /// Rolls fresh dice for `self.board.turn`, auto-passing and logging any roll
    /// that has zero legal moves (up to `MAX_CONSECUTIVE_BLOCKED_ROLLS`).
    fn roll_until_playable(&mut self) {
        let mut blocked_notes: Vec<String> = Vec::new();
        for _ in 0..MAX_CONSECUTIVE_BLOCKED_ROLLS {
            let dice = roll_two_dice(&mut self.rng);
            self.dice = dice;
            if !legal_next_steps(&self.board, dice, &[]).is_empty() {
                if !blocked_notes.is_empty() {
                    self.last_pass_note = Some(blocked_notes.join(" · "));
                }
                return;
            }
            let blocked_color = self.board.turn;
            let note = format!(
                "{} {}-{}: blocked",
                blocked_color.short_label(),
                dice[0],
                dice[1]
            );
            self.moves.push(note.clone());
            blocked_notes.push(note);
            self.board.turn = blocked_color.opponent();
            self.turn_number = self.turn_number.saturating_add(1);
        }

        // Extremely rare mutual 6-prime deadlock: end cleanly in a draw.
        self.outcome = Some(BackgammonOutcome::Draw {
            reason: BackgammonDrawReason::Deadlock,
        });
    }

    /// Resigns the match on behalf of `seat`.
    pub fn resign(&mut self, seat: Seat) -> Option<BackgammonOutcome> {
        if self.outcome.is_some() {
            return None;
        }
        let winner_seat = seat.opponent();
        let winner = self.color_for_seat(winner_seat);
        let outcome = BackgammonOutcome::Win {
            winner,
            winner_seat,
            reason: BackgammonWinReason::Resign,
        };
        self.outcome = Some(outcome);
        self.draw_offered_by = None;
        Some(outcome)
    }

    /// Records a draw offer from `seat`.
    pub fn offer_draw(&mut self, seat: Seat) -> bool {
        if self.outcome.is_some() || self.draw_offered_by.is_some() {
            return false;
        }
        self.draw_offered_by = Some(seat);
        true
    }

    /// Answers a pending draw offer from `responder`.
    pub fn answer_draw(&mut self, responder: Seat, accept: bool) -> Option<BackgammonOutcome> {
        if self.outcome.is_some() {
            return None;
        }
        let offerer = self.draw_offered_by?;
        if offerer == responder {
            return None;
        }
        self.draw_offered_by = None;
        if accept {
            let outcome = BackgammonOutcome::Draw {
                reason: BackgammonDrawReason::Agreement,
            };
            self.outcome = Some(outcome);
            Some(outcome)
        } else {
            None
        }
    }
}

/// Rolls two fair 6-sided dice using `rng`.
fn roll_two_dice(rng: &mut SplitMix64) -> [u8; 2] {
    let d1 = u8::try_from((rng.next_u64() % 6) + 1).unwrap_or(1);
    let d2 = u8::try_from((rng.next_u64() % 6) + 1).unwrap_or(1);
    [d1, d2]
}

/// Rolls an opening pair of dice guaranteed to be distinct (`d1 != d2`).
fn roll_opening_dice(rng: &mut SplitMix64) -> [u8; 2] {
    loop {
        let [d1, d2] = roll_two_dice(rng);
        if d1 != d2 {
            return [d1, d2];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_roll_is_never_doubles_and_has_legal_moves() {
        for seed in 1_u64..=40 {
            let m =
                BackgammonMatch::new(BackgammonSettings::default(), seed, BackgammonColor::White);
            assert_ne!(m.dice[0], m.dice[1]);
            assert_ne!(m.legal_first_steps().len(), 0);
        }
    }

    #[test]
    fn bar_reentry_is_mandatory_and_can_hit_blot() {
        let mut b = BackgammonBoard::empty(BackgammonColor::White);
        b.bar[0] = 1; // White on bar
        b.set_point(10, BackgammonColor::White, 14);
        // Black holds 24 (blocked) and has a blot on 22
        b.set_point(24, BackgammonColor::Black, 2);
        b.set_point(22, BackgammonColor::Black, 1);
        b.set_point(1, BackgammonColor::Black, 12);

        // Roll 1-3: 1 -> point 24 (blocked!), 3 -> point 22 (hits blot!).
        let first = legal_next_steps(&b, [1, 3], &[]);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].from, BAR_POINT);
        assert_eq!(first[0].to, 22);
        assert_eq!(first[0].die, 3);
        assert!(first[0].is_hit);

        // After entering on 22, White can use the remaining 1 on 22->21 or 10->9!
        let second = legal_next_steps(&b, [1, 3], &first);
        assert!(
            second
                .iter()
                .any(|s| s.from == 22 && s.to == 21 && s.die == 1)
        );
        assert!(
            second
                .iter()
                .any(|s| s.from == 10 && s.to == 9 && s.die == 1)
        );
    }

    #[test]
    fn higher_die_rule_is_enforced_when_only_one_die_playable() {
        // White has 1 checker on point 10; points 4 and 6 are open,
        // but point 1 is blocked (so 10->6->1 and 10->4->1 cannot play both 4 and 6... wait:
        // 10 - 6 = 4, 4 - 4 = 0 (not home so can't bear off).
        // Let's make point 10 -> 7 (die 3) and point 10 -> 5 (die 5), while point 2 is blocked by Black!
        // Then from 10 with [3, 5]: 10->7 (3) then 7->2 (blocked!), OR 10->5 (5) then 5->2 (blocked!).
        // Only ONE die can be played -> MUST play the higher die (5)!
        let mut b = BackgammonBoard::empty(BackgammonColor::White);
        b.set_point(10, BackgammonColor::White, 1);
        b.off[0] = 14;
        b.set_point(2, BackgammonColor::Black, 2);
        b.set_point(20, BackgammonColor::Black, 13);

        let steps = legal_next_steps(&b, [3, 5], &[]);
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].die, 5);
        assert_eq!(steps[0].from, 10);
        assert_eq!(steps[0].to, 5);
    }

    #[test]
    fn max_dice_rule_forbids_dead_end_first_step() {
        // White has 1 checker on point 10; point 5 is open, point 7 is open, point 2 is open,
        // wait: suppose White has 1 checker on point 10 and 1 checker on point 4.
        // Dice [3, 5]. Point 7 is BLOCKED by Black, point 5 is OPEN, point 2 is OPEN.
        // Wait: if White plays 4->1 (die 3) first, can White still play 10->5 (die 5)? Yes (2 dice).
        // Instead, put single White checker on point 10; Black blocks point 7 (so die 3 can't move first),
        // point 5 is open (die 5 -> 5), and point 2 is open (die 3 -> 2). That's obvious.
        // Better test: White has 1 checker on point 8 and 1 checker on point 6.
        // Dice [2, 4]. Black blocks point 4 and point 2, leaving point 6 and point 4? Wait:
        // White checkers on 10 and 7. Dice [3, 4].
        // Black blocks point 3 and point 6.
        // - If White plays 7->4 (die 3), remaining die 4 has NO move (10->6 blocked, 4->0 not home). Only 1 die used!
        // - If White plays 10->7 (die 3) is open! Then 7->3 blocked. Still 1 die.
        // Better: White has 1 checker on 10, 1 on 5. Black blocks point 2 and point 6. Dice [3, 4].
        // - Play 5->2 (blocked).
        // - Play 10->7 (3) then 7->3 (4) -> 2 dice used!
        // - Play 5->1 (4) then 10->7 (3) -> 2 dice used!
        // What if White has 1 checker on 10 (only checker). Black blocks 6 (10-4) and opens 7 (10-3) and 3 (7-4).
        // Plus White has a checker on 5, and point 1 is OPEN, point 2 is BLOCKED.
        // Actually simplest dead-end:
        // White has 1 checker on 8, 1 on 5. Black blocks 4, 2, 1. Point 5 is open? No, 8->5 (3) then 5->1 (blocked).
        // Let's make 1 checker on 12, 1 on 9. Black blocks 6, 4. Dice [3, 5]:
        // - 9->6 blocked, 12->7 (5) then 7->4 blocked (1 die).
        // - 12->9 (3) then 9->4 blocked (1 die).
        // Make 1 checker on 12, 1 on 8. Black blocks 7, 5, 4. Point 9 and 3 are open. Dice [3, 5]:
        // - 8->5 blocked, 8->3 (5) -> then 12->9 (3) (2 dice!).
        // - 12->7 blocked.
        // Now put 1 checker on 10, 1 on 6. Black blocks 7, 3. Dice [3, 4]:
        // - If White plays 10->6 (4), then 6->3 is blocked -> ONLY 1 die!
        // - If White plays 6->3 blocked... wait: make point 2 OPEN, point 3 BLOCKED, point 7 BLOCKED, point 6 OPEN.
        //   White on 10 and 6, Dice [4, 3]:
        //   - 10->6 (4): left with 6s and die 3 -> 6->3 BLOCKED! (only 1 die played)
        //   - 6->2 (4): left with 10 and die 3 -> 10->7 BLOCKED!
        //   Make point 9 OPEN, point 5 BLOCKED, point 6 OPEN. White on 10 and 9. Dice [1, 4]:
        //   - 10->9 (1), then 9->5 BLOCKED (only 1 die!)
        //   - 10->6 (4), then 6->5 BLOCKED (only 1 die!)
        //   - Wait: 9->8 (1) and 10->6 (4) -> 2 dice!
        //   Check that 10->9 (1) is FORBIDDEN when 9->5 is blocked AND 10->6 (4) is playable!
        //   Let's check: White on 10 (1 checker) and 9 (1 checker), off = 13.
        //   Black blocks point 5 and point 8? No, leave 8 open so 9->8 (1) works.
        //   Wait: if White plays 10->9 (1), then with die 4: 9->5 is BLOCKED -> only 1 die!
        //   Whereas if White plays 10->6 (4), then 9->8 (1) works -> 2 dice!
        //   Therefore 10->9 (1) MUST NOT be in `legal_next_steps`!
        let mut b = BackgammonBoard::empty(BackgammonColor::White);
        b.set_point(10, BackgammonColor::White, 1);
        b.set_point(9, BackgammonColor::White, 1);
        b.off[0] = 13;
        b.set_point(5, BackgammonColor::Black, 2); // blocks 9->5 and 6->5
        b.set_point(20, BackgammonColor::Black, 13);

        let first = legal_next_steps(&b, [1, 4], &[]);
        // 10->9 (die 1) would prevent playing die 4, so it MUST be excluded!
        assert!(
            !first
                .iter()
                .any(|s| s.from == 10 && s.to == 9 && s.die == 1)
        );
        // 10->6 (die 4) and 9->8 (die 1) both allow playing both dice.
        assert!(
            first
                .iter()
                .any(|s| s.from == 10 && s.to == 6 && s.die == 4)
        );
        assert!(first.iter().any(|s| s.from == 9 && s.to == 8 && s.die == 1));
    }

    #[test]
    fn bear_off_exact_and_over_roll_rules() {
        let mut b = BackgammonBoard::empty(BackgammonColor::White);
        b.set_point(4, BackgammonColor::White, 1);
        b.set_point(2, BackgammonColor::White, 1);
        b.off[0] = 13;
        b.set_point(24, BackgammonColor::Black, 15);

        // With die 6: point 4 can bear off (no checker on 5 or 6), point 2 CANNOT bear off!
        let s6 = generate_single_steps(&b, 6);
        assert_eq!(s6.len(), 1);
        assert_eq!(s6[0].from, 4);
        assert_eq!(s6[0].to, BEAR_OFF_POINT);

        // With die 2: point 2 bears off exact, and point 4 can also move 4->2.
        let s2 = generate_single_steps(&b, 2);
        assert!(s2.iter().any(|s| s.from == 2 && s.to == BEAR_OFF_POINT));
        assert!(s2.iter().any(|s| s.from == 4 && s.to == 2));
    }

    #[test]
    fn doubles_allow_four_steps_and_early_win_on_last_checker() {
        let mut b = BackgammonBoard::empty(BackgammonColor::White);
        b.set_point(3, BackgammonColor::White, 2);
        b.off[0] = 13;
        b.set_point(20, BackgammonColor::Black, 15);

        // Rolling 3-3 with only 2 checkers left: 2 steps win immediately!
        let step1 = BackgammonStep {
            from: 3,
            to: BEAR_OFF_POINT,
            die: 3,
            is_hit: false,
        };
        assert!(is_valid_complete_turn(&b, [3, 3], &[step1, step1]));
        let after = apply_step_to_board(&apply_step_to_board(&b, step1), step1);
        assert_eq!(after.off_count(BackgammonColor::White), 15);
        assert_eq!(
            classify_bear_off_win(&after, BackgammonColor::White),
            BackgammonWinReason::Gammon
        );
    }

    #[test]
    fn classify_single_gammon_and_backgammon() {
        let mut b = BackgammonBoard::empty(BackgammonColor::White);
        b.off[0] = 15;
        b.set_point(2, BackgammonColor::Black, 1); // Black still in White's home board!
        b.set_point(20, BackgammonColor::Black, 14);
        assert_eq!(
            classify_bear_off_win(&b, BackgammonColor::White),
            BackgammonWinReason::Backgammon
        );

        b.set_point(2, BackgammonColor::Black, 0);
        b.off[1] = 1;
        assert_eq!(
            classify_bear_off_win(&b, BackgammonColor::White),
            BackgammonWinReason::Single
        );
    }
}
