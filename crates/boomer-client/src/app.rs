//! Client application state machine projecting `ViewModel` snapshots for the DOM/Three.js shell.

use boomer_domain::backgammon::{
    BackgammonBoard, BackgammonColor, BackgammonStep, apply_step_to_board, expand_dice,
    legal_next_steps,
};
use boomer_domain::math::{Vec2, clamp};
use boomer_domain::pool::constants::{
    BALL_DIAMETER, BALL_RADIUS, HEAD_STRING_X, TABLE_HEIGHT, TABLE_WIDTH,
};
use boomer_domain::pool::{compute_aim_preview, simulate_shot};
use boomer_protocol::{
    BackgammonColorDto, BackgammonSettingsDto, BackgammonStateDto, BackgammonStepDto,
    CheckersClockModeDto, CheckersSettingsDto, CheckersStateDto, ChessColorDto, ChessSettingsDto,
    ChessStateDto, ClientMessage, ErrorCode, GameKindDto, LocalModeDto, PROTOCOL_VERSION,
    PoolSettingsDto, PoolShotDto, PoolStateDto, SeatDto, ServerMessage, SessionKindDto,
};
use serde::{Deserialize, Serialize};

use crate::animation::{POOL_FRAME_LEN, PoolAnimationBuffer, SoundCue};
use crate::mapping::{
    aim_aid_from_dto, backgammon_color_from_dto, backgammon_step_from_dto, backgammon_step_to_dto,
    pool_balls_from_dto, pool_shot_from_dto,
};
use crate::ports::{GameTransport, TransportError};

/// Discrete UI inputs sent from the thin TypeScript layer into WASM.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UiInput {
    /// Start an offline game session from the home picker.
    StartLocalGame {
        /// Selected game.
        game: GameKindDto,
        /// Selected offline mode.
        mode: LocalModeDto,
    },
    /// Exit the current game shell back to the home picker.
    ReturnHome,
    /// Toggle WCAG high-contrast theme.
    ToggleHighContrast,
    /// Switch UI language (`"en"` or `"de"`).
    SetLanguage {
        /// Two-letter language code.
        lang: String,
    },
    /// Click or keyboard-select a Checkers dark square (`1..=32`).
    CheckersSelectSquare {
        /// Standard `1..=32` dark-square notation.
        square: u8,
    },
    /// Drag-and-drop a Checkers piece from `from` to `to` (`1..=32`).
    CheckersDragMove {
        /// Starting dark square (`1..=32`).
        from: u8,
        /// Target dark square (`1..=32`).
        to: u8,
    },
    /// Clear the active Checkers piece/path selection.
    CheckersClearSelection,
    /// Flip the Checkers board perspective vertically.
    CheckersFlipBoard,
    /// Toggle display of standard `1..=32` square numbers on the Checkers board.
    CheckersToggleSquareNumbers,
    /// Update Checkers clock settings (starts a fresh game with the new clock).
    CheckersSetClock {
        /// Updated clock configuration.
        settings: CheckersSettingsDto,
    },
    /// Click or keyboard-select a Chess square (`0 = a1` .. `63 = h8`).
    ChessSelectSquare {
        /// Board square index (`0..64`).
        square: u8,
    },
    /// Drag-and-drop a Chess piece from `from` to `to` (`0..64`).
    ChessDragMove {
        /// Origin square index (`0..64`).
        from: u8,
        /// Target square index (`0..64`).
        to: u8,
    },
    /// Complete a pending pawn promotion (`"q"`, `"r"`, `"b"`, or `"n"`).
    ChessPromote {
        /// Promotion piece letter (`"q"`, `"r"`, `"b"`, or `"n"`).
        piece: String,
    },
    /// Clear the active Chess square selection and any pending promotion picker.
    ChessClearSelection,
    /// Flip the Chess board perspective vertically.
    ChessFlipBoard,
    /// Toggle algebraic `a-h / 1-8` coordinate labels on the Chess board.
    ChessToggleCoords,
    /// Update Chess clock settings (starts a fresh game with the new clock).
    ChessSetClock {
        /// Updated clock configuration.
        settings: ChessSettingsDto,
    },
    /// Apply a move chosen by the Stockfish Web Worker in offline single-player mode.
    /// An empty `uci` string triggers the built-in Rust fallback AI.
    ChessApplyBotMove {
        /// UCI move string (e.g. `"e7e5"`, `"e7e8q"`), or `""` for fallback.
        uci: String,
    },
    /// Click or select a Backgammon point (`1..=24`, `25` = bar, `0` = bear-off tray).
    BackgammonSelectPoint {
        /// Point index (`0..=25`).
        point: u8,
    },
    /// Drag a checker directly from `from` (`1..=24` or `25`) to `to` (`1..=24` or `0`).
    BackgammonDragStep {
        /// Origin point (`1..=24` or `25`).
        from: u8,
        /// Destination point (`1..=24` or `0`).
        to: u8,
    },
    /// Double-click / quick-move a checker on `point` using the highest legal remaining die.
    BackgammonQuickStep {
        /// Origin point (`1..=24` or `25`).
        point: u8,
    },
    /// Undo the most recently staged Backgammon step this turn.
    BackgammonUndoStep,
    /// Clear all staged Backgammon steps this turn.
    BackgammonUndoAll,
    /// Confirm and submit the completed staged Backgammon turn.
    BackgammonConfirmTurn,
    /// Clear Backgammon point selection without undoing staged steps.
    BackgammonClearSelection,
    /// Flip the Backgammon board perspective (White home bottom-right vs Black home bottom-right).
    BackgammonFlipBoard,
    /// Toggle `1..=24` point number labels along the rails.
    BackgammonToggleNumbers,
    /// Update Backgammon clock settings (starts a fresh game with the new clock).
    BackgammonSetClock {
        /// Updated clock configuration.
        settings: BackgammonSettingsDto,
    },
    /// Update live Pool cue aim angle (radians).
    PoolSetAim {
        /// Aim angle in radians.
        angle: f64,
    },
    /// Update live Pool shot power (`[0.02, 1.0]`).
    PoolSetPower {
        /// Normalized shot power.
        power: f64,
    },
    /// Update live Pool English spin (`[-1.0, 1.0]`).
    PoolSetSpin {
        /// Side English (`-1` left, `+1` right).
        spin_x: f64,
        /// Top/Back spin (`+1` follow, `-1` draw).
        spin_y: f64,
    },
    /// Select a called pocket (`0..6`) for 8-ball call-pocket mode.
    PoolCallPocket {
        /// Pocket index (`0..6`).
        pocket: u8,
    },
    /// Live preview of cue-ball drag position during ball-in-hand.
    PoolPreviewCue {
        /// Candidate X in metres.
        x: f64,
        /// Candidate Y in metres.
        y: f64,
    },
    /// Commit cue-ball placement during ball-in-hand.
    PoolPlaceCue {
        /// Target X in metres.
        x: f64,
        /// Target Y in metres.
        y: f64,
    },
    /// Clear temporary ball-in-hand drag preview.
    PoolCancelCuePreview,
    /// Execute the current aimed Pool shot.
    PoolShoot,
    /// Update Pool table settings (aim aid, call-8, ball-in-hand, timer).
    PoolSetSettings {
        /// Updated Pool settings.
        settings: PoolSettingsDto,
    },
    /// Re-rack table in Free Practice mode.
    PoolRerack,
    /// Resign the active match.
    Resign,
    /// Offer a draw (Checkers).
    OfferDraw,
    /// Answer a pending draw offer (Checkers).
    AnswerDraw {
        /// `true` to accept, `false` to decline.
        accept: bool,
    },
    /// Request a rematch (alternates colors/breaker).
    Rematch,
}

/// Interactive Checkers UI projection derived strictly in Rust.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckersView {
    /// Authoritative game snapshot from the transport.
    pub state: CheckersStateDto,
    /// Currently selected starting square and intermediate multi-jump hops (`1..=32`).
    pub selected_path: Vec<u8>,
    /// Dark squares (`1..=32`) whose pieces may legally move this turn.
    pub selectable_squares: Vec<u8>,
    /// Legal next-step or unambiguous final destination squares (`1..=32`) for `selected_path`.
    pub highlighted_targets: Vec<u8>,
    /// Whether the board is rendered flipped (White on top, Black on bottom).
    pub flipped: bool,
    /// Whether standard `1..=32` square numbers are overlaid on dark squares.
    pub show_square_numbers: bool,
}

/// Pending Chess pawn promotion awaiting user piece choice (`q`, `r`, `b`, or `n`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChessPendingPromotion {
    /// Origin pawn square (`0..64`).
    pub from: u8,
    /// Destination promotion square (`0..64`).
    pub to: u8,
}

/// Interactive Chess UI projection derived strictly in Rust.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChessView {
    /// Authoritative game snapshot from the transport.
    pub state: ChessStateDto,
    /// Currently selected square (`0 = a1` .. `63 = h8`), if any.
    pub selected_square: Option<u8>,
    /// Squares (`0..64`) whose pieces may legally move this turn.
    pub selectable_squares: Vec<u8>,
    /// Legal destination squares (`0..64`) for `selected_square`.
    pub highlighted_targets: Vec<u8>,
    /// Pending pawn promotion choice, if user just moved a pawn onto the last rank.
    pub pending_promotion: Option<ChessPendingPromotion>,
    /// Whether the board is rendered flipped (Black at bottom, White at top).
    pub flipped: bool,
    /// Whether algebraic `a-h / 1-8` coordinates are overlaid on board edges.
    pub show_coords: bool,
}

