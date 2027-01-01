//! AIP-160 filter parser and per-resource evaluator for Utila v2 list endpoints.

use std::fmt;

use regex::Regex;

/// Structured parse or validation error returned as HTTP `400 INVALID_ARGUMENT`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterError {
    pub offset: usize,
    pub message: String,
}

impl fmt::Display for FilterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "invalid filter at byte {}: {}",
            self.offset, self.message
        )
    }
}

impl std::error::Error for FilterError {}

/// Comparison operator in an AIP-160 filter expression.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// Scalar argument or RHS literal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Str(String),
    Bool(bool),
    Ident(String),
}

impl Value {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Str(s) | Self::Ident(s) => s.as_str(),
            Self::Bool(true) => "true",
            Self::Bool(false) => "false",
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            Self::Str(s) | Self::Ident(s) if s.eq_ignore_ascii_case("true") => Some(true),
            Self::Str(s) | Self::Ident(s) if s.eq_ignore_ascii_case("false") => Some(false),
            _ => None,
        }
    }
}

/// Parsed AIP-160 expression AST.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expr {
    And(Box<Self>, Box<Self>),
    Or(Box<Self>, Box<Self>),
    Not(Box<Self>),
    Compare {
        field: String,
        op: CompOp,
        value: Value,
        offset: usize,
    },
    Call {
        name: String,
        args: Vec<Value>,
        offset: usize,
    },
    Flag {
        field: String,
        offset: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TokenKind {
    And,
    Or,
    Not,
    Minus,
    LParen,
    RParen,
    Comma,
    Op(CompOp),
    Str(String),
    Ident(String),
}

#[derive(Debug, Clone)]
struct Token {
    kind: TokenKind,
    offset: usize,
}

/// Parse an AIP-160 filter expression into an [`Expr`] AST.
pub fn parse(input: &str) -> Result<Expr, FilterError> {
    let tokens = tokenize(input)?;
    if tokens.is_empty() {
        return Err(FilterError {
            offset: 0,
            message: "empty filter expression".into(),
        });
    }
    let mut parser = Parser { tokens, pos: 0 };
    let expr = parser.parse_or()?;
    if let Some(tok) = parser.peek() {
        return Err(FilterError {
            offset: tok.offset,
            message: format!("unexpected trailing token `{:?}`", tok.kind),
        });
    }
    Ok(expr)
}

fn tokenize(input: &str) -> Result<Vec<Token>, FilterError> {
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while let Some(&b) = bytes.get(i) {
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let (tok, next) = lex_one_token(input, bytes, i, b)?;
        out.push(tok);
        i = next;
    }
    Ok(out)
}

fn lex_one_token(
    input: &str,
    bytes: &[u8],
    i: usize,
    b: u8,
) -> Result<(Token, usize), FilterError> {
    let (kind, next) = match b {
        b'(' => (TokenKind::LParen, i + 1),
        b')' => (TokenKind::RParen, i + 1),
        b',' => (TokenKind::Comma, i + 1),
        b'-' => (TokenKind::Minus, i + 1),
        b'=' => (
            TokenKind::Op(CompOp::Eq),
            if bytes.get(i + 1) == Some(&b'=') {
                i + 2
            } else {
                i + 1
            },
        ),
        b'!' if bytes.get(i + 1) == Some(&b'=') => (TokenKind::Op(CompOp::Ne), i + 2),
        b'<' => lex_rel_op(bytes, i, CompOp::Lt, CompOp::Le),
        b'>' => lex_rel_op(bytes, i, CompOp::Gt, CompOp::Ge),
        b'"' | b'\'' => {
            let (s, next) = lex_string(input, i, b)?;
            (TokenKind::Str(s), next)
        }
        _ if is_ident_char(b) => {
            let (word, next) = lex_ident(input, i);
            let kind = match word {
                "AND" => TokenKind::And,
                "OR" => TokenKind::Or,
                "NOT" => TokenKind::Not,
                _ => TokenKind::Ident(word.to_string()),
            };
            (kind, next)
        }
        _ => {
            return Err(FilterError {
                offset: i,
                message: format!("unexpected character `{}`", char::from(b)),
            });
        }
    };
    Ok((Token { kind, offset: i }, next))
}

fn lex_rel_op(bytes: &[u8], i: usize, single: CompOp, eq: CompOp) -> (TokenKind, usize) {
    if bytes.get(i + 1) == Some(&b'=') {
        (TokenKind::Op(eq), i + 2)
    } else {
        (TokenKind::Op(single), i + 1)
    }
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'/')
}

fn lex_ident(input: &str, start: usize) -> (&str, usize) {
    let bytes = input.as_bytes();
    let mut i = start;
    while let Some(&b) = bytes.get(i) {
        if is_ident_char(b) || (i > start && b == b'-') {
            i += 1;
        } else {
            break;
        }
    }
    let slice = input.get(start..i).unwrap_or("");
    (slice, i)
}

