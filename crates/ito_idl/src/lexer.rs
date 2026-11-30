use crate::error::IdlError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TokenKind {
    Ident(String),
    Number(u32),
    StringLit(String),
    At,
    Lt,
    Gt,
    LBrace,
    RBrace,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Colon,
    Semicolon,
    Comma,
    Dot,
    Equals,
    Question,
    Arrow,
    Eof,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Token {
    pub(crate) kind: TokenKind,
    pub(crate) line: usize,
    pub(crate) column: usize,
}

struct Cursor<'a> {
    source: &'a str,
    index: usize,
    line: usize,
    column: usize,
}

impl Cursor<'_> {
    fn read_number(&mut self, start_col: usize) -> Result<u32, IdlError> {
        let bytes = self.source.as_bytes();
        let start = self.index;
        while bytes.get(self.index).is_some_and(u8::is_ascii_digit) {
            self.index += 1;
            self.column += 1;
        }
        let raw = &self.source[start..self.index];
        let parsed = raw.parse::<u32>();
        parsed.map_err(|_| IdlError::syntax(self.line, start_col, format!("invalid integer `{raw}`")))
    }

    fn read_ident(&mut self) -> String {
        let bytes = self.source.as_bytes();
        let start = self.index;
        while bytes.get(self.index).is_some_and(|ch| *ch == b'_' || ch.is_ascii_alphanumeric()) {
            self.index += 1;
            self.column += 1;
        }
        self.source[start..self.index].to_owned()
    }

    fn read_string(&mut self, start_col: usize) -> Result<String, IdlError> {
        let bytes = self.source.as_bytes();
        self.index += 1;
        self.column += 1;
        let mut out = String::new();
        while let Some(&byte) = bytes.get(self.index) {
            if byte == b'"' {
                self.index += 1;
                self.column += 1;
                return Ok(out);
            }
            if byte == b'\n' {
                return Err(IdlError::syntax(self.line, start_col, "unterminated string literal"));
            }
            if byte == b'\\' {
                self.index += 1;
                self.column += 1;
                let Some(&escaped) = bytes.get(self.index) else {
                    return Err(IdlError::syntax(self.line, start_col, "unterminated escape sequence"));
                };
                out.push(escaped as char);
                self.index += 1;
                self.column += 1;
                continue;
            }
            out.push(byte as char);
            self.index += 1;
            self.column += 1;
        }
        Err(IdlError::syntax(self.line, start_col, "unterminated string literal"))
    }
}

pub(crate) fn tokenize(source: &str) -> Result<Vec<Token>, IdlError> {
    let bytes = source.as_bytes();
    let mut cur = Cursor { source, index: 0, line: 1, column: 1 };
    let mut tokens = Vec::new();

    while let Some(&byte) = bytes.get(cur.index) {
        if byte == b'\n' {
            cur.index += 1;
            cur.line += 1;
            cur.column = 1;
            continue;
        }
        if byte.is_ascii_whitespace() {
            cur.index += 1;
            cur.column += 1;
            continue;
        }
        if byte == b'/' && bytes.get(cur.index + 1) == Some(&b'/') {
            skip_line_comment(bytes, &mut cur.index, &mut cur.column);
            continue;
        }
        let start_col = cur.column;
        if byte == b'-' && bytes.get(cur.index + 1) == Some(&b'>') {
            tokens.push(Token { kind: TokenKind::Arrow, line: cur.line, column: start_col });
            cur.index += 2;
            cur.column += 2;
            continue;
        }
        if byte == b'"' {
            let text = cur.read_string(start_col)?;
            tokens.push(Token { kind: TokenKind::StringLit(text), line: cur.line, column: start_col });
            continue;
        }
        if let Some(kind) = single_char_token(byte) {
            tokens.push(Token { kind, line: cur.line, column: start_col });
            cur.index += 1;
            cur.column += 1;
            continue;
        }
        if byte.is_ascii_digit() {
            let number = cur.read_number(start_col)?;
            tokens.push(Token { kind: TokenKind::Number(number), line: cur.line, column: start_col });
            continue;
        }
        if byte == b'_' || byte.is_ascii_alphabetic() {
            let ident = cur.read_ident();
            tokens.push(Token { kind: TokenKind::Ident(ident), line: cur.line, column: start_col });
            continue;
        }
        let ch = byte as char;
        let msg = format!("unexpected character `{ch}`");
        return Err(IdlError::syntax(cur.line, start_col, msg));
    }

    tokens.push(Token { kind: TokenKind::Eof, line: cur.line, column: cur.column });
    Ok(tokens)
}

fn skip_line_comment(bytes: &[u8], index: &mut usize, column: &mut usize) {
    *index += 2;
    *column += 2;
    while let Some(&ch) = bytes.get(*index) {
        if ch == b'\n' {
            break;
        }
        *index += 1;
        *column += 1;
    }
}

fn single_char_token(byte: u8) -> Option<TokenKind> {
    match byte {
        b'@' => Some(TokenKind::At),
        b'<' => Some(TokenKind::Lt),
        b'>' => Some(TokenKind::Gt),
        b'{' => Some(TokenKind::LBrace),
        b'}' => Some(TokenKind::RBrace),
        b'(' => Some(TokenKind::LParen),
        b')' => Some(TokenKind::RParen),
        b'[' => Some(TokenKind::LBracket),
        b']' => Some(TokenKind::RBracket),
        b':' => Some(TokenKind::Colon),
        b';' => Some(TokenKind::Semicolon),
        b',' => Some(TokenKind::Comma),
        b'.' => Some(TokenKind::Dot),
        b'=' => Some(TokenKind::Equals),
        b'?' => Some(TokenKind::Question),
        _ => None,
    }
}