/// Interactive Backgammon UI projection derived strictly in Rust (including staged steps).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Independent UI action readiness and display toggles"
)]
pub struct BackgammonView {
    /// Authoritative game snapshot from the transport (start of current turn).
    pub state: BackgammonStateDto,
    /// Board points `1..=24` *after* applying locally staged `pending_steps`.
    pub preview_points: Vec<i8>,
    /// Bar counts `[White, Black]` *after* applying `pending_steps`.
    pub preview_bar: [u8; 2],
    /// Borne-off counts `[White, Black]` *after* applying `pending_steps`.
    pub preview_off: [u8; 2],
    /// Remaining pip counts `[White, Black]` *after* applying `pending_steps`.
    pub preview_pips: [u16; 2],
    /// Locally staged steps awaiting Undo or Confirm Turn.
    pub pending_steps: Vec<BackgammonStepDto>,
    /// Unused die faces remaining for this turn.
    pub remaining_dice: Vec<u8>,
    /// Currently selected origin point (`1..=24` or `25` = bar), if any.
    pub selected_point: Option<u8>,
    /// Origin points (`1..=24` or `25`) that have at least one legal next step.
    pub selectable_points: Vec<u8>,
    /// Legal destination points (`1..=24` or `0` = bear-off) for `selected_point`.
    pub highlighted_targets: Vec<u8>,
    /// `true` when all playable dice are staged and the player can press Confirm Turn.
    pub can_confirm: bool,
    /// `true` when at least one step is staged and can be undone.
    pub can_undo: bool,
    /// Whether the board is rendered flipped (Black's home at bottom-right).
    pub flipped: bool,
    /// Whether `1..=24` point numbers are rendered along the rails.
    pub show_point_numbers: bool,
}

/// Aiming-aid geometry projected from `boomer-domain::pool::aim`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolAimPreviewView {
    /// Cue ball center `[x, y]`.
    pub cue_pos: [f64; 2],
    /// Ghost-ball contact center `[x, y]`.
    pub ghost_ball: [f64; 2],
    /// First contacted object ball ID, if any.
    pub target_ball: Option<u8>,
    /// Predicted object-ball travel vector (`Extended` aid).
    pub object_line: Option<[[f64; 2]; 2]>,
    /// Predicted cue-ball tangent line (`Extended` aid).
    pub cue_deflection_line: Option<[[f64; 2]; 2]>,
}

/// Live cue-ball drag legality preview during ball-in-hand.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolCuePreviewView {
    /// Preview `[x, y]` coordinate in metres.
    pub pos: [f64; 2],
    /// Whether this spot is legally valid (green) or overlapping/out-of-bounds (red).
    pub valid: bool,
}

/// Interactive 8-Ball Pool UI projection derived strictly in Rust.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolView {
    /// Authoritative Pool state (held at pre-shot state while animation plays, updated on rest).
    pub state: PoolStateDto,
    /// `true` while balls are in motion (locks all aiming/shooting controls).
    pub animating: bool,
    /// Current aim angle in radians.
    pub aim_angle: f64,
    /// Current shot power in `[0.02, 1.0]`.
    pub power: f64,
    /// Side English in `[-1.0, 1.0]`.
    pub spin_x: f64,
    /// Top/Back spin in `[-1.0, 1.0]`.
    pub spin_y: f64,
    /// Called pocket (`0..6`) when shooting the 8-ball with call-pocket enabled.
    pub called_pocket: Option<u8>,
    /// Aiming-aid geometry computed in Rust.
    pub aim_preview: Option<PoolAimPreviewView>,
    /// Active ball-in-hand drag preview, if dragging the cue ball.
    pub cue_preview: Option<PoolCuePreviewView>,
}

/// Active screen projected to the UI shell.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScreenView {
    /// Home game-picker screen.
    Home,
    /// Active game shell screen (canvas + side panel).
    GameShell {
        /// Active game.
        game: GameKindDto,
        /// Active local mode.
        mode: LocalModeDto,
        /// Status token translated by the shell i18n table.
        status: String,
        /// Checkers interactive state when `game == Checkers`.
        checkers: Option<Box<CheckersView>>,
        /// 8-Ball Pool interactive state when `game == Pool`.
        pool: Option<Box<PoolView>>,
        /// Chess interactive state when `game == Chess`.
        chess: Option<Box<ChessView>>,
        /// Backgammon interactive state when `game == Backgammon`.
        backgammon: Option<Box<BackgammonView>>,
    },
}

/// Local user's seat/role within an online multiplayer match (or `Offline` for Step 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteRole {
    /// Offline single-player / hotseat (controls both seats locally).
    Offline,
    /// Online seated player in Seat 1.
    Seat1,
    /// Online seated player in Seat 2.
    Seat2,
    /// Online spectator (read-only live view).
    Spectator,
}

/// Complete immutable UI projection serialized to JS only when state changes.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewModel {
    /// Crate version string.
    pub version: String,
    /// Active transport mode (`local` in Step 1, `remote` in Step 2).
    pub session_kind: SessionKindDto,
    /// Local user's role in online matches (`offline` in Step 1).
    pub remote_role: RemoteRole,
    /// Current screen state.
    pub screen: ScreenView,
    /// High-contrast accessibility flag.
    pub high_contrast: bool,
    /// Active language code (`"en"` or `"de"`).
    pub lang: String,
    /// Latest user-facing error code, if any.
    pub last_error: Option<ErrorCode>,
}

/// Transport-agnostic client state machine.
#[expect(
    clippy::struct_excessive_bools,
    reason = "Independent per-game display toggles (flip/coords/numbers) and dirty flag"
)]
pub struct ClientApp<T: GameTransport> {
    transport: T,
    view: ViewModel,
    pool_anim: PoolAnimationBuffer,
    checkers_state: Option<CheckersStateDto>,
    selected_path: Vec<u8>,
    checkers_flipped: bool,
    show_square_numbers: bool,
    chess_state: Option<ChessStateDto>,
    chess_selected_square: Option<u8>,
    chess_pending_promotion: Option<ChessPendingPromotion>,
    chess_flipped: bool,
    chess_show_coords: bool,
    backgammon_state: Option<BackgammonStateDto>,
    backgammon_pending_steps: Vec<BackgammonStepDto>,
    backgammon_selected_point: Option<u8>,
    backgammon_flipped: bool,
    backgammon_show_numbers: bool,
    pool_state: Option<PoolStateDto>,
    pending_pool_state: Option<PoolStateDto>,
    pool_aim_angle: f64,
    pool_power: f64,
    pool_spin_x: f64,
    pool_spin_y: f64,
    pool_called_pocket: Option<u8>,
    pool_cue_preview: Option<PoolCuePreviewView>,
    sound_cues: Vec<SoundCue>,
    last_warn_second: Option<u32>,
    remote_clock_accum_ms: u32,
    remote_paused: bool,
    dirty: bool,
}

impl<T: GameTransport> ClientApp<T> {
    /// Creates a new `ClientApp` and initiates the `hello` handshake on `transport`.
    #[must_use]
    pub fn new(mut transport: T) -> Self {
        let mut last_error = None;
        if transport
            .send(ClientMessage::Hello {
                v: PROTOCOL_VERSION,
                session: None,
                guest: None,
            })
            .is_err()
        {
            last_error = Some(ErrorCode::Invalid);
        }

        let mut app = Self {
            transport,
            view: ViewModel {
                version: env!("CARGO_PKG_VERSION").to_owned(),
                session_kind: SessionKindDto::Local,
                remote_role: RemoteRole::Offline,
                screen: ScreenView::Home,
                high_contrast: false,
                lang: "en".to_owned(),
                last_error,
            },
            pool_anim: PoolAnimationBuffer::new_preview_rack(),
            checkers_state: None,
            selected_path: Vec::new(),
            checkers_flipped: false,
            show_square_numbers: false,
            chess_state: None,
            chess_selected_square: None,
            chess_pending_promotion: None,
            chess_flipped: false,
            chess_show_coords: true,
            backgammon_state: None,
            backgammon_pending_steps: Vec::new(),
            backgammon_selected_point: None,
            backgammon_flipped: false,
            backgammon_show_numbers: true,
            pool_state: None,
            pending_pool_state: None,
            pool_aim_angle: 0.0,
            pool_power: 0.65,
            pool_spin_x: 0.0,
            pool_spin_y: 0.0,
            pool_called_pocket: Some(0),
            pool_cue_preview: None,
            sound_cues: Vec::new(),
            last_warn_second: None,
            remote_clock_accum_ms: 0,
            remote_paused: false,
            dirty: true,
        };
        app.drain_transport();
        app
    }

    /// Enters an authoritative remote multiplayer game shell for `game` and `role`.
    pub fn enter_remote_game(&mut self, game: GameKindDto, role: RemoteRole) {
        self.reset_transient_ui();
        self.pool_anim = PoolAnimationBuffer::new_preview_rack();
        self.checkers_state = None;
        self.chess_state = None;
        self.backgammon_state = None;
        self.pool_state = None;
        self.pending_pool_state = None;
        self.remote_clock_accum_ms = 0;
        self.remote_paused = false;
        self.checkers_flipped = matches!(role, RemoteRole::Seat2);
        self.chess_flipped = matches!(role, RemoteRole::Seat2);
        self.backgammon_flipped = matches!(role, RemoteRole::Seat2);
        self.view.session_kind = SessionKindDto::Remote;
        self.view.remote_role = role;
        self.view.screen = ScreenView::GameShell {
            game,
            mode: LocalModeDto::Hotseat,
            status: "online_match".to_owned(),
            checkers: None,
            pool: None,
            chess: None,
            backgammon: None,
        };
        self.dirty = true;
    }

