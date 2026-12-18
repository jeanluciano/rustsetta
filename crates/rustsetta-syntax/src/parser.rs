use crate::ast::*;
use crate::lexer::lex_source;
use crate::span::{FileId, SourceSpan};
use crate::token::{SyntaxError, Token, TokenKind};

pub fn parse_tokens(
    file_id: FileId,
    source: &str,
    tokens: Vec<Token>,
) -> (Program, Vec<SyntaxError>) {
    let mut tokens = tokens;
    if tokens
        .last()
        .map(|t| !matches!(t.kind, TokenKind::Eof))
        .unwrap_or(true)
    {
        let span = tokens.last().map(|t| t.span).unwrap_or_default();
        tokens.push(Token {
            kind: TokenKind::Eof,
            span,
        });
    }
    let mut parser = Parser::new(file_id, tokens, source);
    let program = parser.parse_program();
    (program, parser.errors)
}

pub fn parse_file(file_id: FileId, source: &str) -> (Program, Vec<SyntaxError>) {
    let (tokens, mut lex_errors) = lex_source(file_id, source);
    let (program, parse_errors) = parse_tokens(file_id, source, tokens);
    lex_errors.extend(parse_errors);
    (program, lex_errors)
}

struct Parser<'a> {
    file_id: FileId,
    tokens: Vec<Token>,
    pos: usize,
    errors: Vec<SyntaxError>,
    source: &'a str,
}

impl<'a> Parser<'a> {
    fn new(file_id: FileId, tokens: Vec<Token>, source: &'a str) -> Self {
        Self {
            file_id,
            tokens,
            pos: 0,
            errors: Vec::new(),
            source,
        }
    }

    #[inline]
    fn peek(&self) -> Token {
        self.tokens[self.pos]
    }

    #[inline]
    fn peek_kind(&self) -> TokenKind {
        self.tokens[self.pos].kind
    }

    #[inline]
    fn peek_nth_kind(&self, offset: usize) -> TokenKind {
        self.tokens
            .get(self.pos + offset)
            .map_or(TokenKind::Eof, |t| t.kind)
    }

    #[inline]
    fn at_eof(&self) -> bool {
        self.tokens[self.pos].kind == TokenKind::Eof
    }

    #[inline]
    fn bump(&mut self) -> Token {
        let token = self.tokens[self.pos];
        if token.kind != TokenKind::Eof {
            self.pos += 1;
        }
        token
    }

    #[inline]
    fn eat(&mut self, expected: TokenKind) -> Option<Token> {
        let token = self.tokens[self.pos];
        if token.kind == expected {
            if token.kind != TokenKind::Eof {
                self.pos += 1;
            }
            Some(token)
        } else {
            None
        }
    }

    #[inline]
    fn expect(&mut self, expected: TokenKind) -> Result<Token, ()> {
        let token = self.tokens[self.pos];
        if token.kind == expected {
            if token.kind != TokenKind::Eof {
                self.pos += 1;
            }
            Ok(token)
        } else {
            self.push_expected_error(expected, token);
            Err(())
        }
    }

    #[cold]
    #[inline(never)]
    fn push_expected_error(&mut self, expected: TokenKind, found: Token) {
        self.errors.push(SyntaxError {
            message: format!(
                "expected {}, found {}",
                expected.description(),
                found.kind.description()
            ),
            span: found.span,
            hint: None,
        });
    }