fn lex_string(input: &str, start: usize, quote: u8) -> Result<(String, usize), FilterError> {
    let bytes = input.as_bytes();
    let mut i = start + 1;
    let mut out = String::new();
    while i < bytes.len() {
        let Some(&b) = bytes.get(i) else {
            break;
        };
        if b == b'\\' {
            let Some(&esc) = bytes.get(i + 1) else {
                return Err(FilterError {
                    offset: i,
                    message: "unterminated escape sequence".into(),
                });
            };
            out.push(char::from(esc));
            i += 2;
        } else if b == quote {
            return Ok((out, i + 1));
        } else {
            let ch = input
                .get(i..)
                .and_then(|s| s.chars().next())
                .ok_or_else(|| FilterError {
                    offset: i,
                    message: "invalid utf-8 in string literal".into(),
                })?;
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    Err(FilterError {
        offset: start,
        message: "unterminated string literal".into(),
    })
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        let tok = self.tokens.get(self.pos).cloned();
        if tok.is_some() {
            self.pos += 1;
        }
        tok
    }

    fn parse_or(&mut self) -> Result<Expr, FilterError> {
        let mut left = self.parse_and()?;
        while matches!(self.peek().map(|t| &t.kind), Some(TokenKind::Or)) {
            self.next();
            let right = self.parse_and()?;
            left = Expr::Or(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, FilterError> {
        let mut left = self.parse_unary()?;
        while matches!(self.peek().map(|t| &t.kind), Some(TokenKind::And)) {
            self.next();
            let right = self.parse_unary()?;
            left = Expr::And(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, FilterError> {
        if matches!(
            self.peek().map(|t| &t.kind),
            Some(TokenKind::Not | TokenKind::Minus)
        ) {
            self.next();
            let inner = self.parse_unary()?;
            return Ok(Expr::Not(Box::new(inner)));
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<Expr, FilterError> {
        let tok = self.next().ok_or_else(|| FilterError {
            offset: self.tokens.last().map_or(0, |t| t.offset),
            message: "expected expression".into(),
        })?;
        match tok.kind {
            TokenKind::LParen => {
                let inner = self.parse_or()?;
                match self.next() {
                    Some(t) if t.kind == TokenKind::RParen => Ok(inner),
                    Some(t) => Err(FilterError {
                        offset: t.offset,
                        message: "expected closing `)`".into(),
                    }),
                    None => Err(FilterError {
                        offset: tok.offset,
                        message: "unclosed `(`".into(),
                    }),
                }
            }
            TokenKind::Ident(ident) => self.parse_ident_expr(ident, tok.offset),
            other => Err(FilterError {
                offset: tok.offset,
                message: format!("expected field or function name, found `{other:?}`"),
            }),
        }
    }

    fn parse_ident_expr(&mut self, ident: String, offset: usize) -> Result<Expr, FilterError> {
        match self.peek().map(|t| &t.kind) {
            Some(TokenKind::LParen) => {
                self.next();
                let mut args = Vec::new();
                if !matches!(self.peek().map(|t| &t.kind), Some(TokenKind::RParen)) {
                    loop {
                        args.push(self.parse_value()?);
                        match self.peek().map(|t| &t.kind) {
                            Some(TokenKind::Comma) => {
                                self.next();
                            }
                            Some(TokenKind::RParen) => break,
                            Some(other) => {
                                let off = self.peek().map_or(offset, |t| t.offset);
                                return Err(FilterError {
                                    offset: off,
                                    message: format!(
                                        "expected `,` or `)` in call `{ident}`, found `{other:?}`"
                                    ),
                                });
                            }
                            None => {
                                return Err(FilterError {
                                    offset,
                                    message: format!("unclosed function call `{ident}(`"),
                                });
                            }
                        }
                    }
                }
                self.next(); // consume `)`
                Ok(Expr::Call {
                    name: ident,
                    args,
                    offset,
                })
            }
            Some(TokenKind::Op(op)) => {
                let op = *op;
                self.next();
                let value = self.parse_value()?;
                Ok(Expr::Compare {
                    field: ident,
                    op,
                    value,
                    offset,
                })
            }
            _ => Ok(Expr::Flag {
                field: ident,
                offset,
            }),
        }
    }

    fn parse_value(&mut self) -> Result<Value, FilterError> {
        let tok = self.next().ok_or_else(|| FilterError {
            offset: self.tokens.last().map_or(0, |t| t.offset),
            message: "expected value".into(),
        })?;
        match tok.kind {
            TokenKind::Str(s) => Ok(Value::Str(s)),
            TokenKind::Ident(s) => match s.as_str() {
                "true" => Ok(Value::Bool(true)),
                "false" => Ok(Value::Bool(false)),
                _ => Ok(Value::Ident(s)),
            },
            other => Err(FilterError {
                offset: tok.offset,
                message: format!("expected literal value, found `{other:?}`"),
            }),
        }
    }
}

/// Compare two strings using `op` (lexicographical / RFC-3339 timestamp comparison).
pub fn compare_str(lhs: &str, op: CompOp, rhs: &str) -> bool {
    match op {
        CompOp::Eq => lhs == rhs,
        CompOp::Ne => lhs != rhs,
        CompOp::Lt => lhs < rhs,
        CompOp::Le => lhs <= rhs,
        CompOp::Gt => lhs > rhs,
        CompOp::Ge => lhs >= rhs,
    }
}

/// Validate and compile a `regex(field, pattern)` call.
pub fn compile_regex(args: &[Value], offset: usize) -> Result<(&str, Regex), FilterError> {
    let [field, pattern] = args else {
        return Err(FilterError {
            offset,
            message: "`regex` requires exactly 2 arguments (field, pattern)".into(),
        });
    };
    let re = Regex::new(pattern.as_str()).map_err(|e| FilterError {
        offset,
        message: format!("invalid regex pattern: {e}"),
    })?;
    Ok((field.as_str(), re))
}