    /// Mutable access to the underlying transport (used by `BoomerRemoteClient`).
    pub const fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    /// Drains any newly pushed transport messages and returns whether `ViewModel` changed.
    pub fn poll_transport(&mut self) -> bool {
        self.drain_transport();
        self.take_dirty()
    }

    const fn can_act_for_seat(&self, active_seat: SeatDto) -> bool {
        match self.view.remote_role {
            RemoteRole::Offline => true,
            RemoteRole::Seat1 => matches!(active_seat, SeatDto::One),
            RemoteRole::Seat2 => matches!(active_seat, SeatDto::Two),
            RemoteRole::Spectator => false,
        }
    }

    fn can_act_pool(&self) -> bool {
        self.pool_state.as_ref().is_some_and(|st| {
            !self.pool_anim.is_playing()
                && st.outcome.is_none()
                && !st.bot_thinking
                && self.can_act_for_seat(st.active_seat)
        })
    }

    /// Handles a discrete [`UiInput`]. Returns `true` if the `ViewModel` changed.
    pub fn handle_input(&mut self, input: UiInput) -> bool {
        self.view.last_error = None;
        match input {
            UiInput::StartLocalGame { game, mode } => {
                self.reset_transient_ui();
                self.send_checked(ClientMessage::LocalStart { game, mode });
            }
            UiInput::ReturnHome => {
                self.reset_transient_ui();
                self.checkers_state = None;
                self.chess_state = None;
                self.backgammon_state = None;
                self.pool_state = None;
                self.pending_pool_state = None;
                self.send_checked(ClientMessage::LocalLeave {});
            }
            UiInput::ToggleHighContrast => {
                self.view.high_contrast = !self.view.high_contrast;
                self.dirty = true;
            }
            UiInput::SetLanguage { lang } => {
                if lang == "en" || lang == "de" {
                    self.view.lang = lang;
                    self.dirty = true;
                } else {
                    self.view.last_error = Some(ErrorCode::Invalid);
                    self.dirty = true;
                }
            }
            UiInput::CheckersSelectSquare { .. }
            | UiInput::CheckersDragMove { .. }
            | UiInput::CheckersClearSelection
            | UiInput::CheckersFlipBoard
            | UiInput::CheckersToggleSquareNumbers
            | UiInput::CheckersSetClock { .. } => self.handle_checkers_ui_input(&input),
            UiInput::ChessSelectSquare { .. }
            | UiInput::ChessDragMove { .. }
            | UiInput::ChessPromote { .. }
            | UiInput::ChessClearSelection
            | UiInput::ChessFlipBoard
            | UiInput::ChessToggleCoords
            | UiInput::ChessSetClock { .. }
            | UiInput::ChessApplyBotMove { .. } => self.handle_chess_ui_input(&input),
            UiInput::BackgammonSelectPoint { .. }
            | UiInput::BackgammonDragStep { .. }
            | UiInput::BackgammonQuickStep { .. }
            | UiInput::BackgammonUndoStep
            | UiInput::BackgammonUndoAll
            | UiInput::BackgammonConfirmTurn
            | UiInput::BackgammonClearSelection
            | UiInput::BackgammonFlipBoard
            | UiInput::BackgammonToggleNumbers
            | UiInput::BackgammonSetClock { .. } => self.handle_backgammon_ui_input(&input),
            UiInput::PoolSetAim { .. }
            | UiInput::PoolSetPower { .. }
            | UiInput::PoolSetSpin { .. }
            | UiInput::PoolCallPocket { .. }
            | UiInput::PoolPreviewCue { .. }
            | UiInput::PoolPlaceCue { .. }
            | UiInput::PoolCancelCuePreview
            | UiInput::PoolShoot
            | UiInput::PoolSetSettings { .. }
            | UiInput::PoolRerack => self.handle_pool_ui_input(&input),
            UiInput::Resign => {
                if self.view.remote_role != RemoteRole::Spectator {
                    self.reset_transient_ui();
                    self.send_checked(ClientMessage::Resign {});
                }
            }
            UiInput::OfferDraw => {
                if self.view.remote_role != RemoteRole::Spectator {
                    self.send_checked(ClientMessage::DrawOffer {});
                }
            }
            UiInput::AnswerDraw { accept } => {
                if self.view.remote_role != RemoteRole::Spectator {
                    self.send_checked(ClientMessage::DrawAnswer { accept });
                }
            }
            UiInput::Rematch => {
                if self.view.remote_role != RemoteRole::Spectator {
                    self.reset_transient_ui();
                    self.send_checked(ClientMessage::Rematch {});
                }
            }
        }
        self.drain_transport();
        self.take_dirty()
    }

    /// Advances transport timers, time-sliced AI, and Pool shot animation by `dt_ms`.
    /// Returns `true` if `ViewModel` changed.
    pub fn tick(&mut self, dt_ms: u32) -> bool {
        if self.pool_anim.advance(dt_ms, &mut self.sound_cues) {
            if let Some(next_state) = self.pending_pool_state.take() {
                if next_state.outcome.is_some() {
                    self.sound_cues.push(SoundCue::GameOver);
                }
                let snap = pool_balls_from_dto(&next_state.balls);
                self.pool_anim.load_static(&snap);
                self.pool_state = Some(next_state);
                self.pool_cue_preview = None;
                self.last_warn_second = None;
                self.remote_clock_accum_ms = 0;
            }
            self.sync_game_views();
        }
        self.tick_remote_clocks(dt_ms);
        self.transport.tick(dt_ms);
        self.drain_transport();
        self.take_dirty()
    }

    /// Visually ticks online game clocks between authoritative server snapshots.
    /// Clamps displayed clocks at `1_000 ms` so the server remains strictly authoritative on timeout.
    fn tick_remote_clocks(&mut self, dt_ms: u32) {
        if self.view.session_kind != SessionKindDto::Remote
            || self.remote_paused
            || self.pool_anim.is_playing()
        {
            return;
        }
        self.remote_clock_accum_ms = self.remote_clock_accum_ms.saturating_add(dt_ms);
        if self.remote_clock_accum_ms < 1_000 {
            return;
        }
        let whole_secs = self.remote_clock_accum_ms / 1_000;
        self.remote_clock_accum_ms %= 1_000;
        let dec_ms = whole_secs.saturating_mul(1_000);
        let mut changed = false;

        if let Some(pool) = self.pool_state.as_mut()
            && pool.outcome.is_none()
            && !pool.free_practice
            && !pool.bot_thinking
            && pool.settings.shot_timer_secs > 0
            && pool.turn_ms_left > 1_000
        {
            let next = pool.turn_ms_left.saturating_sub(dec_ms).max(1_000);
            if next != pool.turn_ms_left {
                pool.turn_ms_left = next;
                let snap_copy = pool.clone();
                self.check_pool_clock_warning(&snap_copy);
                changed = true;
            }
        } else if let Some(chk) = self.checkers_state.as_mut()
            && chk.outcome.is_none()
            && !chk.bot_thinking
        {
            match chk.settings.clock_mode {
                CheckersClockModeDto::Unlimited => {}
                CheckersClockModeDto::Move => {
                    if chk.turn_ms_left > 1_000 {
                        chk.turn_ms_left = chk.turn_ms_left.saturating_sub(dec_ms).max(1_000);
                        changed = true;
                    }
                }
                CheckersClockModeDto::Game => {
                    let idx = usize::from(matches!(chk.active_seat, SeatDto::Two));
                    if let Some(clock) = chk.clocks_ms.get_mut(idx)
                        && *clock > 1_000
                    {
                        *clock = clock.saturating_sub(dec_ms).max(1_000);
                        changed = true;
                    }
                }
            }
        } else if let Some(chs) = self.chess_state.as_mut()
            && chs.outcome.is_none()
            && !chs.bot_thinking
        {
            match chs.settings.clock_mode {
                CheckersClockModeDto::Unlimited => {}
                CheckersClockModeDto::Move => {
                    if chs.turn_ms_left > 1_000 {
                        chs.turn_ms_left = chs.turn_ms_left.saturating_sub(dec_ms).max(1_000);
                        changed = true;
                    }
                }
                CheckersClockModeDto::Game => {
                    let idx = usize::from(matches!(chs.active_seat, SeatDto::Two));
                    if let Some(clock) = chs.clocks_ms.get_mut(idx)
                        && *clock > 1_000
                    {
                        *clock = clock.saturating_sub(dec_ms).max(1_000);
                        changed = true;
                    }
                }
            }
        } else if let Some(bg) = self.backgammon_state.as_mut()
            && bg.outcome.is_none()
            && !bg.bot_thinking
        {
            match bg.settings.clock_mode {
                CheckersClockModeDto::Unlimited => {}
                CheckersClockModeDto::Move => {
                    if bg.turn_ms_left > 1_000 {
                        bg.turn_ms_left = bg.turn_ms_left.saturating_sub(dec_ms).max(1_000);
                        changed = true;
                    }
                }
                CheckersClockModeDto::Game => {
                    let idx = usize::from(matches!(bg.active_seat, SeatDto::Two));
                    if let Some(clock) = bg.clocks_ms.get_mut(idx)
                        && *clock > 1_000
                    {
                        *clock = clock.saturating_sub(dec_ms).max(1_000);
                        changed = true;
                    }
                }
            }
        }

        if changed {
            self.sync_game_views();
        }
    }

    /// Drains all discrete [`SoundCue`]s emitted since the last call.
    pub fn drain_sound_cues(&mut self) -> Vec<SoundCue> {
        core::mem::take(&mut self.sound_cues)
    }