    #[inline]
    fn text(&self, span: SourceSpan) -> &'a str {
        &self.source[span.start as usize..span.end as usize]
    }

    fn parse_hardware_qubit(&mut self, span: SourceSpan) -> Result<u32, ()> {
        let raw = self.text(span);
        let digits = raw.strip_prefix('$').unwrap_or(raw);
        digits.parse::<u32>().map_err(|_| {
            self.errors.push(SyntaxError {
                message: "hardware qubit index overflows u32".to_string(),
                span,
                hint: None,
            });
        })
    }

    fn parse_int_lit(&mut self, span: SourceSpan) -> Result<i64, ()> {
        let raw = self.text(span);
        let (radix, digits) = if let Some(rest) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
            (16, rest)
        } else if let Some(rest) = raw.strip_prefix("0b").or_else(|| raw.strip_prefix("0B")) {
            (2, rest)
        } else if let Some(rest) = raw.strip_prefix("0o").or_else(|| raw.strip_prefix("0O")) {
            (8, rest)
        } else {
            (10, raw)
        };
        let parsed = if !digits.contains('_') {
            i64::from_str_radix(digits, radix)
        } else {
            let cleaned: String = digits.chars().filter(|&c| c != '_').collect();
            i64::from_str_radix(&cleaned, radix)
        };
        parsed.map_err(|_| {
            let message = if radix == 10 {
                format!("integer literal '{raw}' overflows 64-bit signed integer")
            } else {
                format!("invalid base-{radix} integer literal '{raw}'")
            };
            self.errors.push(SyntaxError {
                message,
                span,
                hint: None,
            });
        })
    }

    fn parse_float_lit(&mut self, span: SourceSpan) -> Result<f64, ()> {
        let raw = self.text(span);
        let parsed = if !raw.contains('_') {
            raw.parse::<f64>()
        } else {
            let cleaned: String = raw.chars().filter(|&c| c != '_').collect();
            cleaned.parse::<f64>()
        };
        parsed.map_err(|_| {
            self.errors.push(SyntaxError {
                message: format!("invalid float literal '{raw}'"),
                span,
                hint: None,
            });
        })
    }

    fn parse_duration_value(&mut self, span: SourceSpan) -> Result<f64, ()> {
        let raw = self.text(span);
        let num_end = raw
            .bytes()
            .position(|b| !(b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'+' | b'-' | b'e' | b'E')))
            .unwrap_or(raw.len());
        let num_slice = &raw[..num_end];
        let parsed = if !num_slice.contains('_') {
            num_slice.parse::<f64>()
        } else {
            let cleaned: String = num_slice.chars().filter(|&c| c != '_').collect();
            cleaned.parse::<f64>()
        };
        parsed.map_err(|_| {
            self.errors.push(SyntaxError {
                message: format!("invalid numeric value in duration '{raw}'"),
                span,
                hint: None,
            });
        })
    }

    fn expect_ident(&mut self) -> Result<Ident, ()> {
        match self.peek_kind() {
            TokenKind::Ident => {
                let token = self.bump();
                Ok(Ident {
                    name: self.text(token.span).to_string(),
                    span: token.span,
                })
            }
            _ => {
                let found = self.peek();
                self.errors.push(SyntaxError {
                    message: format!("expected identifier, found {}", found.kind.description()),
                    span: found.span,
                    hint: None,
                });
                Err(())
            }
        }
    }

    /// Synchronize after a syntax error to the next `;` (at depth 0) or closing `}`.
    fn synchronize(&mut self) {
        let mut brace_depth = 0usize;
        while !self.at_eof() {
            match self.peek_kind() {
                TokenKind::LBrace => {
                    brace_depth += 1;
                    self.bump();
                }
                TokenKind::RBrace => {
                    if brace_depth == 0 {
                        return;
                    }
                    brace_depth -= 1;
                    self.bump();
                    if brace_depth == 0 {
                        return;
                    }
                }
                TokenKind::Semi if brace_depth == 0 => {
                    self.bump();
                    return;
                }
                _ => {
                    self.bump();
                }
            }
        }
    }
    fn slice_span(&self, span: SourceSpan) -> Option<&str> {
        self.source.get(span.start as usize..span.end as usize)
    }
    fn parse_program(&mut self) -> Program {
        let start_span = self.peek().span;
        let version = if matches!(self.peek_kind(), TokenKind::OpenQasm) {
            self.parse_version_header().ok()
        } else {
            None
        };

        let mut stmts = Vec::new();
        while !self.at_eof() {
            // Skip compiler directives / annotations that stand alone at the
            // top level (they produce no statement). `parse_stmt` also skips
            // them for nested contexts, but the top-level loop must not call
            // `parse_stmt` on a bare directive followed by EOF.
            if self.skip_directives() {
                continue;
            }
            match self.parse_stmt() {
                Ok(stmt) => stmts.push(stmt),
                Err(()) => self.synchronize(),
            }
        }

        let end_span = self.peek().span;
        Program {
            version,
            stmts,
            span: SourceSpan::new(self.file_id, start_span.start, end_span.end),
        }
    }

    fn parse_version_header(&mut self) -> Result<VersionHeader, ()> {
        let kw = self.bump(); // OPENQASM
        let ver_tok = self.peek();
        let ver_str = match ver_tok.kind {
            TokenKind::FloatLit => {
                self.bump();
                let f = self.parse_float_lit(ver_tok.span)?;
                if f.fract() == 0.0 {
                    format!("{f:.1}")
                } else {
                    f.to_string()
                }
            }
            TokenKind::IntLit => {
                self.bump();
                let i = self.parse_int_lit(ver_tok.span)?;
                i.to_string()
            }
            _ => {
                self.errors.push(SyntaxError {
                    message: format!(
                        "expected version number after 'OPENQASM', found {}",
                        ver_tok.kind.description()
                    ),
                    span: ver_tok.span,
                    hint: Some("Use 'OPENQASM 3.0;'.".to_string()),
                });
                return Err(());
            }
        };

        if !ver_str.starts_with('3') {
            self.errors.push(SyntaxError {
                message: format!(
                    "unsupported OpenQASM version '{ver_str}' (v0.1 targets OpenQASM 3.0)"
                ),
                span: ver_tok.span,
                hint: Some("Change the header to 'OPENQASM 3.0;'.".to_string()),
            });
            // Fatal: an unsupported version must not compile, so stop parsing here
            // (the error is already recorded; `lower_parsed_source` fatals on any error).
            let _ = self.expect(TokenKind::Semi);
            return Err(());
        }

        let semi = self.expect(TokenKind::Semi)?;
        Ok(VersionHeader {
            version: ver_str,
            span: kw.span.merge(semi.span),
        })
    }

    /// Consumes any run of `#pragma` / `@annotation` directives at the current
    /// position, returning `true` if at least one was consumed. Used by the
    /// top-level program loop (so a bare directive before EOF does not error)
    /// and by `parse_stmt` (so nested contexts skip them too).
    fn skip_directives(&mut self) -> bool {
        let mut skipped = false;
        loop {
            // `#pragma ...` and `@annotation ...` both lex to a single token
            // carrying the rest-of-line payload; skip them wholesale.
            if matches!(
                self.peek_kind(),
                TokenKind::Pragma | TokenKind::Annotation
            ) {
                self.bump();
                skipped = true;
                continue;
            }
            break;
        }
        skipped
    }

    fn parse_stmt(&mut self) -> Result<Stmt, ()> {
        // Skip compiler directives and annotations before the statement itself.
        self.skip_directives();
        match self.peek_kind() {
            TokenKind::Include => self.parse_include(),
            TokenKind::Qubit => self.parse_quantum_decl(),
            TokenKind::Const => self.parse_classical_decl(true),
            TokenKind::Bit
            | TokenKind::Int
            | TokenKind::Uint
            | TokenKind::Float
            | TokenKind::Angle
            | TokenKind::Bool
            | TokenKind::DurationKw
            | TokenKind::Stretch
            | TokenKind::Complex => self.parse_classical_decl(false),
            TokenKind::Array | TokenKind::Readonly | TokenKind::Mutable => self.parse_array_decl(),
            TokenKind::Input => self.parse_input_decl(),
            TokenKind::Let => self.parse_alias_decl(),
            TokenKind::Gate => self.parse_gate_decl(),
            TokenKind::Defcal => self.parse_pulse_calibration_defcal(),
            TokenKind::DefcalGrammar => self.parse_defcal_grammar(),
            TokenKind::Cal => self.parse_calibration_block(),
            TokenKind::Measure => self.parse_measure_stmt(),
            TokenKind::Reset => self.parse_reset_stmt(),
            TokenKind::Barrier => self.parse_barrier_stmt(),
            TokenKind::Delay => self.parse_delay_stmt(),
            TokenKind::If => self.parse_if_stmt(),
            TokenKind::For => self.parse_for_stmt(),
            TokenKind::Gphase => self.parse_modified_call_or_gphase(),
            TokenKind::Inv | TokenKind::Pow | TokenKind::Ctrl | TokenKind::NegCtrl => {
                self.parse_modified_call_or_gphase()
            }
            TokenKind::End => {
                let start = self.bump();
                let semi = self.expect(TokenKind::Semi)?;
                Ok(Stmt::End {
                    span: start.span.merge(semi.span),
                })
            }
            TokenKind::Nop => self.parse_nop_stmt(),
            TokenKind::Box => self.parse_box_stmt(),
            TokenKind::Break => {
                let start = self.bump();
                let semi = self.expect(TokenKind::Semi)?;
                Ok(Stmt::Break {
                    span: start.span.merge(semi.span),
                })
            }
            TokenKind::Continue => {
                let start = self.bump();
                let semi = self.expect(TokenKind::Semi)?;
                Ok(Stmt::Continue {
                    span: start.span.merge(semi.span),
                })
            }
            TokenKind::Output => self.parse_output_decl(),
            TokenKind::Qreg => self.parse_qreg_decl(),
            TokenKind::Creg => self.parse_creg_decl(),
            TokenKind::While => self.parse_while_stmt(),
            TokenKind::Switch => self.parse_switch_stmt(),
            TokenKind::Def => self.parse_def_stmt(),
            TokenKind::Return => self.parse_return_stmt(),
            TokenKind::Extern => self.parse_extern_stmt(),
            TokenKind::Ident => {
                if self.looks_like_assignment() {
                    self.parse_assign_stmt()
                } else {
                    self.parse_modified_call_or_gphase()
                }
            }
            _ => {
                let tok = self.bump();
                self.errors.push(SyntaxError {
                    message: format!(
                        "unexpected token {} at start of statement",
                        tok.kind.description()
                    ),
                    span: tok.span,
                    hint: None,
                });
                Err(())
            }
        }
    }

    /// Checks whether an identifier-led statement is `ident [ ... ] = ...` rather than a gate call.
    fn looks_like_assignment(&self) -> bool {
        if !matches!(self.peek_kind(), TokenKind::Ident) {
            return false;
        }
        let mut idx = 1usize;
        while matches!(self.peek_nth_kind(idx), TokenKind::LBracket) {
            let mut depth = 1usize;
            idx += 1;
            while depth > 0 {
                match self.peek_nth_kind(idx) {
                    TokenKind::LBracket => depth += 1,
                    TokenKind::RBracket => depth -= 1,
                    TokenKind::Eof | TokenKind::Semi => return false,
                    _ => {}
                }
                idx += 1;
            }
        }
        matches!(
            self.peek_nth_kind(idx),
            TokenKind::Assign
                | TokenKind::PlusEq
                | TokenKind::MinusEq
                | TokenKind::StarEq
                | TokenKind::SlashEq
                | TokenKind::PercentEq
                | TokenKind::StarStarEq
                | TokenKind::AmpEq
                | TokenKind::PipeEq
                | TokenKind::CaretEq
                | TokenKind::ShlEq
                | TokenKind::ShrEq
        )
    }

    fn parse_include(&mut self) -> Result<Stmt, ()> {
        let keyword = self.bump();
        let path_token = self.peek();
        let path = match path_token.kind {
            TokenKind::StringLit => {
                self.bump();
                decode_string_lit(self.text(path_token.span))
            }
            _ => {
                self.errors.push(SyntaxError {
                    message: format!(
                        "expected file path string after 'include', found {}",
                        path_token.kind.description()
                    ),
                    span: path_token.span,
                    hint: Some("Example: include \"stdgates.inc\";".to_string()),
                });
                return Err(());
            }
        };
        let semi = self.expect(TokenKind::Semi)?;
        Ok(Stmt::Include {
            path,
            span: keyword.span.merge(semi.span),
        })
    }
    fn parse_raw_cal_braces(&mut self) -> Result<(String, SourceSpan), ()> {
        let lbrace = self.expect(TokenKind::LBrace)?;
        let raw = match self.peek_kind() {
            TokenKind::CalBody => {
                let body_tok = self.bump();
                strip_cal_comments(self.text(body_tok.span))
            }
            _ => String::new(),
        };
        let rbrace = self.expect(TokenKind::RBrace)?;
        Ok((raw, lbrace.span.merge(rbrace.span)))
    }
    fn parse_defcal_grammar(&mut self) -> Result<Stmt, ()> {
        let keyword = self.bump();
        let grammar_token = self.peek();
        let grammar = match grammar_token.kind {
            TokenKind::StringLit => {
                self.bump();
                decode_string_lit(self.text(grammar_token.span))
            }
            _ => {
                self.errors.push(SyntaxError {
                    message: format!(
                        "expected calibration grammar string after 'defcalgrammar', found {}",
                        grammar_token.kind.description()
                    ),
                    span: grammar_token.span,
                    hint: Some("Example: defcalgrammar \"openpulse\";".to_string()),
                });
                return Err(());
            }
        };

        let semi = self.expect(TokenKind::Semi)?;
        Ok(Stmt::DefcalGrammar {
            span: keyword.span.merge(semi.span),
            grammar,
        })
    }

    fn parse_calibration_block(&mut self) -> Result<Stmt, ()> {
        let keyword = self.bump();
        let (raw, brace_span) = self.parse_raw_cal_braces()?;
        Ok(Stmt::CalBlock {
            text: raw.trim().to_string(),
            span: keyword.span.merge(brace_span),
        })
    }

    fn parse_defcal_target(&mut self) -> Result<Ident, ()> {
        let token = self.peek();
        match token.kind {
            TokenKind::Ident => {
                self.bump();
                Ok(Ident {
                    name: self.text(token.span).to_string(),
                    span: token.span,
                })
            }
            TokenKind::Measure => {
                self.bump();
                Ok(Ident {
                    name: "measure".into(),
                    span: token.span,
                })
            }
            TokenKind::Reset => {
                self.bump();
                Ok(Ident {
                    name: "reset".into(),
                    span: token.span,
                })
            }
            TokenKind::Delay => {
                self.bump();
                Ok(Ident {
                    name: "delay".into(),
                    span: token.span,
                })
            }
            _ => {
                self.errors.push(SyntaxError {
                    message: format!(
                        "expected calibration target name, found {}",
                        token.kind.description()
                    ),
                    span: token.span,
                    hint: None,
                });
                Err(())
            }
        }
    }

    fn parse_defcal_parameters(&mut self) -> Result<Vec<String>, ()> {
        let mut parameters = Vec::new();
        if self.eat(TokenKind::LParen).is_some() {
            let mut paren_depth = 0usize;
            let mut bracket_depth = 0usize;
            let mut item_start: Option<SourceSpan> = None;
            let mut item_end: Option<SourceSpan> = None;
            while !self.at_eof() {
                let at_top = paren_depth == 0 && bracket_depth == 0;
                if at_top && matches!(self.peek_kind(), TokenKind::RParen | TokenKind::Comma) {
                    if let (Some(start), Some(end)) = (item_start.take(), item_end.take()) {
                        if let Some(slice) = self.slice_span(start.merge(end)) {
                            let trimmed = slice.trim();
                            if !trimmed.is_empty() {
                                parameters.push(trimmed.to_string());
                            }
                        }
                    }
                    if self.eat(TokenKind::Comma).is_some() {
                        continue;
                    }
                    break;
                }
                let token = self.bump();

                match token.kind {
                    TokenKind::LParen => paren_depth += 1,
                    TokenKind::RParen => paren_depth = paren_depth.saturating_sub(1),
                    TokenKind::LBracket => bracket_depth += 1,
                    TokenKind::RBracket => bracket_depth = bracket_depth.saturating_sub(1),
                    _ => {}
                }
                item_start.get_or_insert(token.span);
                item_end = Some(token.span);
            }
            self.expect(TokenKind::RParen)?;
        }
        Ok(parameters)
    }

    fn parse_pulse_calibration_defcal(&mut self) -> Result<Stmt, ()> {
        let keyword = self.bump();
        let name = self.parse_defcal_target()?;
        let params = self.parse_defcal_parameters()?;

        let mut qubits = Vec::new();
        while !self.at_eof() && !matches!(self.peek_kind(), TokenKind::LBrace | TokenKind::Arrow) {
            qubits.push(self.parse_gate_operand()?);
            if self.eat(TokenKind::Comma).is_none() {
                break;
            }
        }

        let return_type = if self.eat(TokenKind::Arrow).is_some() {
            let token_type = self.parse_type_spec()?;
            let text = self
                .slice_span(token_type.span)
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| format!("{:?}", token_type.scalar).to_lowercase());
            Some(text)
        } else {
            None
        };

        let (raw, brace_span) = self.parse_raw_cal_braces()?;
        let body: Vec<String> = raw
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect();
        Ok(Stmt::PulseDefcal {
            name,
            params,
            qubits,
            return_type,
            body,
            span: keyword.span.merge(brace_span),
        })
    }
    fn parse_type_spec(&mut self) -> Result<TypeSpec, ()> {
        let token = self.peek();
        let scalar = match token.kind {
            TokenKind::Qubit => ScalarType::Qubit,
            TokenKind::Bit => ScalarType::Bit,
            TokenKind::Int => ScalarType::Int,
            TokenKind::Uint => ScalarType::Uint,
            TokenKind::Float => ScalarType::Float,
            TokenKind::Angle => ScalarType::Angle,
            TokenKind::Bool => ScalarType::Bool,
            TokenKind::DurationKw => ScalarType::Duration,
            TokenKind::Stretch => ScalarType::Stretch,
            TokenKind::Complex => ScalarType::Complex,
            _ => {
                self.errors.push(SyntaxError {
                    message: format!("expected type specifier, found {}", token.kind.description()),
                    span: token.span,
                    hint: None,
                });
                return Err(());
            }
        };
        self.bump();
        let mut end_span = token.span;
        let designator = if self.eat(TokenKind::LBracket).is_some() {
            let expr = self.parse_expr()?;
            let rbrack = self.expect(TokenKind::RBracket)?;
            end_span = rbrack.span;
            Some(expr)
        } else {
            None
        };
        Ok(TypeSpec {
            scalar,
            designator,
            span: token.span.merge(end_span),
        })
    }

    fn parse_quantum_decl(&mut self) -> Result<Stmt, ()> {
        let ty = self.parse_type_spec()?;
        let name = self.expect_ident()?;
        let semi = self.expect(TokenKind::Semi)?;
        Ok(Stmt::QuantumDecl {
            span: ty.span.merge(semi.span),
            ty,
            name,
        })
    }

    fn parse_classical_decl(&mut self, is_const: bool) -> Result<Stmt, ()> {
        let start_span = if is_const {
            self.bump().span // const
        } else {
            self.peek().span
        };
        let ty = self.parse_type_spec()?;
        let name = self.expect_ident()?;
        let init = if self.eat(TokenKind::Assign).is_some() {
            if self.eat(TokenKind::Measure).is_some() {
                let op = self.parse_gate_operand()?;
                Some(ClassicalInit::Measure(op))
            } else {
                let expr = self.parse_expr()?;
                Some(ClassicalInit::Expr(expr))
            }
        } else {
            None
        };
        let semi = self.expect(TokenKind::Semi)?;
        Ok(Stmt::ClassicalDecl {
            is_const,
            ty,
            name,
            init,
            span: start_span.merge(semi.span),
        })
    }

    fn parse_array_type(&mut self) -> Result<ArrayType, ()> {
        let start_span = self.peek().span;
        let readonly = if self.eat(TokenKind::Readonly).is_some() {
            true
        } else {
            let _ = self.eat(TokenKind::Mutable);
            false
        };
        self.expect(TokenKind::Array)?;
        self.expect(TokenKind::LBracket)?;
        let elem = self.parse_type_spec()?;
        if elem.scalar == ScalarType::Qubit {
            self.errors.push(SyntaxError {
                message: "array element type must be a scalar type, not 'qubit'".to_string(),
                span: elem.span,
                hint: None,
            });
            return Err(());
        }
        self.expect(TokenKind::Comma)?;

        let (dims, dim_eq) = if self.eat(TokenKind::Dim).is_some() {
            self.expect(TokenKind::Assign)?;
            let expr = self.parse_expr()?;
            (Vec::new(), Some(expr))
        } else {
            let mut dims = Vec::new();
            loop {
                dims.push(self.parse_expr()?);
                if self.eat(TokenKind::Comma).is_none() {
                    break;
                }
                if matches!(self.peek_kind(), TokenKind::RBracket) {
                    break;
                }
            }
            (dims, None)
        };
        let rbrack = self.expect(TokenKind::RBracket)?;
        Ok(ArrayType {
            elem,
            dims,
            readonly,
            dim_eq,
            span: start_span.merge(rbrack.span),
        })
    }

    fn parse_array_decl(&mut self) -> Result<Stmt, ()> {
        let ty = self.parse_array_type()?;
        let name = self.expect_ident()?;
        let init = if self.eat(TokenKind::Assign).is_some() {
            Some(self.parse_expr()?)
        } else {
            None
        };
        let semi = self.expect(TokenKind::Semi)?;
        Ok(Stmt::ArrayDecl {
            span: ty.span.merge(semi.span),
            ty,
            name,
            init,
        })
    }

    fn parse_io_type(&mut self) -> Result<IoType, ()> {
        if matches!(self.peek_kind(), TokenKind::Array) {
            Ok(IoType::Array(self.parse_array_type()?))
        } else {
            Ok(IoType::Scalar(self.parse_type_spec()?))
        }
    }

    fn parse_input_decl(&mut self) -> Result<Stmt, ()> {
        let kw = self.bump();
        let ty = self.parse_io_type()?;
        let name = self.expect_ident()?;
        let semi = self.expect(TokenKind::Semi)?;
        Ok(Stmt::InputDecl {
            ty,
            name,
            span: kw.span.merge(semi.span),
        })
    }

    fn parse_alias_decl(&mut self) -> Result<Stmt, ()> {
        let kw = self.bump(); // let
        let name = self.expect_ident()?;
        self.expect(TokenKind::Assign)?;
        let first = self.parse_gate_operand()?;
        let mut terms = vec![first];
        while self.eat(TokenKind::PlusPlus).is_some() {
            terms.push(self.parse_gate_operand()?);
        }
        let alias_span = terms
            .first()
            .unwrap()
            .span()
            .merge(terms.last().unwrap().span());
        let semi = self.expect(TokenKind::Semi)?;
        Ok(Stmt::AliasDecl {
            name,
            value: AliasExpr {
                terms,
                span: alias_span,
            },
            span: kw.span.merge(semi.span),
        })
    }

    fn parse_gate_decl(&mut self) -> Result<Stmt, ()> {
        let kw = self.bump(); // gate
        let name = self.expect_ident()?;

        let mut params = Vec::new();
        if self.eat(TokenKind::LParen).is_some() {
            if !matches!(self.peek_kind(), TokenKind::RParen) {
                loop {
                    params.push(self.expect_ident()?);
                    if self.eat(TokenKind::Comma).is_none() {
                        break;
                    }
                    if matches!(self.peek_kind(), TokenKind::RParen) {
                        break;
                    }
                }
            }
            self.expect(TokenKind::RParen)?;
        }

        let mut qubits = Vec::new();
        loop {
            qubits.push(self.expect_ident()?);
            if self.eat(TokenKind::Comma).is_none() {
                break;
            }
            if matches!(self.peek_kind(), TokenKind::LBrace) {
                break;
            }
        }

        let (body, end_span) = self.parse_braced_block()?;
        Ok(Stmt::GateDecl {
            name,
            params,
            qubits,
            body,
            span: kw.span.merge(end_span),
        })
    }

    fn parse_modified_call_or_gphase(&mut self) -> Result<Stmt, ()> {
        let start_span = self.peek().span;
        let mut modifiers = Vec::new();

        while matches!(
            self.peek_kind(),
            TokenKind::Inv | TokenKind::Pow | TokenKind::Ctrl | TokenKind::NegCtrl
        ) {
            let mod_tok = self.bump();
            let kind = match mod_tok.kind {
                TokenKind::Inv => ModifierKind::Inv,
                TokenKind::Pow => {
                    self.expect(TokenKind::LParen)?;
                    let exp = self.parse_expr()?;
                    self.expect(TokenKind::RParen)?;
                    ModifierKind::Pow(exp)
                }
                TokenKind::Ctrl => {
                    let count = if self.eat(TokenKind::LParen).is_some() {
                        let e = self.parse_expr()?;
                        self.expect(TokenKind::RParen)?;
                        Some(e)
                    } else {
                        None
                    };
                    ModifierKind::Ctrl(count)
                }
                TokenKind::NegCtrl => {
                    let count = if self.eat(TokenKind::LParen).is_some() {
                        let e = self.parse_expr()?;
                        self.expect(TokenKind::RParen)?;
                        Some(e)
                    } else {
                        None
                    };
                    ModifierKind::NegCtrl(count)
                }
                _ => unreachable!(),
            };
            let at_tok = self.expect(TokenKind::At)?;
            modifiers.push(ModifierNode {
                kind,
                span: mod_tok.span.merge(at_tok.span),
            });
        }

        if self.eat(TokenKind::Gphase).is_some() {
            self.expect(TokenKind::LParen)?;
            let angle = self.parse_expr()?;
            self.expect(TokenKind::RParen)?;
            // `ctrl @ gphase(λ) a;` inside stdgates.inc takes qubit operands!
            let mut qubits = Vec::new();
            if !matches!(self.peek_kind(), TokenKind::Semi) {
                loop {
                    qubits.push(self.parse_gate_operand()?);
                    if self.eat(TokenKind::Comma).is_none() {
                        break;
                    }
                    if matches!(self.peek_kind(), TokenKind::Semi) {
                        break;
                    }
                }
            }
            let semi = self.expect(TokenKind::Semi)?;
            if qubits.is_empty() {
                return Ok(Stmt::Gphase {
                    modifiers,
                    angle,
                    span: start_span.merge(semi.span),
                });
            } else {
                // `ctrl @ gphase(λ) a;` is semantically a controlled global phase; represent as
                // internal `__gphase__` gate call so control wires bind identically to stdgates.inc.
                return Ok(Stmt::GateCall {
                    modifiers,
                    name: Ident {
                        name: "__gphase__".to_string(),
                        span: start_span,
                    },
                    params: vec![angle],
                    qubits,
                    span: start_span.merge(semi.span),
                });
            }
        }

        let name = self.expect_ident()?;
        let mut params = Vec::new();
        let mut had_parens = false;
        if self.eat(TokenKind::LParen).is_some() {
            had_parens = true;
            if !matches!(self.peek_kind(), TokenKind::RParen) {
                loop {
                    params.push(self.parse_expr()?);
                    if self.eat(TokenKind::Comma).is_none() {
                        break;
                    }
                    if matches!(self.peek_kind(), TokenKind::RParen) {
                        break;
                    }
                }
            }
            self.expect(TokenKind::RParen)?;
        }

        // A `def` call with all arguments in parens and no qubit operands
        // (`f(q[0]);`, `f();`) is a subroutine-call statement, not a gate call.
        // Gate-style calls (`bellprep bp;`, `Ty(a) q, b;`) fall through to the
        // existing qubit-operand loop below and are handled there.
        if modifiers.is_empty() && had_parens && matches!(self.peek_kind(), TokenKind::Semi) {
            let semi = self.expect(TokenKind::Semi)?;
            return Ok(Stmt::GateCall {
                modifiers,
                name,
                params,
                qubits: vec![],
                span: start_span.merge(semi.span),
            });
        }

        let mut qubits = Vec::new();
        loop {
            qubits.push(self.parse_gate_operand()?);
            if self.eat(TokenKind::Comma).is_none() {
                break;
            }
            if matches!(self.peek_kind(), TokenKind::Semi) {
                break;
            }
        }

        let semi = self.expect(TokenKind::Semi)?;
        Ok(Stmt::GateCall {
            modifiers,
            name,
            params,
            qubits,
            span: start_span.merge(semi.span),
        })
    }

    fn parse_measure_stmt(&mut self) -> Result<Stmt, ()> {
        let kw = self.bump(); // measure
        let qubit = self.parse_gate_operand()?;
        let target = if self.eat(TokenKind::Arrow).is_some() {
            Some(self.parse_indexed_target()?)
        } else {
            None
        };
        let semi = self.expect(TokenKind::Semi)?;
        Ok(Stmt::Measure {
            qubit,
            target,
            span: kw.span.merge(semi.span),
        })
    }

    fn parse_assign_stmt(&mut self) -> Result<Stmt, ()> {
        let target = self.parse_indexed_target()?;
        // `op=(EQUALS | CompoundAssignmentOperator)` — grammar assignmentStatement.
        let op_tok = self.bump();
        let value = match op_tok.kind {
            TokenKind::Assign => {
                // After `=`, the RHS is either `measure <operand>` or an expression.
                if self.eat(TokenKind::Measure).is_some() {
                    AssignRhs::Measure(self.parse_gate_operand()?)
                } else {
                    AssignRhs::Expr(self.parse_expr()?)
                }
            }
            op => {
                let compound = match op {
                    TokenKind::PlusEq => CompoundOp::Plus,
                    TokenKind::MinusEq => CompoundOp::Minus,
                    TokenKind::StarEq => CompoundOp::Star,
                    TokenKind::SlashEq => CompoundOp::Slash,
                    TokenKind::PercentEq => CompoundOp::Percent,
                    TokenKind::StarStarEq => CompoundOp::Pow,
                    TokenKind::AmpEq => CompoundOp::BitAnd,
                    TokenKind::PipeEq => CompoundOp::BitOr,
                    TokenKind::CaretEq => CompoundOp::BitXor,
                    TokenKind::ShlEq => CompoundOp::Shl,
                    TokenKind::ShrEq => CompoundOp::Shr,
                    _ => {
                        let found = self.peek();
                        self.errors.push(SyntaxError {
                            message: format!("expected '=', found {}", found.kind.description()),
                            span: found.span,
                            hint: None,
                        });
                        return Err(());
                    }
                };
                AssignRhs::Compound(compound, Box::new(self.parse_expr()?))
            }
        };
        let semi = self.expect(TokenKind::Semi)?;
        Ok(Stmt::Assign {
            span: target.span.merge(semi.span),
            target,
            value,
        })
    }

    fn parse_reset_stmt(&mut self) -> Result<Stmt, ()> {
        let kw = self.bump(); // reset
        let operand = self.parse_gate_operand()?;
        let semi = self.expect(TokenKind::Semi)?;
        Ok(Stmt::Reset {
            operand,
            span: kw.span.merge(semi.span),
        })
    }

    fn parse_barrier_stmt(&mut self) -> Result<Stmt, ()> {
        let kw = self.bump(); // barrier
        let mut operands = Vec::new();
        if !matches!(self.peek_kind(), TokenKind::Semi) {
            loop {
                operands.push(self.parse_gate_operand()?);
                if self.eat(TokenKind::Comma).is_none() {
                    break;
                }
                if matches!(self.peek_kind(), TokenKind::Semi) {
                    break;
                }
            }
        }
        let semi = self.expect(TokenKind::Semi)?;
        Ok(Stmt::Barrier {
            operands,
            span: kw.span.merge(semi.span),
        })
    }

    fn parse_nop_stmt(&mut self) -> Result<Stmt, ()> {
        let kw = self.bump(); // nop
        let mut operands = Vec::new();
        if !matches!(self.peek_kind(), TokenKind::Semi) {
            loop {
                operands.push(self.parse_gate_operand()?);
                if self.eat(TokenKind::Comma).is_none() {
                    break;
                }
                if matches!(self.peek_kind(), TokenKind::Semi) {
                    break;
                }
            }
        }
        let semi = self.expect(TokenKind::Semi)?;
        Ok(Stmt::Nop {
            operands,
            span: kw.span.merge(semi.span),
        })
    }

    fn parse_box_stmt(&mut self) -> Result<Stmt, ()> {
        let kw = self.bump(); // box
                              // Optional designator: `box [N] { ... }` — parsed and discarded.
        let label = if self.eat(TokenKind::LBracket).is_some() {
            let expr = self.parse_expr()?;
            self.expect(TokenKind::RBracket)?;
            Some(expr)
        } else {
            None
        };
        let (body, end_span) = self.parse_braced_block()?;
        Ok(Stmt::Box {
            label,
            body,
            span: kw.span.merge(end_span),
        })
    }

    fn parse_output_decl(&mut self) -> Result<Stmt, ()> {
        let kw = self.bump(); // output
        let ty = self.parse_io_type()?;
        let name = self.expect_ident()?;
        let semi = self.expect(TokenKind::Semi)?;
        Ok(Stmt::OutputDecl {
            ty,
            name,
            span: kw.span.merge(semi.span),
        })
    }

    fn parse_qreg_decl(&mut self) -> Result<Stmt, ()> {
        let kw = self.bump(); // qreg
        let name = self.expect_ident()?;
        let designator = if self.eat(TokenKind::LBracket).is_some() {
            let expr = self.parse_expr()?;
            self.expect(TokenKind::RBracket)?;
            Some(expr)
        } else {
            None
        };
        let semi = self.expect(TokenKind::Semi)?;
        let ty_span = kw.span.merge(semi.span);
        let ty = TypeSpec {
            scalar: ScalarType::Qubit,
            designator,
            span: ty_span,
        };
        Ok(Stmt::QuantumDecl {
            ty,
            name,
            span: ty_span,
        })
    }

    fn parse_creg_decl(&mut self) -> Result<Stmt, ()> {
        let kw = self.bump(); // creg
        let name = self.expect_ident()?;
        let designator = if self.eat(TokenKind::LBracket).is_some() {
            let expr = self.parse_expr()?;
            self.expect(TokenKind::RBracket)?;
            Some(expr)
        } else {
            None
        };
        let semi = self.expect(TokenKind::Semi)?;
        let ty_span = kw.span.merge(semi.span);
        let ty = TypeSpec {
            scalar: ScalarType::Bit,
            designator,
            span: ty_span,
        };
        Ok(Stmt::ClassicalDecl {
            is_const: false,
            ty,
            name,
            init: None,
            span: ty_span,
        })
    }

    fn parse_delay_stmt(&mut self) -> Result<Stmt, ()> {
        let kw = self.bump(); // delay
        self.expect(TokenKind::LBracket)?;
        let duration = self.parse_expr()?;
        self.expect(TokenKind::RBracket)?;

        let mut operands = Vec::new();
        if !matches!(self.peek_kind(), TokenKind::Semi) {
            loop {
                operands.push(self.parse_gate_operand()?);
                if self.eat(TokenKind::Comma).is_none() {
                    break;
                }
                if matches!(self.peek_kind(), TokenKind::Semi) {
                    break;
                }
            }
        }
        let semi = self.expect(TokenKind::Semi)?;
        Ok(Stmt::Delay {
            duration,
            operands,
            span: kw.span.merge(semi.span),
        })
    }

    fn parse_if_stmt(&mut self) -> Result<Stmt, ()> {
        let kw = self.bump(); // if
        self.expect(TokenKind::LParen)?;
        let condition = self.parse_expr()?;
        self.expect(TokenKind::RParen)?;

        let (then_body, mut end_span) = self.parse_block_or_single_stmt()?;
        let else_body = if self.eat(TokenKind::Else).is_some() {
            let (eb, else_end) = self.parse_block_or_single_stmt()?;
            end_span = else_end;
            Some(eb)
        } else {
            None
        };

        Ok(Stmt::If {
            condition,
            then_body,
            else_body,
            span: kw.span.merge(end_span),
        })
    }

    fn parse_for_stmt(&mut self) -> Result<Stmt, ()> {
        let kw = self.bump(); // for
        let var_ty = self.parse_type_spec()?;
        let var_name = self.expect_ident()?;
        self.expect(TokenKind::In)?;

        let iterable = match self.peek_kind() {
            TokenKind::LBracket => {
                let lbrack = self.bump();
                let range = self.parse_range_after_lbracket(lbrack.span, TokenKind::RBracket)?;
                ForIterable::Range(range)
            }
            TokenKind::LBrace => {
                let set = self.parse_discrete_set()?;
                ForIterable::Set(set)
            }
            _ => ForIterable::Expr(self.parse_expr()?),
        };

        let (body, end_span) = self.parse_block_or_single_stmt()?;
        Ok(Stmt::For {
            var_ty,
            var_name,
            iterable,
            body,
            span: kw.span.merge(end_span),
        })
    }

    fn parse_while_stmt(&mut self) -> Result<Stmt, ()> {
        let kw = self.bump(); // while
        self.expect(TokenKind::LParen)?;
        let condition = self.parse_expr()?;
        self.expect(TokenKind::RParen)?;
        let (body, end_span) = self.parse_block_or_single_stmt()?;
        Ok(Stmt::While {
            condition,
            body,
            span: kw.span.merge(end_span),
        })
    }

    fn parse_switch_stmt(&mut self) -> Result<Stmt, ()> {
        let kw = self.bump(); // switch
        self.expect(TokenKind::LParen)?;
        let selector = self.parse_expr()?;
        self.expect(TokenKind::RParen)?;
        self.expect(TokenKind::LBrace)?;

        let mut cases: Vec<SwitchCaseStmt> = Vec::new();
        let mut default: Option<Vec<Stmt>> = None;
        let mut saw_default = false;

        while !self.at_eof() && !matches!(self.peek_kind(), TokenKind::RBrace) {
            match self.peek_kind() {
                TokenKind::Case => {
                    let case_kw = self.bump();
                    if saw_default {
                        // Parse the scope first so error recovery always makes forward
                        // progress; reporting without consuming the stray scope would
                        // strand the parser at the switch's closing `}`.
                        let _ = self.parse_braced_block();
                        self.errors.push(SyntaxError {
                            message: "'case' statement after 'default'".into(),
                            span: case_kw.span,
                            hint: None,
                        });
                        return Err(());
                    }
                    let mut values = Vec::new();
                    loop {
                        values.push(self.parse_expr()?);
                        if self.eat(TokenKind::Comma).is_none() {
                            break;
                        }
                        // optional trailing comma before the braced scope
                        if matches!(self.peek_kind(), TokenKind::LBrace) {
                            break;
                        }
                    }
                    let (body, end_span) = self.parse_braced_block()?;
                    cases.push(SwitchCaseStmt {
                        values,
                        body,
                        span: case_kw.span.merge(end_span),
                    });
                }
                TokenKind::Default => {
                    let def_kw = self.bump();
                    // Parse the scope first so error recovery always makes forward
                    // progress; a duplicate `default` is reported without leaving the
                    // stray scope unconsumed (which would strand the parser at the
                    // switch's closing `}` and loop forever).
                    let (body, _) = self.parse_braced_block()?;
                    if default.is_some() {
                        self.errors.push(SyntaxError {
                            message: "duplicate 'default' branch in 'switch' statement".into(),
                            span: def_kw.span,
                            hint: None,
                        });
                        return Err(());
                    }
                    default = Some(body);
                    saw_default = true;
                }
                _ => {
                    let tok = self.peek();
                    self.errors.push(SyntaxError {
                        message: format!(
                            "expected 'case' or 'default' in 'switch' body, found {}",
                            tok.kind.description()
                        ),
                        span: tok.span,
                        hint: None,
                    });
                    return Err(());
                }
            }
        }

        let rbrace = self.expect(TokenKind::RBrace)?;
        Ok(Stmt::Switch {
            selector,
            cases,
            default,
            span: kw.span.merge(rbrace.span),
        })
    }

    fn parse_def_param(&mut self) -> Result<DefParameter, ()> {
        let start = self.peek().span;
        let ty = match self.peek_kind() {
            TokenKind::Qubit => DefParameterType::Qubit(self.parse_type_spec()?),
            TokenKind::Bit
            | TokenKind::Int
            | TokenKind::Uint
            | TokenKind::Float
            | TokenKind::Bool
            | TokenKind::Angle
            | TokenKind::DurationKw
            | TokenKind::Stretch
            | TokenKind::Complex => DefParameterType::Scalar(self.parse_type_spec()?),
            TokenKind::Creg | TokenKind::Qreg => {
                // `(CREG | QREG) Identifier designator?`: the register name is the
                // parameter's own name (there is no separate parameter name here).
                self.bump();
                let reg = self.expect_ident()?;
                let mut end_span = reg.span;
                if self.eat(TokenKind::LBracket).is_some() {
                    let _ = self.parse_expr()?;
                    let rbrack = self.expect(TokenKind::RBracket)?;
                    end_span = rbrack.span;
                }
                return Ok(DefParameter {
                    ty: DefParameterType::CregLike {
                        name: reg.clone(),
                        span: reg.span,
                    },
                    name: reg,
                    span: start.merge(end_span),
                });
            }
            TokenKind::Readonly | TokenKind::Mutable | TokenKind::Array => {
                DefParameterType::ArrayRef(self.parse_array_type()?)
            }
            _ => {
                let found = self.peek();
                self.errors.push(SyntaxError {
                    message: format!(
                        "expected parameter type, found {}",
                        found.kind.description()
                    ),
                    span: found.span,
                    hint: None,
                });
                return Err(());
            }
        };
        let ident = self.expect_ident()?; // the parameter's own name
        let span = start.merge(ident.span);
        Ok(DefParameter {
            ty,
            name: ident,
            span,
        })
    }

    fn parse_return_stmt(&mut self) -> Result<Stmt, ()> {
        let kw = self.bump(); // return
        let value = if matches!(self.peek_kind(), TokenKind::Semi) {
            None // bare `return;`
        } else if self.eat(TokenKind::Measure).is_some() {
            Some(ReturnExpr::Measure(self.parse_gate_operand()?))
        } else {
            // `expression | quantumCallExpression`: parse_expr handles both once
            // parse_prefix_expr produces Expr::QuantumCall (Step 3f). A gate call in
            // return position (`return h q;`) arrives as Expr::QuantumCall inside
            // ReturnExpr::Expr; lowering defers it (Step 6c).
            Some(ReturnExpr::Expr(self.parse_expr()?))
        };
        let semi = self.expect(TokenKind::Semi)?;
        Ok(Stmt::Return {
            value,
            span: kw.span.merge(semi.span),
        })
    }

    fn parse_extern_stmt(&mut self) -> Result<Stmt, ()> {
        let kw = self.bump(); // extern
        let name = self.expect_ident()?;
        self.expect(TokenKind::LParen)?;

        let mut args = Vec::new();
        if !matches!(self.peek_kind(), TokenKind::RParen) {
            loop {
                args.push(self.parse_extern_arg()?);
                if self.eat(TokenKind::Comma).is_none() {
                    break;
                }
                if matches!(self.peek_kind(), TokenKind::RParen) {
                    break;
                }
            }
        }
        self.expect(TokenKind::RParen)?;

        let return_type = if self.eat(TokenKind::Arrow).is_some() {
            Some(self.parse_type_spec()?)
        } else {
            None
        };
        let semi = self.expect(TokenKind::Semi)?;
        Ok(Stmt::Extern {
            name,
            args,
            return_type,
            span: kw.span.merge(semi.span),
        })
    }

    fn parse_extern_arg(&mut self) -> Result<ExternArgument, ()> {
        let start = self.peek().span;
        match self.peek_kind() {
            TokenKind::Bit
            | TokenKind::Int
            | TokenKind::Uint
            | TokenKind::Float
            | TokenKind::Angle
            | TokenKind::Bool
            | TokenKind::DurationKw
            | TokenKind::Stretch
            | TokenKind::Complex => {
                let ty = self.parse_type_spec()?;
                // Leniency: the vendored grammar has no param name for extern args,
                // but a trailing identifier is harmless and matches how users write
                // them. Consume and discard it if present.
                if matches!(self.peek_kind(), TokenKind::Ident) {
                    let _ = self.expect_ident()?;
                }
                Ok(ExternArgument::Scalar(ty))
            }
            TokenKind::Creg => {
                self.bump();
                let name = if matches!(self.peek_kind(), TokenKind::Ident) {
                    Some(self.expect_ident()?)
                } else {
                    None
                };
                if self.eat(TokenKind::LBracket).is_some() {
                    let _ = self.parse_expr()?;
                    self.expect(TokenKind::RBracket)?;
                }
                Ok(ExternArgument::Creg { name, span: start })
            }
            TokenKind::Readonly | TokenKind::Mutable | TokenKind::Array => {
                let ty = self.parse_array_type()?;
                let mut end_span = ty.span;
                if matches!(self.peek_kind(), TokenKind::Ident) {
                    let id = self.expect_ident()?;
                    end_span = id.span;
                }
                Ok(ExternArgument::ArrayRef {
                    ty,
                    span: start.merge(end_span),
                })
            }
            _ => {
                let found = self.peek();
                self.errors.push(SyntaxError {
                    message: format!(
                        "expected extern argument type, found {}",
                        found.kind.description()
                    ),
                    span: found.span,
                    hint: None,
                });
                Err(())
            }
        }
    }

    fn parse_def_stmt(&mut self) -> Result<Stmt, ()> {
        let keyword = self.bump();
        let name = self.expect_ident()?;
        self.expect(TokenKind::LParen)?;

        let mut params = Vec::new();

        if !matches!(self.peek_kind(), TokenKind::RParen) {
            loop {
                params.push(self.parse_def_param()?);
                if self.eat(TokenKind::Comma).is_none() {
                    break;
                }
                if matches!(self.peek_kind(), TokenKind::RParen) {
                    break;
                }
            }
        }

        self.expect(TokenKind::RParen)?;

        let return_type = if self.eat(TokenKind::Arrow).is_some() {
            Some(self.parse_type_spec()?)
        } else {
            None
        };

        let (body, end_span) = self.parse_braced_block()?;

        Ok(Stmt::Def {
            name,
            params,
            return_type,
            body,
            span: keyword.span.merge(end_span),
        })
    }

    fn parse_unsupported_construct(&mut self) -> Result<Stmt, ()> {
        let start = self.bump();
        let name = start.kind.description().trim_matches('\'').to_string();
        let mut end_span = start.span;
        let mut brace_depth = 0usize;
        while !self.at_eof() {
            let tok = self.bump();
            end_span = tok.span;
            match tok.kind {
                TokenKind::LBrace => brace_depth += 1,
                TokenKind::RBrace => {
                    brace_depth = brace_depth.saturating_sub(1);
                    if brace_depth == 0 {
                        break;
                    }
                }
                TokenKind::Semi if brace_depth == 0 => break,
                _ => {}
            }
        }
        Ok(Stmt::Unsupported {
            construct: name,
            span: start.span.merge(end_span),
        })
    }

    fn parse_block_or_single_stmt(&mut self) -> Result<(Vec<Stmt>, SourceSpan), ()> {
        if matches!(self.peek_kind(), TokenKind::LBrace) {
            self.parse_braced_block()
        } else {
            let stmt = self.parse_stmt()?;
            let sp = stmt.span();
            Ok((vec![stmt], sp))
        }
    }

    fn parse_braced_block(&mut self) -> Result<(Vec<Stmt>, SourceSpan), ()> {
        let lbrace = self.expect(TokenKind::LBrace)?;
        let mut stmts = Vec::new();
        while !self.at_eof() && !matches!(self.peek_kind(), TokenKind::RBrace) {
            match self.parse_stmt() {
                Ok(s) => stmts.push(s),
                Err(()) => self.synchronize(),
            }
        }
        let rbrace = self.expect(TokenKind::RBrace)?;
        Ok((stmts, lbrace.span.merge(rbrace.span)))
    }

    fn parse_gate_operand(&mut self) -> Result<GateOperand, ()> {
        match self.peek_kind() {
            TokenKind::HardwareQubit => {
                let tok = self.bump();
                let id = self.parse_hardware_qubit(tok.span)?;
                Ok(GateOperand::Hardware { id, span: tok.span })
            }
            TokenKind::Ident => {
                let target = self.parse_indexed_target()?;
                Ok(GateOperand::Indexed {
                    name: target.name,
                    indices: target.indices,
                    span: target.span,
                })
            }
            _ => {
                let found = self.peek();
                self.errors.push(SyntaxError {
                    message: format!("expected qubit operand, found {}", found.kind.description()),
                    span: found.span,
                    hint: None,
                });
                Err(())
            }
        }
    }

    fn parse_indexed_target(&mut self) -> Result<IndexedTarget, ()> {
        let name = self.expect_ident()?;
        let mut end_span = name.span;
        let mut indices = Vec::new();
        while self.eat(TokenKind::LBracket).is_some() {
            let (items, rbrack_span) = self.parse_index_items_until_rbracket()?;
            end_span = rbrack_span;
            indices.extend(items);
        }
        Ok(IndexedTarget {
            span: name.span.merge(end_span),
            name,
            indices,
        })
    }

    /// Parses `indexOperator` contents after `[` through the closing `]`:
    /// either a discrete `{...}` set or a comma-separated list of expressions
    /// and ranges (with optional trailing comma).
    fn parse_index_items_until_rbracket(&mut self) -> Result<(Vec<IndexItem>, SourceSpan), ()> {
        if matches!(self.peek_kind(), TokenKind::LBrace) {
            let set = self.parse_discrete_set()?;
            let rbrack = self.expect(TokenKind::RBracket)?;
            return Ok((vec![IndexItem::Set(set)], rbrack.span));
        }

        let mut items = Vec::new();
        loop {
            let item_start = self.peek().span;
            if let Some(colon) = self.eat(TokenKind::Colon) {
                let range = self.parse_range_tail_inner(
                    item_start,
                    colon.span,
                    None,
                    true,
                    TokenKind::RBracket,
                )?;
                items.push(IndexItem::Range(range));
            } else {
                let first = self.parse_expr()?;
                if let Some(colon) = self.eat(TokenKind::Colon) {
                    let range = self.parse_range_tail_inner(
                        first.span(),
                        colon.span,
                        Some(first),
                        true,
                        TokenKind::RBracket,
                    )?;
                    items.push(IndexItem::Range(range));
                } else {
                    items.push(IndexItem::Single(first));
                }
            }
            if self.eat(TokenKind::Comma).is_none() {
                break;
            }
            if matches!(self.peek_kind(), TokenKind::RBracket) {
                break;
            }
        }
        let rbrack = self.expect(TokenKind::RBracket)?;
        Ok((items, rbrack.span))
    }

    fn parse_range_after_lbracket(
        &mut self,
        start_span: SourceSpan,
        closing: TokenKind,
    ) -> Result<RangeExpr, ()> {
        if let Some(colon) = self.eat(TokenKind::Colon) {
            self.parse_range_tail(start_span, colon.span, None, closing)
        } else {
            let first = self.parse_expr()?;
            let colon = self.expect(TokenKind::Colon)?;
            self.parse_range_tail(start_span, colon.span, Some(first), closing)
        }
    }

    /// Parses `<second>? ( ':' <third>? )? <closing>` after the first `:` has been consumed.
    fn parse_range_tail(
        &mut self,
        start_span: SourceSpan,
        colon_span: SourceSpan,
        first: Option<Expr>,
        closing: TokenKind,
    ) -> Result<RangeExpr, ()> {
        let mut range =
            self.parse_range_tail_inner(start_span, colon_span, first, false, closing)?;
        let end_tok = self.expect(closing)?;
        range.span = start_span.merge(end_tok.span);
        Ok(range)
    }

    /// Parses `<second>? ( ':' <third>? )?` after the first `:` without consuming the delimiter.
    fn parse_range_tail_inner(
        &mut self,
        start_span: SourceSpan,
        colon_span: SourceSpan,
        first: Option<Expr>,
        stop_at_comma: bool,
        closing: TokenKind,
    ) -> Result<RangeExpr, ()> {
        let at_end = |kind: TokenKind| {
            kind == closing || (stop_at_comma && matches!(kind, TokenKind::Comma))
        };
        let mut end_span = colon_span;
        let second = if !at_end(self.peek_kind()) && !matches!(self.peek_kind(), TokenKind::Colon) {
            let e = self.parse_expr()?;
            end_span = e.span();
            Some(e)
        } else {
            None
        };

        let (step, stop) = if let Some(c2) = self.eat(TokenKind::Colon) {
            end_span = c2.span;
            let third = if !at_end(self.peek_kind()) {
                let e = self.parse_expr()?;
                end_span = e.span();
                Some(e)
            } else {
                None
            };
            (second, third)
        } else {
            (None, second)
        };

        Ok(RangeExpr {
            start: first,
            step,
            stop,
            span: start_span.merge(end_span),
        })
    }

    fn parse_discrete_set(&mut self) -> Result<Vec<Expr>, ()> {
        self.expect(TokenKind::LBrace)?;
        let mut items = Vec::new();
        if !matches!(self.peek_kind(), TokenKind::RBrace) {
            loop {
                items.push(self.parse_expr()?);
                if self.eat(TokenKind::Comma).is_none() {
                    break;
                }
                if matches!(self.peek_kind(), TokenKind::RBrace) {
                    break;
                }
            }
        }
        self.expect(TokenKind::RBrace)?;
        Ok(items)
    }

    // -------------------------------------------------------------------------
    // Pratt Expression Parser
    // -------------------------------------------------------------------------

    fn parse_expr(&mut self) -> Result<Expr, ()> {
        self.parse_expr_bp(0)
    }

    fn parse_expr_bp(&mut self, min_bp: u8) -> Result<Expr, ()> {
        let mut lhs = self.parse_prefix_expr()?;

        loop {
            // Postfix array indexing inside expressions: `c[0] == 1`, `a[i][j]`, `a[i, j]`
            if matches!(self.peek_kind(), TokenKind::LBracket) {
                let l_bp = 25;
                if l_bp < min_bp {
                    break;
                }
                self.bump(); // [
                let (idx_items, rbrack_span) = self.parse_index_items_until_rbracket()?;
                for idx_item in idx_items {
                    let span = lhs.span().merge(rbrack_span);
                    lhs = Expr::Index {
                        target: Box::new(lhs),
                        index: Box::new(idx_item),
                        span,
                    };
                }
                continue;
            }

            let Some((op, l_bp, r_bp)) = infix_binding_power(self.peek_kind()) else {
                break;
            };
            if l_bp < min_bp {
                break;
            }
            self.bump();
            let rhs = self.parse_expr_bp(r_bp)?;
            let span = lhs.span().merge(rhs.span());
            lhs = Expr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                span,
            };
        }

        Ok(lhs)
    }

    fn parse_prefix_expr(&mut self) -> Result<Expr, ()> {
        let tok = self.peek();
        match tok.kind {
            TokenKind::Minus | TokenKind::Plus | TokenKind::Bang | TokenKind::Tilde => {
                self.bump();
                let op = match tok.kind {
                    TokenKind::Minus => UnaryOp::Neg,
                    TokenKind::Plus => UnaryOp::Pos,
                    TokenKind::Bang => UnaryOp::LogNot,
                    TokenKind::Tilde => UnaryOp::BitNot,
                    _ => unreachable!(),
                };
                // Note: in OpenQASM 3 / Python / math, `-x ** 2` parses as `-(x ** 2)`,
                // so unary prefix has binding power 21 < `**` (22, 21) or right of `**` `2**-1` works!
                let operand = self.parse_expr_bp(21)?;
                let span = tok.span.merge(operand.span());
                Ok(Expr::Unary {
                    op,
                    operand: Box::new(operand),
                    span,
                })
            }
            TokenKind::IntLit => {
                self.bump();
                let value = self.parse_int_lit(tok.span)?;
                Ok(Expr::IntLit {
                    value,
                    span: tok.span,
                })
            }
            TokenKind::FloatLit => {
                self.bump();
                let value = self.parse_float_lit(tok.span)?;
                Ok(Expr::FloatLit {
                    value,
                    span: tok.span,
                })
            }
            TokenKind::True => {
                self.bump();
                Ok(Expr::BoolLit {
                    value: true,
                    span: tok.span,
                })
            }
            TokenKind::False => {
                self.bump();
                Ok(Expr::BoolLit {
                    value: false,
                    span: tok.span,
                })
            }
            TokenKind::StringLit => {
                self.bump();
                Ok(Expr::StringLit {
                    value: decode_string_lit(self.text(tok.span)),
                    span: tok.span,
                })
            }
            TokenKind::DurationLit(unit) => {
                self.bump();
                let value = self.parse_duration_value(tok.span)?;
                Ok(Expr::DurationLit {
                    value,
                    unit,
                    span: tok.span,
                })
            }
            TokenKind::LParen => {
                self.bump();
                let inner = self.parse_expr_bp(0)?;
                self.expect(TokenKind::RParen)?;
                Ok(inner)
            }
            TokenKind::LBrace => self.parse_array_literal(),
            TokenKind::DurationOf => {
                let kw = self.bump();
                self.expect(TokenKind::LParen)?;
                let (body, _) = self.parse_braced_block()?;
                let rparen = self.expect(TokenKind::RParen)?;
                Ok(Expr::DurationOf {
                    body,
                    span: kw.span.merge(rparen.span),
                })
            }
            TokenKind::Ident => {
                self.bump();
                let ident = Ident {
                    name: self.text(tok.span).to_string(),
                    span: tok.span,
                };

                // Optional `(args)` — present for `rz(pi/2)`, `f(x)`, `fn(q)`, `f()`.
                let mut args = Vec::new();
                let mut span_end = ident.span;
                let mut had_parens = false;
                if self.eat(TokenKind::LParen).is_some() {
                    had_parens = true;
                    if !matches!(self.peek_kind(), TokenKind::RParen) {
                        loop {
                            args.push(self.parse_expr_bp(0)?);
                            if self.eat(TokenKind::Comma).is_none() {
                                break;
                            }
                            if matches!(self.peek_kind(), TokenKind::RParen) {
                                break;
                            }
                        }
                    }
                    let rparen = self.expect(TokenKind::RParen)?;
                    span_end = span_end.merge(rparen.span);
                }

                // If a gate operand follows (identifier or `$N` hardware qubit), this is a
                // `quantumCallExpression` (`h q`, `rz(pi/2) q`, `cx $0, $1`). No valid infix
                // operator in OpenQASM 3.0 starts with an identifier or `$N`, so this
                // lookahead never mis-fires on ordinary expressions.
                if matches!(
                    self.peek_kind(),
                    TokenKind::Ident | TokenKind::HardwareQubit
                ) {
                    let mut qubits = Vec::new();
                    loop {
                        qubits.push(self.parse_gate_operand()?);
                        if self.eat(TokenKind::Comma).is_none() {
                            break;
                        }
                    }
                    let span = span_end.merge(qubits.last().unwrap().span());
                    return Ok(Expr::QuantumCall {
                        name: ident,
                        args,
                        qubits,
                        span,
                    });
                }

                if args.is_empty() && !had_parens {
                    Ok(Expr::Ident(ident))
                } else {
                    Ok(Expr::Call {
                        callee: ident,
                        args,
                        span: span_end,
                    })
                }
            }
            TokenKind::Int
            | TokenKind::Uint
            | TokenKind::Float
            | TokenKind::Angle
            | TokenKind::Bool
            | TokenKind::Bit
            | TokenKind::DurationKw
            | TokenKind::Stretch
            | TokenKind::Complex => {
                let ty = self.parse_type_spec()?; // consumes the optional [designator]
                self.expect(TokenKind::LParen)?;
                let operand = self.parse_expr()?;
                let rparen = self.expect(TokenKind::RParen)?;
                let span = ty.span.merge(rparen.span);
                let designator = ty.designator.clone().map(Box::new);
                Ok(Expr::Cast {
                    ty: Box::new(ty),
                    designator,
                    operand: Box::new(operand),
                    span,
                })
            }
            _ => {
                self.errors.push(SyntaxError {
                    message: format!("expected expression, found {}", tok.kind.description()),
                    span: tok.span,
                    hint: None,
                });
                Err(())
            }
        }
    }
    fn parse_array_literal(&mut self) -> Result<Expr, ()> {
        let lbrace = self.expect(TokenKind::LBrace)?;
        let mut elems = Vec::new();
        if !matches!(self.peek_kind(), TokenKind::RBrace) {
            loop {
                elems.push(self.parse_expr()?);
                if self.eat(TokenKind::Comma).is_none() {
                    break;
                }
                if matches!(self.peek_kind(), TokenKind::RBrace) {
                    break;
                }
            }
        }
        let rbrace = self.expect(TokenKind::RBrace)?;
        Ok(Expr::ArrayLiteral {
            elems,
            span: lbrace.span.merge(rbrace.span),
        })
    }
}

