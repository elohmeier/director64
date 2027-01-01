//! Sumo, Acker and Thron Xtra board protocols for Director 8.5. Board positions use
//! rank-major cells, followed by the side to move. The starting positions,
//! feedback and move lists were observed from the original Xtras under Wine.

const SUMO_RANKS: [usize; 9] = [1, 3, 5, 7, 9, 7, 5, 3, 1];
const SUMO_START: &[u8] = b"ZZZZZZZZZZZZIZZZZZZZZZZZZZZZOZZZZZZZZZZZZ1";
const ACKER_START: &[u8] = b"ZZZZNNNNZZZZZZZZZZZZZZZZTTTTZZZZ1";
// Rotate starts observed from independent Thron games without consuming
// the movie's random stream. Cells are indexed from a1 to h8.
const THRON_STARTS: [[u8; 65]; 3] = [
    thron_start(8, 15, 0, 7),
    thron_start(10, 58, 59, 11),
    thron_start(8, 31, 23, 0),
];

const fn thron_start(white: usize, black: usize, goal: usize, other: usize) -> [u8; 65] {
    let mut board = [EMPTY; 65];
    board[white] = b'I';
    board[black] = b'O';
    board[goal] = b'U';
    board[other] = b'V';
    board[64] = b'1';
    board
}