    /// Returns a reference to the current [`ViewModel`].
    #[must_use]
    pub const fn view_model(&self) -> &ViewModel {
        &self.view
    }

    /// Samples the 60 fps Pool ball frame buffer at `t_ms`.
    #[must_use]
    pub const fn pool_frame(&self, t_ms: f64) -> &[f64; POOL_FRAME_LEN] {
        self.pool_anim.sample(t_ms)
    }

    fn reset_transient_ui(&mut self) {
        self.selected_path.clear();
        self.chess_selected_square = None;
        self.chess_pending_promotion = None;
        self.backgammon_pending_steps.clear();
        self.backgammon_selected_point = None;
        self.pool_cue_preview = None;
        self.pool_spin_x = 0.0;
        self.pool_spin_y = 0.0;
        self.pool_aim_angle = 0.0;
        self.pool_power = 0.65;
    }

    fn send_checked(&mut self, msg: ClientMessage) {
        if let Err(err) = self.transport.send(msg) {
            self.record_transport_error(&err);
        }
    }

    fn handle_checkers_ui_input(&mut self, input: &UiInput) {
        match *input {
            UiInput::CheckersSelectSquare { square } => self.handle_checkers_select(square),
            UiInput::CheckersDragMove { from, to } => self.handle_checkers_drag(from, to),
            UiInput::CheckersClearSelection => {
                if !self.selected_path.is_empty() {
                    self.selected_path.clear();
                    self.sync_game_views();
                }
            }
            UiInput::CheckersFlipBoard => {
                self.checkers_flipped = !self.checkers_flipped;
                self.sync_game_views();
            }
            UiInput::CheckersToggleSquareNumbers => {
                self.show_square_numbers = !self.show_square_numbers;
                self.sync_game_views();
            }
            UiInput::CheckersSetClock { settings } => {
                self.selected_path.clear();
                self.send_checked(ClientMessage::CheckersSettings { settings });
            }
            _ => {}
        }
    }

    fn handle_pool_ui_input(&mut self, input: &UiInput) {
        match *input {
            UiInput::PoolSetAim { angle } => {
                if angle.is_finite() && self.can_act_pool() {
                    self.pool_aim_angle = angle;
                    self.sync_game_views();
                }
            }
            UiInput::PoolSetPower { power } => {
                if power.is_finite() && self.can_act_pool() {
                    self.pool_power = clamp(power, 0.02, 1.0);
                    self.sync_game_views();
                }
            }
            UiInput::PoolSetSpin { spin_x, spin_y } => {
                if spin_x.is_finite() && spin_y.is_finite() && self.can_act_pool() {
                    let v = Vec2::new(spin_x, spin_y);
                    let len = v.len();
                    let clamped = if len > 1.0 { v.scale(1.0 / len) } else { v };
                    self.pool_spin_x = clamped.x;
                    self.pool_spin_y = clamped.y;
                    self.sync_game_views();
                }
            }
            UiInput::PoolCallPocket { pocket } => {
                if pocket < 6 && self.can_act_pool() {
                    self.pool_called_pocket = Some(pocket);
                    self.sync_game_views();
                }
            }
            UiInput::PoolPreviewCue { x, y } => self.handle_pool_preview_cue(x, y),
            UiInput::PoolPlaceCue { x, y } => {
                let had_preview = self.pool_cue_preview.take().is_some();
                if self.can_act_pool() && self.pool_state.as_ref().is_some_and(|st| st.ball_in_hand)
                {
                    self.send_checked(ClientMessage::PoolPlaceCue { x, y });
                }
                if had_preview {
                    self.sync_game_views();
                }
            }
            UiInput::PoolCancelCuePreview => {
                if self.pool_cue_preview.take().is_some() {
                    self.sync_game_views();
                }
            }
            UiInput::PoolShoot => self.handle_pool_shoot(),
            UiInput::PoolSetSettings { settings } => {
                self.send_checked(ClientMessage::PoolSettings { settings });
            }
            UiInput::PoolRerack => {
                self.pool_cue_preview = None;
                self.send_checked(ClientMessage::PoolRerack {});
            }
            _ => {}
        }
    }

    fn handle_pool_preview_cue(&mut self, x: f64, y: f64) {
        let Some(state) = &self.pool_state else {
            return;
        };
        if !state.ball_in_hand
            || self.pool_anim.is_playing()
            || state.bot_thinking
            || !self.can_act_for_seat(state.active_seat)
        {
            return;
        }
        let valid = is_preview_cue_valid(state, Vec2::new(x, y));
        self.pool_cue_preview = Some(PoolCuePreviewView { pos: [x, y], valid });
        self.sync_game_views();
    }

    fn handle_pool_shoot(&mut self) {
        let Some(state) = &self.pool_state else {
            return;
        };
        if self.pool_anim.is_playing()
            || state.outcome.is_some()
            || state.bot_thinking
            || !self.can_act_for_seat(state.active_seat)
        {
            return;
        }
        let cue_pos = if state.ball_in_hand {
            state.balls.iter().find(|b| b.id == 0).map(|b| [b.x, b.y])
        } else {
            None
        };
        let shot = PoolShotDto {
            turn: state.turn_number,
            angle: self.pool_aim_angle,
            power: self.pool_power,
            spin_x: self.pool_spin_x,
            spin_y: self.pool_spin_y,
            cue_pos,
            called_pocket: self.pool_called_pocket,
        };
        self.pool_cue_preview = None;
        self.send_checked(ClientMessage::PoolShoot { shot });
    }

    fn handle_checkers_select(&mut self, square: u8) {
        let Some(state) = self.checkers_state.clone() else {
            return;
        };
        if state.outcome.is_some()
            || state.bot_thinking
            || !self.can_act_for_seat(state.active_seat)
        {
            return;
        }

        if !self.selected_path.is_empty() {
            if self.try_advance_or_submit(&state, square) {
                return;
            }
            if self.selected_path.len() == 1 && self.selected_path.first() == Some(&square) {
                self.selected_path.clear();
                self.sync_game_views();
                return;
            }
        }

        let can_start = state
            .legal_moves
            .iter()
            .any(|mv| mv.path.first() == Some(&square));
        if can_start {
            self.selected_path = vec![square];
            self.sync_game_views();
        } else if !self.selected_path.is_empty() {
            self.selected_path.clear();
            self.sync_game_views();
        }
    }

    fn handle_checkers_drag(&mut self, from: u8, to: u8) {
        let Some(state) = self.checkers_state.clone() else {
            return;
        };
        if state.outcome.is_some()
            || state.bot_thinking
            || !self.can_act_for_seat(state.active_seat)
        {
            return;
        }
        if self.selected_path.last() == Some(&from) && self.try_advance_or_submit(&state, to) {
            return;
        }
        let can_start = state
            .legal_moves
            .iter()
            .any(|mv| mv.path.first() == Some(&from));
        if !can_start {
            return;
        }
        self.selected_path = vec![from];
        if !self.try_advance_or_submit(&state, to) {
            self.selected_path.clear();
            self.sync_game_views();
        }
    }

    fn try_advance_or_submit(&mut self, state: &CheckersStateDto, target: u8) -> bool {
        let prefix = &self.selected_path;
        let matching: Vec<&boomer_protocol::CheckersMoveDto> = state
            .legal_moves
            .iter()
            .filter(|mv| mv.path.starts_with(prefix))
            .collect();

        let mut candidate_prefix = prefix.clone();
        candidate_prefix.push(target);

        let exact_full = matching.iter().find(|mv| mv.path == candidate_prefix);
        if let Some(mv) = exact_full {
            let turn = state.turn_number;
            let path = mv.path.clone();
            self.selected_path.clear();
            self.send_checked(ClientMessage::CheckersMove { turn, path });
            return true;
        }

        let step_continuations = matching
            .iter()
            .any(|mv| mv.path.starts_with(&candidate_prefix));
        if step_continuations {
            self.selected_path = candidate_prefix;
            self.sync_game_views();
            return true;
        }

        let final_matches: Vec<&boomer_protocol::CheckersMoveDto> = matching
            .iter()
            .copied()
            .filter(|mv| mv.path.last() == Some(&target))
            .collect();
        if let [only_move] = final_matches.as_slice() {
            let turn = state.turn_number;
            let path = only_move.path.clone();
            self.selected_path.clear();
            self.send_checked(ClientMessage::CheckersMove { turn, path });
            return true;
        }

        false
    }

    fn build_checkers_view(&self, state: &CheckersStateDto) -> CheckersView {
        let can_act = self.can_act_for_seat(state.active_seat);
        let mut selectable = Vec::new();
        if can_act {
            for mv in &state.legal_moves {
                if let Some(&start) = mv.path.first()
                    && !selectable.contains(&start)
                {
                    selectable.push(start);
                }
            }
        }

        let mut highlighted = Vec::new();
        if can_act && !self.selected_path.is_empty() {
            let matching: Vec<&boomer_protocol::CheckersMoveDto> = state
                .legal_moves
                .iter()
                .filter(|mv| mv.path.starts_with(&self.selected_path))
                .collect();

            let next_idx = self.selected_path.len();
            for mv in &matching {
                if let Some(&next_sq) = mv.path.get(next_idx)
                    && !highlighted.contains(&next_sq)
                {
                    highlighted.push(next_sq);
                }
            }

            for mv in &matching {
                if let Some(&final_sq) = mv.path.last() {
                    let count = matching
                        .iter()
                        .filter(|other| other.path.last() == Some(&final_sq))
                        .count();
                    if count == 1 && !highlighted.contains(&final_sq) {
                        highlighted.push(final_sq);
                    }
                }
            }
        }

        CheckersView {
            state: state.clone(),
            selected_path: self.selected_path.clone(),
            selectable_squares: selectable,
            highlighted_targets: highlighted,
            flipped: self.checkers_flipped,
            show_square_numbers: self.show_square_numbers,
        }
    }

