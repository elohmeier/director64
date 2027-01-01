//! Director 8.5 Engine Xtra. The position runs from a1 through h8, then
//! the side to move. Keep FEN between calls to retain en passant and castling.
use cozy_chess::{Board, Color, GameStatus, Piece, Square, util::parse_uci_move};

const PIECES: &[u8] = b"KQRBNPkqrbnp";
fn piece(board: &Board, square: Square) -> char {
    let Some(p) = board.piece_on(square) else {
        return 'Z';
    };
    let mut c = char::from(p);
    if board.color_on(square) == Some(Color::White) {
        c = c.to_ascii_uppercase();
    }
    (b'I' + PIECES.iter().position(|&a| a == c as u8).unwrap() as u8) as char
}

fn position(board: &Board) -> String {
    let mut result = String::new();
    for i in 0..64 {
        result.push(piece(board, Square::index(i)));
    }
    result.push(if board.side_to_move() == Color::White {
        '1'
    } else {
        '2'
    });
    result
}

fn decode(bytes: &[u8]) -> Option<Board> {
    if bytes.len() != 65 {
        return None;
    }
    let start = Board::default();
    if bytes == position(&start).as_bytes() {
        return Some(start);
    }
    let mut fen = String::new();
    for rank in bytes[..64].chunks(8).rev() {
        if !fen.is_empty() {
            fen.push('/')
        }
        let mut empty = 0;
        for &c in rank {
            if c == b'Z' {
                empty += 1;
                continue;
            }
            if empty > 0 {
                fen.push((b'0' + empty) as char);
                empty = 0
            }
            fen.push(*PIECES.get(c.checked_sub(b'I')? as usize)? as char);
        }
        if empty > 0 {
            fen.push((b'0' + empty) as char)
        }
    }
    fen.push_str(match bytes[64] {
        b'1' => " w - - 0 1",
        b'2' => " b - - 0 1",
        _ => return None,
    });
    fen.parse().ok()
}

fn feedback(board: &Board, description: &str) -> String {
    let mut text = format!("0,,{},{description}", position(board));
    let side = if board.side_to_move() == Color::White {
        "WHITE"
    } else {
        "BLACK"
    };
    if !board.checkers().is_empty() {
        text += &format!(",ENG_INFO_{side}_KING_IN_CHECK")
    }
    if board.status() == GameStatus::Won {
        text += &format!(",ENG_INFO_{side}_MATE")
    }
    text
}

fn play(board: &mut Board, uci: &str) -> Option<String> {
    let mv = parse_uci_move(board, uci).ok()?;
    if !board.is_legal(mv) {
        return None;
    }
    let from = piece(board, mv.from);
    let to = piece(board, mv.to);
    let mut description = format!("{from}{}", &uci[..4]);
    if board.color_on(mv.to) == Some(board.side_to_move()) {
        let rank = mv.to.rank();
        let file = if mv.from < mv.to { 'f' } else { 'd' };
        description += &format!(" {to}{}{file}{rank}", mv.to);
    } else if to != 'Z' {
        description += &format!(" X{to}{}", mv.to);
    } else if board.piece_on(mv.from) == Some(Piece::Pawn) && mv.from.file() != mv.to.file() {
        description += &format!(" Z{}{}", mv.to.file(), mv.from.rank());
    }
    board.play_unchecked(mv);
    if mv.promotion.is_some() {
        description += &format!(" {}{}", piece(board, mv.to), mv.to)
    }
    Some(feedback(board, &description))
}

