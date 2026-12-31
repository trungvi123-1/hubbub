//! name: Five in a row
//! name.vi: Cờ caro
//! icon: ⭕
//! about: Play right in the chat. The first to line up five wins
//! about.vi: Chơi caro ngay trong khung chat, năm quân liên tiếp là thắng
//! command: /gomoku - Start a game, whoever presses first goes first
//! command.vi: /gomoku - Mở ván mới, ai bấm trước đi trước

const SIZE = 10;

fn command(ctx) {
    let board = [];
    board.pad(SIZE * SIZE, 0);
    let state = #{ board: board, turn: 1, players: ["", ""], names: ["", ""], last: -1, line: [], winner: 0, moves: 0 };
    #{ card: view(state), state: state }
}

fn action(ctx) {
    let state = ctx.state;
    if ctx.action == "again" {
        return command(ctx);
    }
    if state.winner != 0 {
        return #{ toast: tr("This game is over", #{ vi: "Ván này xong rồi" }) };
    }
    let side = state.turn - 1;
    // The first to press plays X, the next person plays O.
    if state.players[side] == "" {
        if state.players[1 - side] == ctx.me.id {
            return #{ toast: tr("Wait for someone else to join", #{ vi: "Đợi một người khác vào đánh nhé" }) };
        }
        state.players[side] = ctx.me.id;
        state.names[side] = ctx.me.name;
    }
    if state.players[side] != ctx.me.id {
        if state.players.contains(ctx.me.id) {
            return #{ toast: tr("It’s not your turn yet", #{ vi: "Chưa tới lượt bạn" }) };
        }
        return #{ toast: tr("This game already has two players", #{ vi: "Ván này đủ hai người rồi" }) };
    }
    let at = parse_int(ctx.action);
    if state.board[at] != 0 {
        return #{ toast: tr("That square is taken", #{ vi: "Ô này có quân rồi" }) };
    }
    state.board[at] = state.turn;
    state.last = at;
    state.moves += 1;
    state.line = five(state.board, at, state.turn);
    if !state.line.is_empty() {
        state.winner = state.turn;
    } else if state.moves == SIZE * SIZE {
        state.winner = 3;
    } else {
        state.turn = 3 - state.turn;
    }
    #{ card: view(state), state: state }
}

/// The five or more pieces in a row through the last move, or an empty list.
fn five(board, at, side) {
    let n = SIZE;
    let x0 = at % n;
    let y0 = at / n;
    for d in [[1, 0], [0, 1], [1, 1], [1, -1]] {
        let line = [at];
        for sign in [1, -1] {
            let x = x0 + d[0] * sign;
            let y = y0 + d[1] * sign;
            while x >= 0 && x < n && y >= 0 && y < n && board[y * n + x] == side {
                line.push(y * n + x);
                x += d[0] * sign;
                y += d[1] * sign;
            }
        }
        if line.len() >= 5 { return line; }
    }
    []
}

fn player(name) {
    if name == "" { tr("waiting for a player", #{ vi: "chờ người chơi" }) } else { name }
}

fn view(state) {
    let over = state.winner != 0;
    let cells = [];
    for (piece, i) in state.board {
        if piece == 0 {
            cells.push(cell(if over { "" } else { i.to_string() }, ""));
        } else {
            let tone = if state.line.contains(i) { "good" } else if i == state.last { "warn" }
                else if piece == 1 { "accent" } else { "bad" };
            cells.push(cell("", if piece == 1 { "✕" } else { "◯" }, tone));
        }
    }
    let x = player(state.names[0]);
    let o = player(state.names[1]);
    let status = switch state.winner {
        0 => {
            let next = if state.turn == 1 { `✕ (${x})` } else { `◯ (${o})` };
            text(tr(`Next: ${next}`, #{ vi: `Tới lượt ${next}` }))
        }
        3 => text(tr("A draw! The board is full.", #{ vi: "Hoà! Bàn cờ đã kín." }), "warn"),
        _ => {
            let name = state.names[state.winner - 1];
            text(tr(`🏆 ${name} won after ${state.moves} moves`, #{ vi: `🏆 ${name} thắng sau ${state.moves} nước` }), "good")
        }
    };
    let blocks = [text(tr(`✕ ${x} against ◯ ${o}`, #{ vi: `✕ ${x} gặp ◯ ${o}` }), "muted"), grid(SIZE, cells), status];
    if over { blocks.push(buttons([button("again", tr("New game", #{ vi: "Ván mới" }), "accent")])); }
    card(tr("Five in a row", #{ vi: "Cờ caro" }), blocks)
}