    fn handle_chess_ui_input(&mut self, input: &UiInput) {
        match input {
            UiInput::ChessSelectSquare { square } => self.handle_chess_select(*square),
            UiInput::ChessDragMove { from, to } => self.handle_chess_drag(*from, *to),
            UiInput::ChessPromote { piece } => self.handle_chess_promote(piece),
            UiInput::ChessClearSelection => {
                if self.chess_selected_square.is_some() || self.chess_pending_promotion.is_some() {
                    self.chess_selected_square = None;
                    self.chess_pending_promotion = None;
                    self.sync_game_views();
                }
            }
            UiInput::ChessFlipBoard => {
                self.chess_flipped = !self.chess_flipped;
                self.sync_game_views();
            }
            UiInput::ChessToggleCoords => {
                self.chess_show_coords = !self.chess_show_coords;
                self.sync_game_views();
            }
            UiInput::ChessSetClock { settings } => {
                self.chess_selected_square = None;
                self.chess_pending_promotion = None;
                self.send_checked(ClientMessage::ChessSettings {
                    settings: *settings,
                });
            }
            UiInput::ChessApplyBotMove { uci } => self.handle_chess_apply_bot_move(uci),
            _ => {}
        }
    }

    fn handle_chess_select(&mut self, square: u8) {
        let Some(state) = self.chess_state.clone() else {
            return;
        };
        if state.outcome.is_some()
            || state.bot_thinking
            || !self.can_act_for_seat(state.active_seat)
        {
            return;
        }
        self.chess_pending_promotion = None;

        if let Some(from) = self.chess_selected_square {
            if from == square {
                self.chess_selected_square = None;
                self.sync_game_views();
                return;
            }
            if self.try_submit_chess_move(&state, from, square) {
                return;
            }
        }

        let can_start = state.legal_moves.iter().any(|mv| mv.from == square);
        if can_start {
            self.chess_selected_square = Some(square);
            self.sync_game_views();
        } else if self.chess_selected_square.is_some() {
            self.chess_selected_square = None;
            self.sync_game_views();
        }
    }

    fn handle_chess_drag(&mut self, from: u8, to: u8) {
        let Some(state) = self.chess_state.clone() else {
            return;
        };
        if state.outcome.is_some()
            || state.bot_thinking
            || !self.can_act_for_seat(state.active_seat)
        {
            return;
        }
        self.chess_pending_promotion = None;
        if !self.try_submit_chess_move(&state, from, to) {
            self.chess_selected_square = None;
            self.sync_game_views();
        }
    }

    fn try_submit_chess_move(&mut self, state: &ChessStateDto, from: u8, to: u8) -> bool {
        let matching: Vec<&boomer_protocol::ChessMoveDto> = state
            .legal_moves
            .iter()
            .filter(|mv| mv.from == from && mv.to == to)
            .collect();
        match matching.as_slice() {
            [] => false,
            [single] => {
                let turn = state.turn_number;
                let uci = single.uci.clone();
                self.chess_selected_square = None;
                self.chess_pending_promotion = None;
                self.send_checked(ClientMessage::ChessMove { turn, uci });
                true
            }
            _ => {
                // Multiple legal moves between the same squares => pawn promotion choice (Q/R/B/N).
                self.chess_selected_square = Some(from);
                self.chess_pending_promotion = Some(ChessPendingPromotion { from, to });
                self.sync_game_views();
                true
            }
        }
    }

    fn handle_chess_promote(&mut self, piece: &str) {
        let Some(state) = self.chess_state.clone() else {
            return;
        };
        let Some(pending) = self.chess_pending_promotion else {
            return;
        };
        let normalized = piece.to_ascii_lowercase();
        let chosen = state.legal_moves.iter().find(|mv| {
            mv.from == pending.from
                && mv.to == pending.to
                && mv.promotion.as_deref() == Some(normalized.as_str())
        });
        if let Some(mv) = chosen {
            let turn = state.turn_number;
            let uci = mv.uci.clone();
            self.chess_selected_square = None;
            self.chess_pending_promotion = None;
            self.send_checked(ClientMessage::ChessMove { turn, uci });
        } else {
            self.chess_pending_promotion = None;
            self.sync_game_views();
        }
    }

    fn handle_chess_apply_bot_move(&mut self, uci: &str) {
        if self.view.remote_role != RemoteRole::Offline {
            return;
        }
        let Some(state) = self.chess_state.as_ref() else {
            return;
        };
        if state.outcome.is_some() || !state.bot_thinking {
            return;
        }
        let turn = state.turn_number;
        self.send_checked(ClientMessage::ChessMove {
            turn,
            uci: uci.to_owned(),
        });
    }

    fn build_chess_view(&self, state: &ChessStateDto) -> ChessView {
        let can_act = !state.bot_thinking
            && state.outcome.is_none()
            && self.can_act_for_seat(state.active_seat);
        let mut selectable = Vec::new();
        if can_act {
            for mv in &state.legal_moves {
                if !selectable.contains(&mv.from) {
                    selectable.push(mv.from);
                }
            }
        }

        let mut highlighted = Vec::new();
        if can_act && let Some(from) = self.chess_selected_square {
            for mv in &state.legal_moves {
                if mv.from == from && !highlighted.contains(&mv.to) {
                    highlighted.push(mv.to);
                }
            }
        }

        ChessView {
            state: state.clone(),
            selected_square: self.chess_selected_square,
            selectable_squares: selectable,
            highlighted_targets: highlighted,
            pending_promotion: self.chess_pending_promotion,
            flipped: self.chess_flipped,
            show_coords: self.chess_show_coords,
        }
    }

    fn build_pool_view(&self, state: &PoolStateDto) -> PoolView {
        let animating = self.pool_anim.is_playing();
        let can_act = self.can_act_for_seat(state.active_seat);
        let aim_preview = if !animating && state.outcome.is_none() && !state.bot_thinking && can_act
        {
            let domain_balls = pool_balls_from_dto(&state.balls);
            domain_balls.first().filter(|cue| !cue.pocketed).map(|cue| {
                let preview = compute_aim_preview(
                    &domain_balls,
                    cue.pos,
                    self.pool_aim_angle,
                    aim_aid_from_dto(state.settings.aim_aid),
                );
                PoolAimPreviewView {
                    cue_pos: [preview.cue_pos.x, preview.cue_pos.y],
                    ghost_ball: [preview.ghost_ball.x, preview.ghost_ball.y],
                    target_ball: preview.target_ball,
                    object_line: preview.object_line.map(|(a, b)| [[a.x, a.y], [b.x, b.y]]),
                    cue_deflection_line: preview
                        .cue_deflection_line
                        .map(|(a, b)| [[a.x, a.y], [b.x, b.y]]),
                }
            })
        } else {
            None
        };

        PoolView {
            state: state.clone(),
            animating,
            aim_angle: self.pool_aim_angle,
            power: self.pool_power,
            spin_x: self.pool_spin_x,
            spin_y: self.pool_spin_y,
            called_pocket: self.pool_called_pocket,
            aim_preview,
            cue_preview: self.pool_cue_preview,
        }
    }

    fn sync_game_views(&mut self) {
        let checkers_next = self
            .checkers_state
            .as_ref()
            .map(|st| Box::new(self.build_checkers_view(st)));
        let pool_next = self
            .pool_state
            .as_ref()
            .map(|st| Box::new(self.build_pool_view(st)));
        let chess_next = self
            .chess_state
            .as_ref()
            .map(|st| Box::new(self.build_chess_view(st)));
        let backgammon_next = self
            .backgammon_state
            .as_ref()
            .map(|st| Box::new(self.build_backgammon_view(st)));
        if let ScreenView::GameShell {
            checkers,
            pool,
            chess,
            backgammon,
            ..
        } = &mut self.view.screen
        {
            *checkers = checkers_next;
            *pool = pool_next;
            *chess = chess_next;
            *backgammon = backgammon_next;
            self.dirty = true;
        }
    }

    fn can_act_backgammon(&self) -> bool {
        self.backgammon_state.as_ref().is_some_and(|st| {
            st.outcome.is_none() && !st.bot_thinking && self.can_act_for_seat(st.active_seat)
        })
    }

    fn backgammon_legal_next(&self, st: &BackgammonStateDto) -> Vec<BackgammonStep> {
        let board = board_from_dto(st);
        let pending: Vec<BackgammonStep> = self
            .backgammon_pending_steps
            .iter()
            .copied()
            .map(backgammon_step_from_dto)
            .collect();
        legal_next_steps(&board, st.dice, &pending)
    }

    fn stage_backgammon_step(&mut self, step: BackgammonStep) {
        self.backgammon_pending_steps
            .push(backgammon_step_to_dto(step));
        self.backgammon_selected_point = None;
        if step.is_hit {
            self.sound_cues.push(SoundCue::CheckerCapture);
        } else {
            self.sound_cues.push(SoundCue::CheckerMove);
        }
        self.sync_game_views();
    }