// Choose a legal subset of the initial black army matching the requested
// material budget. Keep a pawn shield where the budget allows it. The Xtra's
// original tie-breaking between equivalent armies is unknown.
fn select_material(points: u8) -> Option<String> {
    let board = position(&Board::default());
    let initial = &board.as_bytes()[48..64];
    let costs = [1, 1, 1, 1, 1, 1, 1, 1, 5, 3, 3, 9, 0, 3, 3, 5];
    let mut remaining = points;
    let mut team = [b'Z'; 16];
    team[12] = initial[12];
    for i in [3, 4, 9, 13, 8, 2, 5, 11, 15, 10, 14, 0, 7, 1, 6] {
        let cost = costs[i];
        if cost <= remaining {
            remaining -= cost;
            team[i] = initial[i];
        }
    }
    if remaining != 0 {
        return None;
    }
    Some(format!("0,{}", std::str::from_utf8(&team).ok()?))
}

// The bank displays material missing relative to the standard position.
// New positions and promotions affect this count just like captures.
fn taken_pieces(board: &Board, color: Color) -> String {
    let mut value = 0;
    let mut pieces = String::new();
    let queen_code = if color == Color::White { b'J' } else { b'P' };
    for (offset, (piece, initial, worth)) in [
        (Piece::Queen, 1_u32, 9),
        (Piece::Rook, 2, 5),
        (Piece::Bishop, 2, 3),
        (Piece::Knight, 2, 3),
        (Piece::Pawn, 8, 1),
    ]
    .into_iter()
    .enumerate()
    {
        let missing = initial.saturating_sub(board.colored_pieces(color, piece).len());
        value += missing * worth;
        let code = (queen_code + offset as u8) as char;
        pieces.extend(std::iter::repeat_n(code, missing as usize));
    }
    format!("{value},{pieces}")
}

