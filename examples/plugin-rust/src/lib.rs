//! Tic-tac-toe against a computer that never loses.
//!
//! Every press on the board is one run of [`run`]: the server hands over what was pressed together with the state the
//! last run left behind, and gets back a new card and a new state.

use hubbub_plugin_sdk::{plugin::Person, prelude::*};
use serde::{Deserialize, Serialize};

hubbub_plugin_sdk::plugin! {
    manifest: "//! name: Tic-tac-toe
//! name.vi: Cờ ba ô
//! icon: ❎
//! about: Play against a computer that never loses
//! about.vi: Đấu với máy, mà máy thì không bao giờ thua
//! command: /ttt - Start a game
//! command.vi: /ttt - Mở ván mới
",
    run: run,
}

const LINES: [[usize; 3]; 8] =
    [[0, 1, 2], [3, 4, 5], [6, 7, 8], [0, 3, 6], [1, 4, 7], [2, 5, 8], [0, 4, 8], [2, 4, 6]];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Side {
    Person,
    Computer,
}

impl Side {
    fn other(self) -> Self {
        match self {
            Self::Person => Self::Computer,
            Self::Computer => Self::Person,
        }
    }

    fn mark(self) -> &'static str {
        match self {
            Self::Person => "✕",
            Self::Computer => "◯",
        }
    }
}

type Board = [Option<Side>; 9];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Game {
    player: String,
    name: String,
    board: Board,
}

fn run(input: Invocation) -> Result<PluginOutput, String> {
    let game = match &input.event {
        PluginEvent::Command { .. } => Game::new(&input.actor),
        PluginEvent::Action { id, .. } => {
            let mut game: Game = serde_json::from_value(input.state).map_err(|e| e.to_string())?;
            if input.actor.id != game.player {
                let toast = match input.lang {
                    Lang::En => format!("This is {}’s game. Start your own with /ttt", game.name),
                    Lang::Vi => format!("Ván này của {}. Gõ /ttt để mở ván của bạn", game.name),
                };
                return Ok(PluginOutput { toast: Some(toast), ..Default::default() });
            }
            match id.parse() {
                Ok(cell) => game.play(cell),
                Err(_) => game = Game::new(&input.actor),
            }
            game
        }
        PluginEvent::Message { .. } => return Err("This plugin only has the command /ttt".into()),
    };
    Ok(PluginOutput { card: Some(game.card(input.lang)), state: Some(json!(game)), ..Default::default() })
}

impl Game {
    fn new(player: &Person) -> Self {
        Self { player: player.id.clone(), name: player.name.clone(), board: [None; 9] }
    }

    /// The person's move, followed by the computer's.
    fn play(&mut self, cell: usize) {
        if self.is_over() || self.board.get(cell) != Some(&None) {
            return;
        }
        self.board[cell] = Some(Side::Person);
        if !self.is_over() {
            self.board[best_move(self.board)] = Some(Side::Computer);
        }
    }

    fn is_over(&self) -> bool {
        winning_line(&self.board).is_some() || self.board.iter().all(Option::is_some)
    }

    fn card(&self, lang: Lang) -> Card {
        let line = winning_line(&self.board);
        let over = self.is_over();
        let cells = self
            .board
            .iter()
            .enumerate()
            .map(|(i, side)| Cell {
                // Cells without an id cannot be pressed.
                id: if side.is_none() && !over { i.to_string() } else { String::new() },
                label: side.map(Side::mark).unwrap_or_default().into(),
                tone: if line.is_some_and(|l| l.contains(&i)) { Tone::Accent } else { Tone::Normal },
            })
            .collect();
        let text = match (lang, line.and_then(|l| self.board[l[0]]), over) {
            (Lang::En, Some(Side::Computer), _) => "The computer wins. It always does.",
            (Lang::En, Some(Side::Person), _) => "You win!",
            (Lang::En, None, true) => "A draw. Better than that is not possible.",
            (Lang::En, None, false) => "Your turn, you play ✕",
            (Lang::Vi, Some(Side::Computer), _) => "Máy thắng. Lúc nào cũng vậy.",
            (Lang::Vi, Some(Side::Person), _) => "Bạn thắng!",
            (Lang::Vi, None, true) => "Hoà. Không thể tốt hơn thế được đâu.",
            (Lang::Vi, None, false) => "Tới lượt bạn, bạn đi ✕",
        };
        let mut blocks =
            vec![Block::Grid { columns: 3, cells }, Block::Text { text: text.into(), tone: Tone::Normal }];
        if over {
            let label = match lang {
                Lang::En => "Play again",
                Lang::Vi => "Chơi lại",
            };
            let again = Button { id: "again".into(), label: label.into(), tone: Tone::Accent, disabled: false };
            blocks.push(Block::Buttons { items: vec![again] });
        }
        Card { title: None, blocks }
    }
}

fn winning_line(board: &Board) -> Option<[usize; 3]> {
    LINES.into_iter().find(|[a, b, c]| board[*a].is_some() && board[*a] == board[*b] && board[*b] == board[*c])
}

/// Where the computer should go. The board must have a free cell.
fn best_move(board: Board) -> usize {
    let free = (0..9).filter(|&i| board[i].is_none());
    free.max_by_key(|&i| -outlook(with(board, i, Side::Computer), Side::Person)).unwrap_or(0)
}

/// How the game ends for `turn` when both play as well as possible. Winning sooner is worth more.
fn outlook(board: Board, turn: Side) -> i32 {
    let free = board.iter().filter(|c| c.is_none()).count() as i32;
    if winning_line(&board).is_some() {
        return -(free + 1);
    }
    let moves = (0..9).filter(|&i| board[i].is_none());
    moves.map(|i| -outlook(with(board, i, turn), turn.other())).max().unwrap_or(0)
}

fn with(mut board: Board, cell: usize, side: Side) -> Board {
    board[cell] = Some(side);
    board
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game() -> Game {
        Game::new(&Person { id: "1".into(), name: "Ann".into() })
    }

    /// Tries everything a person could do.
    fn play_all(game: Game, ends: &mut usize) {
        if game.is_over() {
            let winner = winning_line(&game.board).and_then(|l| game.board[l[0]]);
            assert_ne!(winner, Some(Side::Person), "{game:?}");
            assert!(game.card(Lang::En).check().is_ok());
            *ends += 1;
            return;
        }
        for cell in 0..9 {
            if game.board[cell].is_none() {
                let mut next = game.clone();
                next.play(cell);
                play_all(next, ends);
            }
        }
    }

    #[test]
    fn the_computer_never_loses() {
        let mut ends = 0;
        play_all(game(), &mut ends);
        assert!(ends > 50, "{ends} games");
    }

    #[test]
    fn taken_cells_stay_as_they_are() {
        let mut game = game();
        game.play(4);
        let before = game.clone();
        game.play(4);
        game.play(99);
        assert_eq!(game, before);
    }
}