    fn handle_backgammon_select_point(&mut self, point: u8) {
        if !self.can_act_backgammon() {
            return;
        }
        let Some(st) = self.backgammon_state.clone() else {
            return;
        };
        let next_steps = self.backgammon_legal_next(&st);
        if let Some(sel) = self.backgammon_selected_point {
            if sel == point {
                self.backgammon_selected_point = None;
                self.sync_game_views();
                return;
            }
            if let Some(chosen) = next_steps
                .iter()
                .filter(|s| s.from == sel && s.to == point)
                .min_by_key(|s| s.die)
                .copied()
            {
                self.stage_backgammon_step(chosen);
                return;
            }
        }
        self.backgammon_selected_point = if next_steps.iter().any(|s| s.from == point) {
            Some(point)
        } else {
            None
        };
        self.sync_game_views();
    }

    fn handle_backgammon_ui_input(&mut self, input: &UiInput) {
        match *input {
            UiInput::BackgammonSelectPoint { point } => self.handle_backgammon_select_point(point),
            UiInput::BackgammonDragStep { from, to } => {
                if !self.can_act_backgammon() {
                    return;
                }
                let Some(st) = self.backgammon_state.clone() else {
                    return;
                };
                if let Some(chosen) = self
                    .backgammon_legal_next(&st)
                    .into_iter()
                    .filter(|s| s.from == from && s.to == to)
                    .min_by_key(|s| s.die)
                {
                    self.stage_backgammon_step(chosen);
                }
            }
            UiInput::BackgammonQuickStep { point } => {
                if !self.can_act_backgammon() {
                    return;
                }
                let Some(st) = self.backgammon_state.clone() else {
                    return;
                };
                if let Some(chosen) = self
                    .backgammon_legal_next(&st)
                    .into_iter()
                    .filter(|s| s.from == point)
                    .max_by_key(|s| s.die)
                {
                    self.stage_backgammon_step(chosen);
                }
            }
            UiInput::BackgammonUndoStep => {
                if self.backgammon_pending_steps.pop().is_some() {
                    self.backgammon_selected_point = None;
                    self.sync_game_views();
                }
            }
            UiInput::BackgammonUndoAll => {
                if !self.backgammon_pending_steps.is_empty()
                    || self.backgammon_selected_point.is_some()
                {
                    self.backgammon_pending_steps.clear();
                    self.backgammon_selected_point = None;
                    self.sync_game_views();
                }
            }
            UiInput::BackgammonConfirmTurn => {
                if !self.can_act_backgammon() {
                    return;
                }
                let Some(st) = self.backgammon_state.clone() else {
                    return;
                };
                if !self.backgammon_pending_steps.is_empty()
                    && self.backgammon_legal_next(&st).is_empty()
                {
                    let steps = self.backgammon_pending_steps.clone();
                    let turn = st.turn_number;
                    self.backgammon_pending_steps.clear();
                    self.backgammon_selected_point = None;
                    self.send_checked(ClientMessage::BackgammonMove { turn, steps });
                }
            }
            UiInput::BackgammonClearSelection => {
                if self.backgammon_selected_point.is_some() {
                    self.backgammon_selected_point = None;
                    self.sync_game_views();
                }
            }
            UiInput::BackgammonFlipBoard => {
                self.backgammon_flipped = !self.backgammon_flipped;
                self.sync_game_views();
            }
            UiInput::BackgammonToggleNumbers => {
                self.backgammon_show_numbers = !self.backgammon_show_numbers;
                self.sync_game_views();
            }
            UiInput::BackgammonSetClock { settings } => {
                self.backgammon_pending_steps.clear();
                self.backgammon_selected_point = None;
                self.send_checked(ClientMessage::BackgammonSettings { settings });
            }
            _ => {}
        }
    }

    fn build_backgammon_view(&self, state: &BackgammonStateDto) -> BackgammonView {
        let mut preview = board_from_dto(state);
        let mut remaining_dice = expand_dice(state.dice);
        for &step_dto in &self.backgammon_pending_steps {
            let step = backgammon_step_from_dto(step_dto);
            preview = apply_step_to_board(&preview, step);
            if let Some(pos) = remaining_dice.iter().position(|&d| d == step.die) {
                remaining_dice.remove(pos);
            }
        }

        let interactive = state.outcome.is_none()
            && !state.bot_thinking
            && self.can_act_for_seat(state.active_seat);

        let next_steps = if interactive {
            self.backgammon_legal_next(state)
        } else {
            Vec::new()
        };

        let mut selectable_points = Vec::new();
        for step in &next_steps {
            if !selectable_points.contains(&step.from) {
                selectable_points.push(step.from);
            }
        }

        let mut highlighted_targets = Vec::new();
        if let Some(sel) = self.backgammon_selected_point {
            for step in &next_steps {
                if step.from == sel && !highlighted_targets.contains(&step.to) {
                    highlighted_targets.push(step.to);
                }
            }
        }

        let can_confirm =
            interactive && !self.backgammon_pending_steps.is_empty() && next_steps.is_empty();
        let can_undo = interactive && !self.backgammon_pending_steps.is_empty();

        BackgammonView {
            state: state.clone(),
            preview_points: preview.points.to_vec(),
            preview_bar: preview.bar,
            preview_off: preview.off,
            preview_pips: [
                preview.pip_count(BackgammonColor::White),
                preview.pip_count(BackgammonColor::Black),
            ],
            pending_steps: self.backgammon_pending_steps.clone(),
            remaining_dice,
            selected_point: self.backgammon_selected_point,
            selectable_points,
            highlighted_targets,
            can_confirm,
            can_undo,
            flipped: self.backgammon_flipped,
            show_point_numbers: self.backgammon_show_numbers,
        }
    }

    fn drain_transport(&mut self) {
        for msg in self.transport.poll_messages() {
            match msg {
                ServerMessage::Welcome { mode, .. } => {
                    self.view.session_kind = mode;
                    self.dirty = true;
                }
                ServerMessage::SessionState { game, mode, status } => {
                    self.handle_session_state(game, mode, status);
                }
                ServerMessage::CheckersSnapshot { state } => {
                    self.handle_checkers_snapshot(state);
                }
                ServerMessage::ChessSnapshot { state } => {
                    self.handle_chess_snapshot(state);
                }
                ServerMessage::BackgammonSnapshot { state } => {
                    self.handle_backgammon_snapshot(state);
                }
                ServerMessage::PoolSnapshot { state } => {
                    self.handle_pool_snapshot(state);
                }
                ServerMessage::PoolShot {
                    pre_balls,
                    shot,
                    state,
                } => {
                    self.handle_pool_shot(&pre_balls, shot, state);
                }
                ServerMessage::Error { code, .. } => {
                    self.view.last_error = Some(code);
                    self.dirty = true;
                }
                ServerMessage::GamePause { .. } => {
                    self.remote_paused = true;
                    self.dirty = true;
                }
                ServerMessage::GameResume {} => {
                    self.remote_paused = false;
                    self.remote_clock_accum_ms = 0;
                    self.dirty = true;
                }
                ServerMessage::AuthSent {}
                | ServerMessage::AuthOk { .. }
                | ServerMessage::Profile { .. }
                | ServerMessage::Highscores { .. }
                | ServerMessage::RoomsUpdate { .. }
                | ServerMessage::LobbySnapshot(_)
                | ServerMessage::UserAdd(_)
                | ServerMessage::UserUpdate(_)
                | ServerMessage::UserRemove { .. }
                | ServerMessage::TableUpsert(_)
                | ServerMessage::TableRemove { .. }
                | ServerMessage::Chat { .. }
                | ServerMessage::ChatAiState { .. }
                | ServerMessage::VoiceState { .. }
                | ServerMessage::VoiceSignal { .. }
                | ServerMessage::InviteReceived { .. }
                | ServerMessage::InviteClosed { .. }
                | ServerMessage::PlayNowQueued { .. }
                | ServerMessage::PlayNowTimeout { .. }
                | ServerMessage::TableSnapshot(_)
                | ServerMessage::TableUpdate(_)
                | ServerMessage::Kicked { .. }
                | ServerMessage::GameOver(_)
                | ServerMessage::RematchState { .. }
                | ServerMessage::ReportSaved { .. } => {
                    // Handled by the Step 2 online lounge session controller.
                    self.dirty = true;
                }
            }
        }
    }

    fn handle_session_state(
        &mut self,
        game: Option<GameKindDto>,
        mode: Option<LocalModeDto>,
        status: String,
    ) {
        self.view.screen = if let (Some(game), Some(mode)) = (game, mode) {
            let checkers = if game == GameKindDto::Checkers {
                self.checkers_state
                    .as_ref()
                    .map(|st| Box::new(self.build_checkers_view(st)))
            } else {
                None
            };
            let pool = if game == GameKindDto::Pool {
                self.pool_state
                    .as_ref()
                    .map(|st| Box::new(self.build_pool_view(st)))
            } else {
                None
            };
            let chess = if game == GameKindDto::Chess {
                self.chess_state
                    .as_ref()
                    .map(|st| Box::new(self.build_chess_view(st)))
            } else {
                None
            };
            let backgammon = if game == GameKindDto::Backgammon {
                self.backgammon_state
                    .as_ref()
                    .map(|st| Box::new(self.build_backgammon_view(st)))
            } else {
                None
            };
            ScreenView::GameShell {
                game,
                mode,
                status,
                checkers,
                pool,
                chess,
                backgammon,
            }
        } else {
            self.checkers_state = None;
            self.chess_state = None;
            self.backgammon_state = None;
            self.pool_state = None;
            self.pending_pool_state = None;
            self.selected_path.clear();
            self.chess_selected_square = None;
            self.chess_pending_promotion = None;
            self.backgammon_pending_steps.clear();
            self.backgammon_selected_point = None;
            ScreenView::Home
        };
        self.dirty = true;
    }