pub(super) fn call(state: &mut [u8; 128], name: &[u8], arg: Option<&[u8]>) -> Option<String> {
    if name.eq_ignore_ascii_case(b"exit") && arg.is_none() {
        state.fill(0);
        return Some(String::new());
    }
    if name.eq_ignore_ascii_case(b"selectmaterial") {
        return select_material(std::str::from_utf8(arg?).ok()?.parse().ok()?);
    }
    if name.eq_ignore_ascii_case(b"setplaystrength") {
        state[127] = std::str::from_utf8(arg?).ok()?.parse().ok()?;
        return Some(String::new());
    }
    let mut board = if (name.eq_ignore_ascii_case(b"init") || name.eq_ignore_ascii_case(b"newgame"))
        && arg.is_none()
    {
        Board::default()
    } else if name.eq_ignore_ascii_case(b"newposition") {
        decode(arg?)?
    } else {
        let end = state.iter().position(|&c| c == 0)?;
        std::str::from_utf8(&state[..end]).ok()?.parse().ok()?
    };
    if name.eq_ignore_ascii_case(b"gettakenpieces") && arg.is_none() {
        let white = taken_pieces(&board, Color::White);
        let black = taken_pieces(&board, Color::Black);
        return Some(format!("{white},{black}"));
    }
    let result = if name.eq_ignore_ascii_case(b"move") {
        let uci = std::str::from_utf8(arg?).ok()?;
        if !uci.is_ascii() {
            return None;
        }
        play(&mut board, uci)
            .unwrap_or_else(|| format!("1,ENG_ERROR_ILLEGAL_MOVE,{},", position(&board)))
    } else if [b"newposition".as_slice(), b"newgame", b"status", b"init"]
        .iter()
        .any(|m| name.eq_ignore_ascii_case(m))
    {
        feedback(&board, "")
    } else {
        return None;
    };
    let fen = board.to_string();
    if fen.len() >= 127 {
        return None;
    }
    state[..fen.len()].copy_from_slice(fen.as_bytes());
    state[fen.len()] = 0;
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_has_requested_value_and_one_king() {
        for points in 0..=39 {
            let army = select_material(points).unwrap();
            let pieces = army.strip_prefix("0,").unwrap();
            assert_eq!(pieces.len(), 16);
            assert_eq!(pieces.matches('O').count(), 1);
            let value: u8 = pieces
                .bytes()
                .map(|b| match b {
                    b'O' | b'Z' => 0,
                    b'P' => 9,
                    b'Q' => 5,
                    b'R' | b'S' => 3,
                    b'T' => 1,
                    _ => panic!(),
                })
                .sum();
            assert_eq!(value, points);
        }
        assert!(select_material(40).is_none());
    }

    #[test]
    fn illegal_move_preserves_board_and_turn() {
        let mut state = [0; 128];
        let start = call(&mut state, b"init", None).unwrap();
        let reply = call(&mut state, b"move", Some(b"e2e5")).unwrap();
        assert!(reply.starts_with("1,"));
        assert_eq!(call(&mut state, b"status", None).unwrap(), start);
        assert!(call(&mut state, b"newposition", Some(&[b'Z'; 65])).is_none());
        assert_eq!(call(&mut state, b"status", None).unwrap(), start);
        assert!(call(&mut state, b"unknown", None).is_none());
    }

    #[test]
    fn reports_mate_after_legal_moves() {
        let mut state = [0; 128];
        let board = position(&Board::default());
        let mut reply = call(&mut state, b"newPosition", Some(board.as_bytes())).unwrap();
        assert!(reply.starts_with("0,,"));
        for (mv, description) in [
            ("f2f3", "Nf2f3"),
            ("e7e5", "Te7e5"),
            ("g2g4", "Ng2g4"),
            ("d8h4", "Pd8h4"),
        ] {
            reply = call(&mut state, b"move", Some(mv.as_bytes())).unwrap();
            assert_eq!(reply.split(',').nth(3), Some(description));
        }
        assert!(reply.ends_with(",ENG_INFO_WHITE_KING_IN_CHECK,ENG_INFO_WHITE_MATE"));
        call(&mut state, b"exit", None).unwrap();
        assert!(call(&mut state, b"status", None).is_none());
    }

    #[test]
    fn reports_missing_material_for_each_side() {
        let mut state = [0; 128];
        let captures = |state: &mut _| call(state, b"getTakenPieces", None).unwrap();
        call(&mut state, b"init", None).unwrap();
        assert_eq!(captures(&mut state), "0,,0,");
        for (uci, expected) in [
            ("e2e4", "0,,0,"),
            ("d7d5", "0,,0,"),
            ("e4d5", "0,,1,T"),
            ("d8d5", "1,N,1,T"),
            ("b1c3", "1,N,1,T"),
            ("d5d2", "2,NN,1,T"),
            ("d1d2", "2,NN,10,PT"),
            ("a1a1", "2,NN,10,PT"),
        ] {
            call(&mut state, b"move", Some(uci.as_bytes())).unwrap();
            assert_eq!(captures(&mut state), expected);
        }
        call(&mut state, b"newGame", None).unwrap();
        assert_eq!(captures(&mut state), "0,,0,");
        for uci in ["e2e4", "a7a6", "e4e5", "d7d5", "e5d6"] {
            call(&mut state, b"move", Some(uci.as_bytes())).unwrap();
        }
        assert_eq!(captures(&mut state), "0,,1,T");

        let custom = "ZZZJIZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZNZZZZZZZZZZZZZZO1";
        call(&mut state, b"newPosition", Some(custom.as_bytes())).unwrap();
        assert_eq!(captures(&mut state), "29,KKLLMMNNNNNNN,39,PQQRRSSTTTTTTTT");
        call(&mut state, b"move", Some(b"a7a8r")).unwrap();
        assert_eq!(captures(&mut state), "25,KLLMMNNNNNNNN,39,PQQRRSSTTTTTTTT");
    }

    #[test]
    fn board_roundtrip_and_capture() {
        let mut board = Board::default();
        play(&mut board, "e2e4").unwrap();
        play(&mut board, "d7d5").unwrap();
        assert!(play(&mut board, "e4d5").unwrap().ends_with(",Ne4d5 XTd5"));
        let encoded = position(&board);
        assert_eq!(position(&decode(encoded.as_bytes()).unwrap()), encoded);
    }
}