const EMPTY: u8 = b'Z';
const END_OF_BOARD: usize = 65;
const EN_PASSANT: usize = END_OF_BOARD;
const LAST_MOVE: usize = EN_PASSANT + 1;
const LAST_INFO: usize = LAST_MOVE + 16;
const STRENGTH: usize = LAST_INFO + 1;
const START_INDEX: usize = STRENGTH + 1;
const OUTCOME_READY: usize = START_INDEX + 1;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Variant {
    Sumo,
    Thron,
    Acker,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Square {
    file: i8,
    rank: i8,
}

impl Square {
    fn offset(self, file: i8, rank: i8) -> Self {
        Self {
            file: self.file + file,
            rank: self.rank + rank,
        }
    }

    fn parse(name: &[u8]) -> Option<Self> {
        let &[file, rank] = name else { return None };
        let file = (file.to_ascii_lowercase() as i8).wrapping_sub(b'a' as i8);
        let rank = (rank as i8).wrapping_sub(b'1' as i8);
        ((0..9).contains(&file) && (0..9).contains(&rank)).then_some(Self { file, rank })
    }

    fn name(self) -> String {
        String::from_utf8(vec![b'a' + self.file as u8, b'1' + self.rank as u8]).unwrap()
    }

    fn distance(self, other: Self) -> u8 {
        self.file
            .abs_diff(other.file)
            .max(self.rank.abs_diff(other.rank))
    }
}

impl Variant {
    fn start(self) -> &'static [u8] {
        match self {
            Self::Sumo => SUMO_START,
            Self::Thron => &THRON_STARTS[0],
            Self::Acker => ACKER_START,
        }
    }

    fn size(self) -> usize {
        self.start().len() - 1
    }

    fn piece(self, side: u8) -> u8 {
        match (self, side) {
            (Self::Sumo | Self::Thron, b'1') => b'I',
            (Self::Sumo | Self::Thron, _) => b'O',
            (Self::Acker, b'1') => b'N',
            (Self::Acker, _) => b'T',
        }
    }

    fn index(self, s: Square) -> Option<usize> {
        let rank = usize::try_from(s.rank).ok()?;
        let file = usize::try_from(s.file).ok()?;
        match self {
            Self::Thron => (rank < 8 && file < 8).then_some(rank * 8 + file),
            Self::Acker => (rank < 8 && file < 4).then_some(rank * 4 + file),
            Self::Sumo => {
                let width = *SUMO_RANKS.get(rank)?;
                let left = (9 - width) / 2;
                (left..left + width)
                    .contains(&file)
                    .then(|| SUMO_RANKS[..rank].iter().sum::<usize>() + file - left)
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Move {
    from: Square,
    to: Square,
}

#[derive(Clone, Copy)]
struct Board {
    variant: Variant,
    cells: [u8; END_OF_BOARD],
    // The pawn that last advanced two ranks, if still available for capture.
    en_passant: Option<Square>,
}

fn throne(side: u8) -> u8 {
    if side == b'1' { b'U' } else { b'V' }
}

fn opposite(side: u8) -> u8 {
    if side == b'1' { b'2' } else { b'1' }
}

impl Board {
    fn new(variant: Variant, position: &[u8]) -> Self {
        let mut cells = [0; END_OF_BOARD];
        cells[..position.len()].copy_from_slice(position);
        Self {
            variant,
            cells,
            en_passant: None,
        }
    }

    fn side(self) -> u8 {
        self.cells[self.variant.size()]
    }

    fn turn(&mut self) {
        let side = self.side();
        self.cells[self.variant.size()] = opposite(side);
    }

    fn positions(self) -> String {
        String::from_utf8_lossy(&self.cells[..=self.variant.size()]).into_owned()
    }

    fn on(self, sq: Square) -> Option<u8> {
        Some(self.cells[self.variant.index(sq)?])
    }

    fn find(self, piece: u8) -> impl Iterator<Item = Square> {
        (0..9).flat_map(move |file| {
            (0..9).filter_map(move |rank| {
                let square = Square { file, rank };
                (self.on(square) == Some(piece)).then_some(square)
            })
        })
    }

    fn moves(self, from: Option<Square>) -> Vec<Move> {
        let side = self.side();
        let own = self.variant.piece(side);
        let enemy = self.variant.piece(opposite(side));
        let mut moves = Vec::new();
        for origin in self
            .find(own)
            .filter(|s| from.is_none_or(|from| from == *s))
        {
            let mut add = |to| moves.push(Move { from: origin, to });
            match self.variant {
                Variant::Sumo | Variant::Thron => {
                    let Some(other) = self.find(enemy).next() else {
                        break;
                    };
                    for file in -1..=1 {
                        for rank in -1..=1 {
                            let to = origin.offset(file, rank);
                            let can_land = self.on(to).is_some_and(|p| {
                                p == EMPTY || (self.variant == Variant::Thron && p == throne(side))
                            });
                            if can_land && to.distance(other) > 1 {
                                add(to);
                            }
                        }
                    }
                }
                Variant::Acker => {
                    let (step, home) = if side == b'1' { (1, 1) } else { (-1, 6) };
                    let forward = origin.offset(0, step);
                    if self.on(forward) == Some(EMPTY) {
                        let double = origin.offset(0, 2 * step);
                        if origin.rank == home && self.on(double) == Some(EMPTY) {
                            add(double);
                        }
                        add(forward);
                    }
                    for file in [-1, 1] {
                        let to = origin.offset(file, step);
                        if self.on(to) == Some(enemy)
                            || (self.on(to) == Some(EMPTY)
                                && self.en_passant == Some(origin.offset(file, 0)))
                        {
                            add(to);
                        }
                    }
                }
            }
        }
        moves
    }

    fn play(&mut self, mv: Move) -> (String, Info) {
        let from = self.variant.index(mv.from).unwrap();
        let to = self.variant.index(mv.to).unwrap();
        let piece = self.cells[from];
        let taken = self.cells[to];
        let mut description = format!("{}{}{}", char::from(piece), mv.from.name(), mv.to.name());
        self.cells[to] = piece;
        self.cells[from] = EMPTY;
        self.en_passant = None;
        let info = match self.variant {
            Variant::Thron => Info::None,
            Variant::Acker => {
                if taken != EMPTY {
                    description += &format!(" X{}{}", char::from(taken), mv.to.name());
                    Info::Capture
                } else if mv.from.file != mv.to.file {
                    let capture = Square {
                        file: mv.to.file,
                        rank: mv.from.rank,
                    };
                    self.cells[self.variant.index(capture).unwrap()] = EMPTY;
                    description += &format!(" Z{}", capture.name());
                    Info::EnPassant
                } else if mv.from.rank.abs_diff(mv.to.rank) == 2 {
                    self.en_passant = Some(mv.to);
                    Info::DoubleStep
                } else {
                    Info::None
                }
            }
            Variant::Sumo => {
                let enemy = self.variant.piece(opposite(self.side()));
                let opposing = |s: Square, other: Square| {
                    (s.file == other.file && s.rank.abs_diff(other.rank) == 2)
                        || (s.rank == other.rank && s.file.abs_diff(other.file) == 2)
                };
                let other = self.find(enemy).next().unwrap();
                if opposing(mv.to, other) && !opposing(mv.from, other) {
                    Info::TakeOpposition
                } else {
                    Info::None
                }
            }
        };
        self.turn();
        (description, info)
    }

    fn mate(self) -> bool {
        match self.variant {
            Variant::Sumo => self.moves(None).is_empty(),
            Variant::Thron => !self.cells.contains(&throne(opposite(self.side()))),
            Variant::Acker => self
                .find(self.variant.piece(opposite(self.side())))
                .any(|s| s.rank == if self.side() == b'1' { 0 } else { 7 }),
        }
    }

    fn evaluate(self) -> i32 {
        let mut own = self.find(self.variant.piece(self.side()));
        let mut enemy = self.find(self.variant.piece(opposite(self.side())));
        if self.variant == Variant::Thron {
            let cost = |king: Square, side| {
                let goal = self.find(throne(side)).next().unwrap();
                i32::from(king.distance(goal))
            };
            return cost(enemy.next().unwrap(), opposite(self.side()))
                - cost(own.next().unwrap(), self.side());
        }
        if self.variant == Variant::Sumo {
            let centrality = |s: Square| i32::from(s.file.abs_diff(4) + s.rank.abs_diff(4));
            return enemy.map(centrality).sum::<i32>() - own.map(centrality).sum::<i32>();
        }
        let (home, other) = if self.side() == b'1' { (1, 6) } else { (6, 1) };
        let advancement = |s: Square, home: i8| 20 + i32::from(s.rank.abs_diff(home)) * 3;
        own.map(|s| advancement(s, home)).sum::<i32>()
            - enemy.map(|s| advancement(s, other)).sum::<i32>()
    }

    fn search(self, depth: u8, mut alpha: i32, beta: i32) -> i32 {
        if self.mate() {
            return -1000 - i32::from(depth);
        }
        if depth == 0 {
            return self.evaluate();
        }
        let moves = self.moves(None);
        if moves.is_empty() {
            return self.evaluate();
        }
        for mv in moves {
            let mut reply = self;
            reply.play(mv);
            let score = -reply.search(depth - 1, -beta, -alpha);
            if score >= beta {
                return score;
            }
            alpha = alpha.max(score);
        }
        alpha
    }

    fn strongest(self, strength: u8) -> Option<Move> {
        // Prefer a straight king step among equally fast paths to a throne.
        let score = |mv: &Move| {
            let mut reply = self;
            reply.play(*mv);
            let value = -reply.search(strength.div_ceil(2).min(4), -2000, 2000);
            let straight = self.variant == Variant::Thron
                && (mv.from.file == mv.to.file || mv.from.rank == mv.to.rank);
            (value, straight)
        };
        self.moves(None).into_iter().max_by_key(score)
    }
}

#[derive(Clone, Copy)]
#[repr(u8)]
enum Info {
    None,
    DoubleStep,
    Capture,
    EnPassant,
    TakeOpposition,
}

impl Info {
    fn from_byte(byte: u8) -> Self {
        match byte {
            1 => Self::DoubleStep,
            2 => Self::Capture,
            3 => Self::EnPassant,
            4 => Self::TakeOpposition,
            _ => Self::None,
        }
    }
}

fn feedback(
    board: Board,
    error: (u8, &str),
    description: &str,
    info: Info,
    outcome_ready: bool,
) -> String {
    let (side, previous) = if board.side() == b'1' {
        ("WHITE", "BLACK")
    } else {
        ("BLACK", "WHITE")
    };
    let mut result = format!(
        "{},{},{},{description}",
        error.0,
        error.1,
        board.positions()
    );
    match info {
        Info::None => {}
        Info::Capture => {
            result += &format!(
                ",ENG_INFO_{previous}_TAKES_{side}_PIECE,ENG_INFO_{previous}_TAKES_{side}_PAWN"
            )
        }
        Info::EnPassant => result += &format!(",ENG_INFO_{previous}_EN_PASSANT"),
        Info::DoubleStep => result += &format!(",ENG_INFO_{previous}_DOUBLE_STEP"),
        Info::TakeOpposition => result += &format!(",ENG_INFO_{previous}_KING_TAKES_OPPOSITION"),
    }
    if outcome_ready && board.mate() {
        result += &format!(",ENG_INFO_{side}_MATE");
    } else if outcome_ready && board.variant == Variant::Acker {
        if board
            .find(board.variant.piece(board.side()))
            .next()
            .is_none()
        {
            result += &format!(",ENG_INFO_{side}_NO_MATERIAL");
        } else if board.moves(None).is_empty() {
            let mut reversed = board;
            reversed.turn();
            if reversed.moves(None).is_empty() {
                result += ",ENG_INFO_BOTH_STALEMATE";
            } else {
                result += &format!(",ENG_INFO_{side}_STALEMATE");
            }
        }
    }
    if result.bytes().filter(|&b| b == b',').count() == 3 {
        result += ",ENG_INFO_NULL";
    }
    result
}

const OK: (u8, &str) = (0, "ENG_ERR_OK");
const ILLEGAL: (u8, &str) = (10, "ENG_ERR_ILLEGAL");

fn validate_position(variant: Variant, position: &[u8]) -> Result<(), (u8, &'static str)> {
    let size = variant.size();
    if variant == Variant::Thron {
        if position.len() < size {
            return Err((76, "ENG_ERR_BOARD_TOO_SHORT"));
        }
        if position.len() == size {
            return Err((78, "ENG_ERR_SIDE_TO_MOVE_MISSING"));
        }
        for (piece, error) in [
            (b'I', (80, "ENG_ERR_ILLEGAL_POSITION_NO_WHITE_KING")),
            (b'O', (81, "ENG_ERR_ILLEGAL_POSITION_NO_BLACK_KING")),
            (b'U', (82, "ENG_ERR_ILLEGAL_POSITION_NO_WHITE_THRON")),
            (b'V', (83, "ENG_ERR_ILLEGAL_POSITION_NO_BLACK_THRON")),
        ] {
            if !position[..size].contains(&piece) {
                return Err(error);
            }
        }
        if position[..size].iter().filter(|&&b| b == EMPTY).count() != 60 {
            return Err(ILLEGAL);
        }
    }
    if position.len() != size + 1 {
        return Err(if variant == Variant::Acker {
            (76, "ENG_ERR_BOARD_TOO_SHORT")
        } else {
            (75, "ENG_ERR_INVALID_SQUARE")
        });
    }
    let white = variant.piece(b'1');
    let black = variant.piece(b'2');
    if position[..size].iter().any(|&p| {
        p != white
            && p != black
            && p != EMPTY
            && !(variant == Variant::Thron && matches!(p, b'U' | b'V'))
    }) {
        return Err((74, "ENG_ERR_INVALID_PIECE"));
    }
    if !matches!(position[size], b'1' | b'2') {
        return Err((77, "ENG_ERR_INVALID_SIDE_TO_MOVE"));
    }
    if matches!(variant, Variant::Sumo | Variant::Thron) {
        let board = Board::new(variant, position);
        let w = board.find(white).collect::<Vec<_>>();
        let b = board.find(black).collect::<Vec<_>>();
        if w.len() != 1 || b.len() != 1 || w[0].distance(b[0]) <= 1 {
            return Err(ILLEGAL);
        }
    }
    Ok(())
}

fn play_error(board: Board, mv: Move) -> (u8, &'static str) {
    let enemy = board.variant.piece(opposite(board.side()));
    if board.on(mv.from) == Some(enemy) {
        return if board.side() == b'1' {
            (11, "ENG_ERR_WHITE_TO_MOVE")
        } else {
            (12, "ENG_ERR_BLACK_TO_MOVE")
        };
    }
    if board.variant == Variant::Thron && board.on(mv.to) == Some(throne(opposite(board.side()))) {
        return (51, "ENG_ERR_ILLEGAL_KING_MOVE");
    }
    if matches!(board.variant, Variant::Sumo | Variant::Thron) {
        if mv.from.distance(mv.to) > 1 {
            return (52, "ENG_ERR_KING_MOVES_ONE_SQUARE");
        }
        if board.find(enemy).any(|s| s.distance(mv.to) <= 1) {
            return (53, "ENG_ERR_KING_MOVES_TO_KING");
        }
    }
    ILLEGAL
}

fn call(
    variant: Variant,
    state: &mut [u8; 128],
    name: &[u8],
    arg: Option<&[u8]>,
) -> Option<String> {
    let stored = &state[..=variant.size()];
    let mut board = if matches!(stored[variant.size()], b'1' | b'2') {
        let mut board = Board::new(variant, stored);
        if state[EN_PASSANT] != 0 {
            let idx = state[EN_PASSANT] - 1;
            board.en_passant = Some(Square {
                file: (idx % 4) as i8,
                rank: (idx / 4) as i8,
            });
        }
        board
    } else {
        Board::new(variant, variant.start())
    };
    let end = state[LAST_MOVE..LAST_INFO]
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(16);
    let mut description = String::from_utf8_lossy(&state[LAST_MOVE..LAST_MOVE + end]).into_owned();
    let mut info = Info::from_byte(state[LAST_INFO]);
    let mut outcome_ready = state[OUTCOME_READY] != 0;
    let strength = state[STRENGTH].max(1);
    if name.eq_ignore_ascii_case(b"getplaystrength") && arg.is_none() {
        return Some(strength.to_string());
    }
    if name.eq_ignore_ascii_case(b"setplaystrength") {
        let strength = std::str::from_utf8(arg?)
            .ok()?
            .parse::<i32>()
            .ok()?
            .clamp(1, 10);
        state[STRENGTH] = strength as u8;
        return Some(strength.to_string());
    }
    if name.eq_ignore_ascii_case(b"getmovelist") {
        let name = arg?;
        let from = if name.is_empty() {
            None
        } else if let Some(s) = Square::parse(name) {
            Some(s)
        } else {
            return Some(String::new());
        };
        let moves = board.moves(from);
        if moves.is_empty() && from.is_some() {
            return Some(String::new());
        }
        let mut list = moves.len().to_string();
        for mv in moves {
            list.push(',');
            if from.is_none() {
                list += &mv.from.name();
            }
            list += &mv.to.name();
        }
        return Some(list);
    }
    if arg.is_none()
        && [b"status".as_slice(), b"exit"]
            .iter()
            .any(|n| name.eq_ignore_ascii_case(n))
    {
        return Some(feedback(board, OK, &description, info, outcome_ready));
    }
    if (name.eq_ignore_ascii_case(b"init") || name.eq_ignore_ascii_case(b"newgame"))
        && arg.is_none()
    {
        if name.eq_ignore_ascii_case(b"init") {
            state[STRENGTH] = 1;
            state[START_INDEX] = 0;
        }
        let start = if variant == Variant::Thron {
            let index = usize::from(state[START_INDEX]);
            state[START_INDEX] = ((index + 1) % THRON_STARTS.len()) as u8;
            &THRON_STARTS[index][..]
        } else {
            variant.start()
        };
        board = Board::new(variant, start);
        description.clear();
        info = Info::None;
        outcome_ready = false;
    } else if name.eq_ignore_ascii_case(b"newposition") {
        let position = arg?;
        if let Err(error) = validate_position(variant, position) {
            return Some(feedback(board, error, "", Info::None, false));
        }
        board = Board::new(variant, position);
        description.clear();
        info = Info::None;
        outcome_ready = false;
    } else if name.eq_ignore_ascii_case(b"move")
        || name.eq_ignore_ascii_case(b"run") && arg.is_none()
    {
        outcome_ready = true;
        if variant == Variant::Acker && arg == Some(b"a1a1") {
            board.turn();
            board.en_passant = None;
            description = "Za1a1".to_owned();
            info = Info::None;
        } else if board.mate() {
            return Some(feedback(board, OK, &description, info, outcome_ready));
        } else if name.eq_ignore_ascii_case(b"run") {
            if let Some(mv) = board.strongest(strength) {
                (description, info) = board.play(mv);
            }
        } else {
            let candidate = arg?;
            let mv = candidate.split_at_checked(2).and_then(|(from, to)| {
                Some(Move {
                    from: Square::parse(from)?,
                    to: Square::parse(to)?,
                })
            });
            let Some(mv) = mv else {
                return Some(feedback(board, ILLEGAL, "", Info::None, false));
            };
            if !board
                .moves(Some(mv.from))
                .iter()
                .any(|possible| possible.to == mv.to)
            {
                return Some(feedback(
                    board,
                    play_error(board, mv),
                    "",
                    Info::None,
                    false,
                ));
            }
            (description, info) = board.play(mv);
        }
    } else {
        return None;
    }
    state[..END_OF_BOARD].copy_from_slice(&board.cells);
    state[EN_PASSANT] = board
        .en_passant
        .map_or(0, |sq| (1 + Variant::Acker.index(sq).unwrap()) as u8);
    state[LAST_MOVE..LAST_INFO].fill(0);
    state[LAST_MOVE..LAST_MOVE + description.len()].copy_from_slice(description.as_bytes());
    state[LAST_INFO] = info as u8;
    state[OUTCOME_READY] = u8::from(outcome_ready);
    Some(feedback(board, OK, &description, info, outcome_ready))
}

pub(super) fn thron(state: &mut [u8; 128], name: &[u8], arg: Option<&[u8]>) -> Option<String> {
    call(Variant::Thron, state, name, arg)
}

pub(super) fn sumo(state: &mut [u8; 128], name: &[u8], arg: Option<&[u8]>) -> Option<String> {
    call(Variant::Sumo, state, name, arg)
}

pub(super) fn acker(state: &mut [u8; 128], name: &[u8], arg: Option<&[u8]>) -> Option<String> {
    call(Variant::Acker, state, name, arg)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn thrones_block_the_opponent_and_end_the_game() {
        let mut state = [0; 128];
        thron(&mut state, b"init", None).unwrap();
        thron(&mut state, b"newgame", None).unwrap();
        assert_eq!(
            thron(&mut state, b"getMoveList", Some(b"")).unwrap(),
            "7,c2b1,c2b2,c2b3,c2c1,c2c3,c2d1,c2d3"
        );
        let before = state;
        for (mv, code) in [(b"c2d2", "51,"), (b"c2c7", "52,"), (b"c8c7", "11,")] {
            assert!(
                thron(&mut state, b"move", Some(mv))
                    .unwrap()
                    .starts_with(code)
            );
            assert_eq!(state, before);
        }
        assert!(
            thron(&mut state, b"move", Some(b"c2c3"))
                .unwrap()
                .ends_with("2,Ic2c3,ENG_INFO_NULL")
        );
        assert!(
            thron(&mut state, b"run", None)
                .unwrap()
                .ends_with("1,Oc8c7,ENG_INFO_NULL")
        );
        let mut pos = [b'Z'; 65];
        for (i, p) in [(0, b'V'), (19, b'I'), (27, b'U'), (59, b'O'), (64, b'1')] {
            pos[i] = p;
        }
        thron(&mut state, b"newPosition", Some(&pos)).unwrap();
        let win = thron(&mut state, b"run", None).unwrap();
        assert!(win.ends_with("2,Id3d4,ENG_INFO_BLACK_MATE"));
        assert_eq!(thron(&mut state, b"run", None).unwrap(), win);
    }

    #[test]
    fn sumo_initializes_a_diamond_and_calculates_only_legal_king_moves() {
        let mut state = [0; 128];
        let initial = sumo(&mut state, b"newGame", None).unwrap();
        assert_eq!(
            initial,
            "0,ENG_ERR_OK,ZZZZZZZZZZZZIZZZZZZZZZZZZZZZOZZZZZZZZZZZZ1,,ENG_INFO_NULL"
        );
        let open = sumo(&mut state, b"getMoveList", Some(b"")).unwrap();
        assert_eq!(open, "5,e4d3,e4d4,e4e3,e4f3,e4f4");
        assert_eq!(
            sumo(&mut state, b"move", Some(b"e4e6"))
                .unwrap()
                .split(',')
                .next(),
            Some("52")
        );
        assert_eq!(sumo(&mut state, b"status", None).unwrap(), initial);
        assert!(
            sumo(&mut state, b"move", Some(b"e4d4"))
                .unwrap()
                .ends_with(",Ie4d4,ENG_INFO_NULL")
        );
        assert!(
            sumo(&mut state, b"move", Some(b"e6d6"))
                .unwrap()
                .ends_with(",Oe6d6,ENG_INFO_BLACK_KING_TAKES_OPPOSITION")
        );
        let legal = sumo(&mut state, b"getMoveList", Some(b"")).unwrap();
        let response = sumo(&mut state, b"run", None).unwrap();
        assert!(
            legal
                .split(',')
                .skip(1)
                .any(|mv| Some(mv) == response.split(',').nth(3).and_then(|d| d.get(1..)))
        );
        assert_eq!(sumo(&mut state, b"newGame", None).unwrap(), initial);
    }

    #[test]
    fn acker_pawns_can_pass_capture_and_win_by_reaching_the_far_rank() {
        let mut state = [0; 128];
        let initial = acker(&mut state, b"init", None).unwrap();
        assert_eq!(
            initial,
            "0,ENG_ERR_OK,ZZZZNNNNZZZZZZZZZZZZZZZZTTTTZZZZ1,,ENG_INFO_NULL"
        );
        assert!(
            acker(&mut state, b"move", Some(b"a1a1"))
                .unwrap()
                .ends_with("2,Za1a1,ENG_INFO_NULL")
        );
        assert_eq!(acker(&mut state, b"newGame", None).unwrap(), initial);
        assert!(
            acker(&mut state, b"move", Some(b"a2a4"))
                .unwrap()
                .ends_with(",Na2a4,ENG_INFO_WHITE_DOUBLE_STEP")
        );
        acker(&mut state, b"move", Some(b"b7b5"));
        assert!(
            acker(&mut state, b"move", Some(b"a4b5"))
                .unwrap()
                .ends_with(
                    ",Na4b5 XTb5,ENG_INFO_WHITE_TAKES_BLACK_PIECE,ENG_INFO_WHITE_TAKES_BLACK_PAWN"
                )
        );
        for mv in [b"d7d6", b"b5b6", b"d6d5", b"b6b7", b"d5d4"] {
            assert!(
                acker(&mut state, b"move", Some(mv))
                    .unwrap()
                    .starts_with("0,ENG_ERR_OK,")
            );
        }
        let won = acker(&mut state, b"move", Some(b"b7b8")).unwrap();
        assert!(won.ends_with(",Nb7b8,ENG_INFO_BLACK_MATE"));
        assert_eq!(acker(&mut state, b"move", Some(b"a7a5")).unwrap(), won);
    }
}