    fn handle_pool_snapshot(&mut self, state: PoolStateDto) {
        self.remote_paused = false;
        self.remote_clock_accum_ms = 0;
        self.pool_cue_preview = None;
        let is_fresh_rack = state.turn_number == 1 && state.is_break_shot;
        if self.pool_anim.is_playing() && !is_fresh_rack {
            self.pending_pool_state = Some(state);
            return;
        }
        self.check_pool_clock_warning(&state);
        let prev_outcome = self.pool_state.as_ref().and_then(|p| p.outcome);
        if prev_outcome.is_none() && state.outcome.is_some() {
            self.sound_cues.push(SoundCue::GameOver);
        }
        let balls = pool_balls_from_dto(&state.balls);
        self.pool_anim.load_static(&balls);
        self.pool_state = Some(state);
        self.pending_pool_state = None;
        self.sync_game_views();
    }

    fn handle_pool_shot(
        &mut self,
        pre_balls: &[boomer_protocol::PoolBallDto],
        shot: PoolShotDto,
        state: PoolStateDto,
    ) {
        self.remote_paused = false;
        self.remote_clock_accum_ms = 0;
        self.pool_cue_preview = None;
        let pre = pool_balls_from_dto(pre_balls);
        let snap = pool_balls_from_dto(&state.balls);
        let sim = simulate_shot(&pre, pool_shot_from_dto(shot), true);
        self.pool_anim.start_replay(&sim, &snap, shot.power);
        self.last_warn_second = None;
        if self.pool_anim.is_playing() {
            self.pending_pool_state = Some(state);
        } else {
            self.pool_state = Some(state);
            self.pending_pool_state = None;
        }
        self.pool_spin_x = 0.0;
        self.pool_spin_y = 0.0;
        self.sync_game_views();
    }

    fn handle_checkers_snapshot(&mut self, state: CheckersStateDto) {
        self.remote_paused = false;
        self.remote_clock_accum_ms = 0;
        let prev_moves = self.checkers_state.as_ref().map_or(0, |p| p.moves.len());
        let prev_outcome = self.checkers_state.as_ref().and_then(|p| p.outcome);
        let turn_changed = self
            .checkers_state
            .as_ref()
            .is_none_or(|prev| prev.turn_number != state.turn_number);
        if turn_changed {
            self.selected_path.clear();
            self.last_warn_second = None;
        }
        if state.moves.len() > prev_moves
            && let Some(last_notation) = state.moves.last()
        {
            let prev_kings = self.checkers_state.as_ref().map_or(0, |p| {
                p.board.bytes().filter(|&b| b == b'B' || b == b'W').count()
            });
            let next_kings = state
                .board
                .bytes()
                .filter(|&b| b == b'B' || b == b'W')
                .count();
            if next_kings > prev_kings {
                self.sound_cues.push(SoundCue::CheckerKing);
            } else if last_notation.contains('x') {
                self.sound_cues.push(SoundCue::CheckerCapture);
            } else {
                self.sound_cues.push(SoundCue::CheckerMove);
            }
        }
        if prev_outcome.is_none() && state.outcome.is_some() {
            self.sound_cues.push(SoundCue::GameOver);
        }
        self.checkers_state = Some(state);
        self.sync_game_views();
    }

    fn handle_chess_snapshot(&mut self, state: ChessStateDto) {
        self.remote_paused = false;
        self.remote_clock_accum_ms = 0;
        let prev_moves = self.chess_state.as_ref().map_or(0, |p| p.moves.len());
        let prev_outcome = self.chess_state.as_ref().and_then(|p| p.outcome);
        let is_fresh_match = state.turn_number == 1
            && state.moves.is_empty()
            && self
                .chess_state
                .as_ref()
                .is_none_or(|prev| prev.turn_number != 1 || prev.seat_colors != state.seat_colors);
        if is_fresh_match {
            let [seat1_color, seat2_color] = state.seat_colors;
            self.chess_flipped = match self.view.remote_role {
                RemoteRole::Offline | RemoteRole::Seat1 => seat1_color == ChessColorDto::Black,
                RemoteRole::Seat2 => seat2_color == ChessColorDto::Black,
                RemoteRole::Spectator => false,
            };
        }
        let turn_changed = self
            .chess_state
            .as_ref()
            .is_none_or(|prev| prev.turn_number != state.turn_number);
        if turn_changed {
            self.chess_selected_square = None;
            self.chess_pending_promotion = None;
            self.last_warn_second = None;
        }
        if state.moves.len() > prev_moves
            && let Some(last_san) = state.moves.last()
        {
            if last_san.contains('=') {
                self.sound_cues.push(SoundCue::CheckerKing);
            } else if last_san.contains('x') {
                self.sound_cues.push(SoundCue::CheckerCapture);
            } else {
                self.sound_cues.push(SoundCue::CheckerMove);
            }
        }
        if prev_outcome.is_none() && state.outcome.is_some() {
            self.sound_cues.push(SoundCue::GameOver);
        }
        self.chess_state = Some(state);
        self.sync_game_views();
    }

    fn handle_backgammon_snapshot(&mut self, state: BackgammonStateDto) {
        self.remote_paused = false;
        self.remote_clock_accum_ms = 0;
        let prev_outcome = self.backgammon_state.as_ref().and_then(|p| p.outcome);
        let is_fresh_match = state.turn_number == 1
            && state.moves.is_empty()
            && self
                .backgammon_state
                .as_ref()
                .is_none_or(|prev| prev.turn_number != 1 || prev.seat_colors != state.seat_colors);
        if is_fresh_match {
            let [seat1_color, seat2_color] = state.seat_colors;
            self.backgammon_flipped = match self.view.remote_role {
                RemoteRole::Offline | RemoteRole::Seat1 => seat1_color == BackgammonColorDto::Black,
                RemoteRole::Seat2 => seat2_color == BackgammonColorDto::Black,
                RemoteRole::Spectator => false,
            };
            self.sound_cues.push(SoundCue::DiceRoll);
        }
        let turn_changed = self
            .backgammon_state
            .as_ref()
            .is_some_and(|prev| prev.turn_number != state.turn_number);
        if turn_changed {
            self.backgammon_pending_steps.clear();
            self.backgammon_selected_point = None;
            self.last_warn_second = None;
            if state.outcome.is_none() {
                self.sound_cues.push(SoundCue::DiceRoll);
            }
        }
        if prev_outcome.is_none() && state.outcome.is_some() {
            self.sound_cues.push(SoundCue::GameOver);
        }
        self.backgammon_state = Some(state);
        self.sync_game_views();
    }

    fn check_pool_clock_warning(&mut self, state: &PoolStateDto) {
        if state.free_practice
            || state.outcome.is_some()
            || state.bot_thinking
            || state.settings.shot_timer_secs == 0
        {
            return;
        }
        let secs_left = state.turn_ms_left.div_ceil(1_000);
        if (1..=5).contains(&secs_left) && self.last_warn_second != Some(secs_left) {
            self.last_warn_second = Some(secs_left);
            self.sound_cues.push(SoundCue::ClockWarn);
        }
    }

    fn record_transport_error(&mut self, _err: &TransportError) {
        self.view.last_error = Some(ErrorCode::Invalid);
        self.dirty = true;
    }

    const fn take_dirty(&mut self) -> bool {
        let was_dirty = self.dirty;
        self.dirty = false;
        was_dirty
    }
}

fn board_from_dto(state: &BackgammonStateDto) -> BackgammonBoard {
    let mut points = [0_i8; 24];
    for (idx, &val) in state.points.iter().take(24).enumerate() {
        if let Some(slot) = points.get_mut(idx) {
            *slot = val;
        }
    }
    BackgammonBoard {
        points,
        bar: state.bar,
        off: state.off,
        turn: backgammon_color_from_dto(state.turn),
    }
}