fn decode_string_lit(raw: &str) -> String {
    let Some(quote) = raw.chars().next() else {
        return String::new();
    };
    let rest = &raw[quote.len_utf8()..];
    let inner = rest.strip_suffix(quote).unwrap_or(rest);
    if !inner.contains('\\') {
        return inner.to_string();
    }
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some('"') => out.push('"'),
                Some('\'') => out.push('\''),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn strip_cal_comments(raw: &str) -> String {
    if !raw.contains("//") && !raw.contains("/*") {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' | '\'' => {
                out.push(ch);
                while let Some(sc) = chars.next() {
                    out.push(sc);
                    if sc == '\\' {
                        if let Some(esc) = chars.next() {
                            out.push(esc);
                        }
                    } else if sc == ch {
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'/') => {
                chars.next();
                while let Some(&nc) = chars.peek() {
                    if nc == '\n' {
                        break;
                    }
                    chars.next();
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                out.push(' ');
                while let Some(bc) = chars.next() {
                    if bc == '*' && chars.peek() == Some(&'/') {
                        chars.next();
                        break;
                    }
                }
            }
            _ => out.push(ch),
        }
    }
    out
}
fn infix_binding_power(kind: TokenKind) -> Option<(BinaryOp, u8, u8)> {
    let bp = match kind {
        TokenKind::PipePipe => (BinaryOp::LogOr, 1, 2),
        TokenKind::AmpAmp => (BinaryOp::LogAnd, 3, 4),
        TokenKind::Pipe => (BinaryOp::BitOr, 5, 6),
        TokenKind::Caret => (BinaryOp::BitXor, 7, 8),
        TokenKind::Amp => (BinaryOp::BitAnd, 9, 10),
        TokenKind::EqEq => (BinaryOp::Eq, 11, 12),
        TokenKind::BangEq => (BinaryOp::Ne, 11, 12),
        TokenKind::Lt => (BinaryOp::Lt, 13, 14),
        TokenKind::LtEq => (BinaryOp::Le, 13, 14),
        TokenKind::Gt => (BinaryOp::Gt, 13, 14),
        TokenKind::GtEq => (BinaryOp::Ge, 13, 14),
        TokenKind::Shl => (BinaryOp::Shl, 15, 16),
        TokenKind::Shr => (BinaryOp::Shr, 15, 16),
        TokenKind::Plus => (BinaryOp::Add, 17, 18),
        TokenKind::Minus => (BinaryOp::Sub, 17, 18),
        TokenKind::Star => (BinaryOp::Mul, 19, 20),
        TokenKind::Slash => (BinaryOp::Div, 19, 20),
        TokenKind::Percent => (BinaryOp::Rem, 19, 20),
        // Right-associative exponentiation (`2 ** 3 ** 2 == 2 ** (3 ** 2)`)
        TokenKind::StarStar => (BinaryOp::Pow, 23, 22),
        _ => return None,
    };
    Some(bp)
}
