use crate::span::{FileId, SourceSpan};
use crate::token::{SyntaxError, TimeUnitSuffix, Token, TokenKind};

pub fn lex_source(file_id: FileId, source: &str) -> (Vec<Token>, Vec<SyntaxError>) {
    let mut lexer = Lexer::new(file_id, source);
    lexer.lex_all();
    (lexer.tokens, lexer.errors)
}

struct Lexer<'a> {
    file_id: FileId,
    source: &'a str,
    pos: usize,
    tokens: Vec<Token>,
    errors: Vec<SyntaxError>,
    pending_cal_block: bool,
}

impl<'a> Lexer<'a> {
    fn new(file_id: FileId, source: &'a str) -> Self {
        Self {
            file_id,
            source,
            pos: 0,
            tokens: Vec::with_capacity(source.len() / 4),
            errors: Vec::new(),
            pending_cal_block: false,
        }
    }

    fn span(&self, start: usize, end: usize) -> SourceSpan {
        SourceSpan::new(self.file_id, start as u32, end as u32)
    }

    fn peek_char(&self) -> Option<char> {
        self.source[self.pos..].chars().next()
    }

    fn peek_second_char(&self) -> Option<char> {
        let mut iter = self.source[self.pos..].chars();
        iter.next()?;
        iter.next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek_char()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn lex_all(&mut self) {
        while let Some(ch) = self.peek_char() {
            let start = self.pos;

            if ch.is_whitespace() {
                self.bump();
                continue;
            }

            if ch == '/' && self.peek_second_char() == Some('/') {
                self.skip_line_comment();
                continue;
            }
            if ch == '/' && self.peek_second_char() == Some('*') {
                self.skip_block_comment(start);
                continue;
            }

            if ch == '"' || ch == '\'' {
                self.lex_string(ch);
                continue;
            }

            if ch == '$' {
                self.bump();
                let digit_start = self.pos;
                while let Some(d) = self.peek_char() {
                    if d.is_ascii_digit() {
                        self.bump();
                    } else {
                        break;
                    }
                }
                if self.pos == digit_start {
                    self.errors.push(SyntaxError {
                        message: "expected physical qubit index after '$'".to_string(),
                        span: self.span(start, self.pos),
                        hint: Some("Write physical qubits as '$0', '$1', etc.".to_string()),
                    });
                } else {
                    self.push_tok(TokenKind::HardwareQubit, start, self.pos);
                }
                continue;
            }

            // Numbers & duration literals (`100ns`, `50dt`, `3.14`, `.5`)
            if ch.is_ascii_digit()
                || (ch == '.' && self.peek_second_char().is_some_and(|c| c.is_ascii_digit()))
            {
                self.lex_number();
                continue;
            }

            if ch == ';' && self.pending_cal_block {
                self.pending_cal_block = false;
            }

            if ch == '{' && self.pending_cal_block {
                self.pending_cal_block = false;
                self.bump();
                self.push_tok(TokenKind::LBrace, start, self.pos);
                self.lex_cal_block(start);
                continue;
            }

            if ch == '#' {
                self.pos += 1; // consume '#'
                if self.source[self.pos..].starts_with("pragma") {
                    self.pos += "pragma".len();
                    while let Some(c) = self.peek_char() {
                        if c == '\n' {
                            break;
                        }
                        self.bump();
                    }
                    self.push_tok(TokenKind::Pragma, start, self.pos);
                    continue;
                }
                if self.source[self.pos..].starts_with("dim") {
                    let after_dim = self.pos + "dim".len();
                    let next_is_ident = self.source[after_dim..]
                        .chars()
                        .next()
                        .is_some_and(is_ident_continue);
                    if !next_is_ident {
                        self.pos = after_dim;
                        self.push_tok(TokenKind::Dim, start, self.pos);
                        continue;
                    }
                }
                // Not a pragma or `#dim`: rewind to the '#' so the `other =>` arm
                // reports it with a one-character span, as before.
                self.pos = start;
            }

            // `@annotation ...` consumes the `@`, the dotted identifier chain,
            // and the rest of the line as a single token (grammar's
            // `AnnotationKeyword` + `EAT_TO_LINE_END`). A bare `@` not followed
            // by an identifier falls through to the `'@' => TokenKind::At` arm.
            if ch == '@' {
                self.pos += 1; // consume '@'
                if is_ident_start(self.peek_char().unwrap_or('\0')) {
                    // Dotted identifier chain: `name (. name)*`
                    loop {
                        while let Some(c) = self.peek_char() {
                            if is_ident_continue(c) {
                                self.bump();
                            } else {
                                break;
                            }
                        }
                        // Consume a '.' only if followed by an identifier start.
                        if self.peek_char() == Some('.')
                            && is_ident_start(self.peek_second_char().unwrap_or('\0'))
                        {
                            self.pos += 1;
                            continue;
                        }
                        break;
                    }
                    while let Some(c) = self.peek_char() {
                        if c == '\n' {
                            break;
                        }
                        self.bump();
                    }
                    self.push_tok(TokenKind::Annotation, start, self.pos);
                    continue;
                }
                // Bare '@' (modifier prefix): rewind so the '@' arm handles it.
                self.pos = start;
            }

            if is_ident_start(ch) {
                self.bump();
                while let Some(c) = self.peek_char() {
                    if is_ident_continue(c) {
                        self.bump();
                    } else {
                        break;
                    }
                }
                let text = &self.source[start..self.pos];
                let kind = TokenKind::from_keyword(text).unwrap_or(TokenKind::Ident);
                if kind == TokenKind::Cal || kind == TokenKind::Defcal {
                    self.pending_cal_block = true;
                }
                self.push_tok(kind, start, self.pos);
                continue;
            }

            self.bump();
            let kind = match ch {
                ';' => TokenKind::Semi,
                ',' => TokenKind::Comma,
                ':' => TokenKind::Colon,
                '@' => TokenKind::At,
                '(' => TokenKind::LParen,
                ')' => TokenKind::RParen,
                '[' => TokenKind::LBracket,
                ']' => TokenKind::RBracket,
                '{' => TokenKind::LBrace,
                '}' => TokenKind::RBrace,
                '~' => TokenKind::Tilde,
                '^' => {
                    if self.eat_char('=') {
                        TokenKind::CaretEq
                    } else {
                        TokenKind::Caret
                    }
                }
                '%' => {
                    if self.eat_char('=') {
                        TokenKind::PercentEq
                    } else {
                        TokenKind::Percent
                    }
                }
                '/' => {
                    if self.eat_char('=') {
                        TokenKind::SlashEq
                    } else {
                        TokenKind::Slash
                    }
                }
                '+' => {
                    if self.eat_char('+') {
                        TokenKind::PlusPlus
                    } else if self.eat_char('=') {
                        TokenKind::PlusEq
                    } else {
                        TokenKind::Plus
                    }
                }
                '-' => {
                    if self.eat_char('>') {
                        TokenKind::Arrow
                    } else if self.eat_char('=') {
                        TokenKind::MinusEq
                    } else {
                        TokenKind::Minus
                    }
                }
                '*' => {
                    if self.eat_char('*') {
                        if self.eat_char('=') {
                            TokenKind::StarStarEq
                        } else {
                            TokenKind::StarStar
                        }
                    } else if self.eat_char('=') {
                        TokenKind::StarEq
                    } else {
                        TokenKind::Star
                    }
                }
                '=' => {
                    if self.eat_char('=') {
                        TokenKind::EqEq
                    } else {
                        TokenKind::Assign
                    }
                }
                '!' => {
                    if self.eat_char('=') {
                        TokenKind::BangEq
                    } else {
                        TokenKind::Bang
                    }
                }
                '<' => {
                    if self.eat_char('<') {
                        if self.eat_char('=') {
                            TokenKind::ShlEq
                        } else {
                            TokenKind::Shl
                        }
                    } else if self.eat_char('=') {
                        TokenKind::LtEq
                    } else {
                        TokenKind::Lt
                    }
                }
                '>' => {
                    if self.eat_char('>') {
                        if self.eat_char('=') {
                            TokenKind::ShrEq
                        } else {
                            TokenKind::Shr
                        }
                    } else if self.eat_char('=') {
                        TokenKind::GtEq
                    } else {
                        TokenKind::Gt
                    }
                }
                '&' => {
                    if self.eat_char('&') {
                        TokenKind::AmpAmp
                    } else if self.eat_char('=') {
                        TokenKind::AmpEq
                    } else {
                        TokenKind::Amp
                    }
                }
                '|' => {
                    if self.eat_char('|') {
                        TokenKind::PipePipe
                    } else if self.eat_char('=') {
                        TokenKind::PipeEq
                    } else {
                        TokenKind::Pipe
                    }
                }
                other => {
                    self.errors.push(SyntaxError {
                        message: format!("unexpected character '{other}'"),
                        span: self.span(start, self.pos),
                        hint: None,
                    });
                    continue;
                }
            };
            self.push_tok(kind, start, self.pos);
        }

        self.push_tok(TokenKind::Eof, self.pos, self.pos);
    }

    fn eat_char(&mut self, expected: char) -> bool {
        if self.peek_char() == Some(expected) {
            self.pos += expected.len_utf8();
            true
        } else {
            false
        }
    }

    fn push_tok(&mut self, kind: TokenKind, start: usize, end: usize) {
        self.tokens.push(Token {
            kind,
            span: self.span(start, end),
        });
    }

    fn lex_string(&mut self, quote: char) {
        let start = self.pos;
        self.bump();
        let mut closed = false;

        while let Some(character) = self.bump() {
            if character == quote {
                closed = true;
                break;
            }
            if character == '\\' {
                self.bump();
                continue;
            }
        }
        if !closed {
            self.errors.push(SyntaxError {
                message: "unterminated string literal".to_string(),
                span: self.span(start, self.pos),
                hint: None,
            });
        }
        self.push_tok(TokenKind::StringLit, start, self.pos);
    }

    fn lex_number(&mut self) {
        let start = self.pos;

        // Hex / binary / octal integer literals
        if self.peek_char() == Some('0') {
            if let Some(prefix) = self.peek_second_char() {
                let radix = match prefix {
                    'x' | 'X' => Some(16),
                    'b' | 'B' => Some(2),
                    'o' | 'O' => Some(8),
                    _ => None,
                };
                if let Some(radix) = radix {
                    self.pos += 2;
                    while let Some(c) = self.peek_char() {
                        if c.is_digit(radix) || c == '_' {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    self.push_tok(TokenKind::IntLit, start, self.pos);
                    return;
                }
            }
        }

        let mut is_float = false;
        while let Some(c) = self.peek_char() {
            if c.is_ascii_digit() || c == '_' {
                self.bump();
            } else {
                break;
            }
        }

        // Fractional part (avoid consuming `..` if ever present)
        if self.peek_char() == Some('.') && self.peek_second_char() != Some('.') {
            is_float = true;
            self.bump();
            while let Some(c) = self.peek_char() {
                if c.is_ascii_digit() || c == '_' {
                    self.bump();
                } else {
                    break;
                }
            }
        }

        // Scientific exponent
        if matches!(self.peek_char(), Some('e' | 'E')) {
            is_float = true;
            self.bump();
            if matches!(self.peek_char(), Some('+' | '-')) {
                self.bump();
            }
            while let Some(c) = self.peek_char() {
                if c.is_ascii_digit() || c == '_' {
                    self.bump();
                } else {
                    break;
                }
            }
        }

        // Check for adjacent duration unit suffix (`100ns`, `50dt`, `2.5us`, `10µs`)
        if self.peek_char().is_some_and(is_ident_start) {
            let suffix_start = self.pos;
            while let Some(c) = self.peek_char() {
                if is_ident_continue(c) {
                    self.bump();
                } else {
                    break;
                }
            }
            let suffix = &self.source[suffix_start..self.pos];
            if let Some(unit) = TimeUnitSuffix::from_suffix(suffix) {
                self.push_tok(TokenKind::DurationLit(unit), start, self.pos);
            } else {
                self.errors.push(SyntaxError {
                    message: format!("unknown duration unit suffix '{suffix}'"),
                    span: self.span(suffix_start, self.pos),
                    hint: Some("Valid OpenQASM 3.0 units are: dt, ps, ns, us (µs), ms, s.".into()),
                });
            }
            return;
        }

        if is_float {
            self.push_tok(TokenKind::FloatLit, start, self.pos);
        } else {
            self.push_tok(TokenKind::IntLit, start, self.pos);
        }
    }
    fn lex_cal_block(&mut self, lbrace_start: usize) {
        let body_start = self.pos;
        let mut depth = 1usize;
        while let Some(character) = self.peek_char() {
            let second_character = self.peek_second_char();
            match (character, second_character) {
                ('/', Some('/')) => self.skip_line_comment(),
                ('/', Some('*')) => {
                    self.skip_block_comment(self.pos);
                }
                ('"' | '\'', _) => self.skip_raw_string(),
                ('{', _) => {
                    self.bump();
                    depth += 1;
                }
                ('}', _) => {
                    let rbrace_start = self.pos;
                    self.bump();
                    depth -= 1;
                    if depth == 0 {
                        self.push_tok(TokenKind::CalBody, body_start, rbrace_start);
                        self.push_tok(TokenKind::RBrace, rbrace_start, self.pos);
                        return;
                    }
                }
                _ => {
                    self.bump();
                }
            }
        }
        self.errors.push(SyntaxError {
            message: "unterminated calibration block".to_string(),
            span: self.span(lbrace_start, self.pos),
            hint: Some("Close the calibration block with '}'.".to_string()),
        });
    }

    fn skip_line_comment(&mut self) {
        self.pos += 2;
        while let Some(c) = self.peek_char() {
            if c == '\n' {
                break;
            }
            self.bump();
        }
    }
    fn skip_block_comment(&mut self, block_start: usize) {
        self.pos += 2;
        let mut closed = false;
        while let Some(c) = self.peek_char() {
            if c == '*' && self.peek_second_char() == Some('/') {
                self.pos += 2;
                closed = true;
                break;
            }
            self.bump();
        }
        if !closed {
            self.errors.push(SyntaxError {
                message: "unterminated block comment".to_string(),
                span: self.span(block_start, self.pos),
                hint: Some("Close the comment with '*/'.".to_string()),
            });
        }
    }
    fn skip_raw_string(&mut self) {
        let Some(quote) = self.bump() else { return };
        while let Some(character) = self.bump() {
            if character == '\\' {
                self.bump();
            } else if character == quote {
                break;
            }
        }
    }
}
fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || matches!(c, 'ℇ' | 'π' | 'τ' | 'µ' | 'μ')
}

fn is_ident_continue(c: char) -> bool {
    is_ident_start(c) || c.is_ascii_digit()
}