fn is_preview_cue_valid(state: &PoolStateDto, pos: Vec2) -> bool {
    if !pos.x.is_finite() || !pos.y.is_finite() {
        return false;
    }
    let min_x = BALL_RADIUS + 0.002;
    let max_x = if state.ball_in_hand_behind_line {
        HEAD_STRING_X
    } else {
        TABLE_WIDTH - BALL_RADIUS - 0.002
    };
    let min_y = BALL_RADIUS + 0.002;
    let max_y = TABLE_HEIGHT - BALL_RADIUS - 0.002;
    if pos.x < min_x || pos.x > max_x || pos.y < min_y || pos.y > max_y {
        return false;
    }
    let min_sep_sq = (BALL_DIAMETER + 0.001) * (BALL_DIAMETER + 0.001);
    for b in &state.balls {
        if b.id != 0 && !b.pocketed && (Vec2::new(b.x, b.y) - pos).len_sq() < min_sep_sq {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use boomer_protocol::{BotLevelDto, CheckersColorDto};

    use super::*;
    use crate::local_adapter::LocalSessionAdapter;

    #[test]
    fn offline_lifecycle_transitions_between_home_and_games() {
        let mut app = ClientApp::new(LocalSessionAdapter::new());
        assert_eq!(app.view_model().screen, ScreenView::Home);
        assert_eq!(app.view_model().session_kind, SessionKindDto::Local);

        let changed = app.handle_input(UiInput::StartLocalGame {
            game: GameKindDto::Checkers,
            mode: LocalModeDto::VsBot {
                level: BotLevelDto::Medium,
            },
        });
        assert!(changed);
        match &app.view_model().screen {
            ScreenView::GameShell {
                game,
                checkers: Some(view),
                ..
            } => {
                assert_eq!(*game, GameKindDto::Checkers);
                assert_eq!(view.state.turn, CheckersColorDto::Black);
                assert_eq!(view.state.legal_moves.len(), 7);
            }
            other => panic!("unexpected screen: {other:?}"),
        }

        let changed = app.handle_input(UiInput::ReturnHome);
        assert!(changed);
        assert_eq!(app.view_model().screen, ScreenView::Home);
    }

    #[test]
    fn checkers_click_move_triggers_time_sliced_bot_reply() {
        let mut app = ClientApp::new(LocalSessionAdapter::with_seed(99));
        let _ = app.handle_input(UiInput::StartLocalGame {
            game: GameKindDto::Checkers,
            mode: LocalModeDto::VsBot {
                level: BotLevelDto::Easy,
            },
        });

        assert!(app.handle_input(UiInput::CheckersSelectSquare { square: 11 }));
        assert!(app.handle_input(UiInput::CheckersSelectSquare { square: 15 }));

        for _ in 0..40 {
            let _ = app.tick(16);
        }

        if let ScreenView::GameShell {
            checkers: Some(view),
            ..
        } = &app.view_model().screen
        {
            assert!(!view.state.bot_thinking);
            assert_eq!(view.state.moves.len(), 2);
            assert_eq!(view.state.turn, CheckersColorDto::Black);
        } else {
            panic!("expected checkers shell");
        }
    }

    #[test]
    fn pool_break_shot_animates_and_settles_cleanly() {
        let mut app = ClientApp::new(LocalSessionAdapter::with_seed(77));
        let _ = app.handle_input(UiInput::StartLocalGame {
            game: GameKindDto::Pool,
            mode: LocalModeDto::FreePractice,
        });
        assert!(app.handle_input(UiInput::PoolSetAim { angle: 0.0 }));
        assert!(app.handle_input(UiInput::PoolSetPower { power: 0.9 }));
        assert!(app.handle_input(UiInput::PoolShoot));

        if let ScreenView::GameShell {
            pool: Some(view), ..
        } = &app.view_model().screen
        {
            assert!(view.animating);
        } else {
            panic!("expected pool shell");
        }

        // Advance simulation frames until settled.
        for _ in 0..1200 {
            let _ = app.tick(16);
        }

        if let ScreenView::GameShell {
            pool: Some(view), ..
        } = &app.view_model().screen
        {
            assert!(!view.animating);
            assert!(view.state.turn_number >= 2);
            assert!(view.aim_preview.is_some());
        } else {
            panic!("expected pool shell");
        }
        assert_eq!(app.pool_frame(0.0).len(), POOL_FRAME_LEN);
    }

    #[test]
    fn checkers_rejects_free_practice_mode() {
        let mut app = ClientApp::new(LocalSessionAdapter::new());
        let changed = app.handle_input(UiInput::StartLocalGame {
            game: GameKindDto::Checkers,
            mode: LocalModeDto::FreePractice,
        });
        assert!(changed);
        assert_eq!(app.view_model().screen, ScreenView::Home);
        assert_eq!(app.view_model().last_error, Some(ErrorCode::Invalid));
    }

    #[test]
    fn chess_click_move_and_stockfish_bot_reply_via_uci() {
        let mut app = ClientApp::new(LocalSessionAdapter::with_seed(42));
        let _ = app.handle_input(UiInput::StartLocalGame {
            game: GameKindDto::Chess,
            mode: LocalModeDto::VsBot {
                level: BotLevelDto::Medium,
            },
        });

        // White plays e2 (12) -> e4 (28).
        assert!(app.handle_input(UiInput::ChessSelectSquare { square: 12 }));
        assert!(app.handle_input(UiInput::ChessSelectSquare { square: 28 }));

        if let ScreenView::GameShell {
            chess: Some(view), ..
        } = &app.view_model().screen
        {
            assert!(view.state.bot_thinking);
            assert_eq!(view.state.turn, ChessColorDto::Black);
            assert_eq!(view.state.moves, vec!["e4".to_owned()]);
        } else {
            panic!("expected chess shell");
        }

        // Stockfish worker returns e7e5.
        assert!(app.handle_input(UiInput::ChessApplyBotMove {
            uci: "e7e5".to_owned(),
        }));
        if let ScreenView::GameShell {
            chess: Some(view), ..
        } = &app.view_model().screen
        {
            assert!(!view.state.bot_thinking);
            assert_eq!(view.state.turn, ChessColorDto::White);
            assert_eq!(view.state.moves, vec!["e4".to_owned(), "e5".to_owned()]);
        } else {
            panic!("expected chess shell");
        }
    }

    #[test]
    fn chess_rejects_free_practice_mode() {
        let mut app = ClientApp::new(LocalSessionAdapter::new());
        let changed = app.handle_input(UiInput::StartLocalGame {
            game: GameKindDto::Chess,
            mode: LocalModeDto::FreePractice,
        });
        assert!(changed);
        assert_eq!(app.view_model().screen, ScreenView::Home);
        assert_eq!(app.view_model().last_error, Some(ErrorCode::Invalid));
    }

    #[test]
    fn online_invalid_pool_cue_drop_clears_cue_preview_and_keeps_cue_visible() {
        use crate::bridge_adapter::BridgeTransport;
        use boomer_domain::Seat;
        use boomer_domain::pool::{PoolGame, PoolSettings};

        let mut app = ClientApp::new(BridgeTransport::new());
        app.enter_remote_game(GameKindDto::Pool, RemoteRole::Seat1);
        let game = PoolGame::new(Seat::One, PoolSettings::default(), false, 7);
        let balls = game
            .balls()
            .iter()
            .map(|b| boomer_protocol::PoolBallDto {
                id: b.id,
                x: b.pos.x,
                y: b.pos.y,
                pocketed: b.pocketed,
            })
            .collect();
        let state = PoolStateDto {
            balls,
            active_seat: SeatDto::One,
            groups: [None, None],
            pocketed_by_seat: [Vec::new(), Vec::new()],
            is_break_shot: true,
            ball_in_hand: true,
            ball_in_hand_behind_line: true,
            is_on_eight_ball: false,
            free_practice: false,
            turn_number: 1,
            settings: PoolSettingsDto::default(),
            turn_ms_left: 30_000,
            last_fouls: Vec::new(),
            last_potted: Vec::new(),
            reracked: false,
            bot_thinking: false,
            outcome: None,
        };
        app.transport_mut()
            .push_inbound(ServerMessage::PoolSnapshot { state });
        assert!(app.poll_transport());

        // Drag cue ball to an invalid spot past the head-string line.
        assert!(app.handle_input(UiInput::PoolPreviewCue { x: 1.5, y: 0.635 }));
        if let ScreenView::GameShell {
            pool: Some(view), ..
        } = &app.view_model().screen
        {
            assert!(view.cue_preview.is_some());
        } else {
            panic!("expected pool shell");
        }

        // Dropping emits PoolPlaceCue then PoolCancelCuePreview; server rejects with Error.
        assert!(app.handle_input(UiInput::PoolPlaceCue { x: 1.5, y: 0.635 }));
        let _ = app.handle_input(UiInput::PoolCancelCuePreview);
        app.transport_mut().push_inbound(ServerMessage::Error {
            code: ErrorCode::IllegalAction,
            re: "pool.place_cue".to_owned(),
        });
        assert!(app.poll_transport());

        // Cue preview MUST be cleared so the cue stick remains visible for aiming!
        if let ScreenView::GameShell {
            pool: Some(view), ..
        } = &app.view_model().screen
        {
            assert!(view.cue_preview.is_none());
            assert!(view.aim_preview.is_some());
        } else {
            panic!("expected pool shell");
        }
    }

    #[test]
    fn offline_backgammon_stage_undo_confirm_and_bot_reply() {
        let mut app = ClientApp::new(LocalSessionAdapter::new());
        assert!(app.handle_input(UiInput::StartLocalGame {
            game: GameKindDto::Backgammon,
            mode: LocalModeDto::VsBot {
                level: BotLevelDto::Medium,
            },
        }));

        // Stage all dice using BackgammonQuickStep, then undo one, re-stage, and confirm!
        let mut guard = 0;
        loop {
            let (can_confirm, first_selectable) = match &app.view_model().screen {
                ScreenView::GameShell {
                    backgammon: Some(view),
                    ..
                } => (view.can_confirm, view.selectable_points.first().copied()),
                _ => panic!("expected backgammon game shell"),
            };
            if can_confirm {
                break;
            }
            let pt = first_selectable.expect("must have selectable point");
            assert!(app.handle_input(UiInput::BackgammonQuickStep { point: pt }));
            guard += 1;
            assert!(guard <= 4);
        }

        // Undo one step -> can_confirm becomes false, can_undo stays true or false.
        assert!(app.handle_input(UiInput::BackgammonUndoStep));
        let next_pt = match &app.view_model().screen {
            ScreenView::GameShell {
                backgammon: Some(view),
                ..
            } => {
                assert!(!view.can_confirm);
                view.selectable_points[0]
            }
            _ => panic!("expected backgammon view"),
        };
        assert!(app.handle_input(UiInput::BackgammonQuickStep { point: next_pt }));

        // Confirm completed turn -> submits turn to LocalSessionAdapter and starts bot think.
        assert!(app.handle_input(UiInput::BackgammonConfirmTurn));

        // Advance time until the bot completes its reply.
        for _ in 0..40 {
            app.tick(50);
        }

        match &app.view_model().screen {
            ScreenView::GameShell {
                backgammon: Some(view),
                ..
            } => {
                assert!(view.state.moves.len() >= 2);
                assert!(!view.state.bot_thinking);
            }
            _ => panic!("expected backgammon shell after bot reply"),
        }
    }
}
