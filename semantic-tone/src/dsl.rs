//! Pure-Rust Tone + Combination Operators DSL, 13 Semantic Tone channels, and Rune MixOperator bridge.

use std::collections::{HashMap, HashSet};
use std::fmt;

/// Maximum allowed recursive nesting depth for DSL expressions (`AND`/`OR`/`NOT`/`WEIGHT`).
pub const MAX_DSL_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DslError(pub String);

impl fmt::Display for DslError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DSL error: {}", self.0)
    }
}

impl std::error::Error for DslError {}

/// Read-only view of track features for zero-clone Semantic Tone DSL evaluation.
pub trait TrackContextRef {
    fn get_tone(&self, axis: &str) -> f64;
    fn get_tag(&self, term: &str, kind: Option<&str>) -> f64;
    fn get_channel_score(&self, key: &str) -> Option<f64>;
    fn embedding(&self) -> Option<&[f32]>;
    fn prototype(&self, target: &str) -> Option<&[f32]>;
}

fn lookup_tag(tags: &HashMap<String, f64>, term: &str, kind: Option<&str>) -> f64 {
    let slug = crate::vocab::normalize_tag_slug(term);
    if let Some(k) = kind {
        let qualified = format!("{}:{slug}", k.trim().to_lowercase());
        return tags.get(&qualified).copied().unwrap_or(0.0).clamp(0.0, 1.0);
    }
    let mut best = tags.get(&slug).copied().unwrap_or(0.0);
    for prefix in ["mood", "genre", "instrument"] {
        let qualified = format!("{prefix}:{slug}");
        if let Some(&v) = tags.get(&qualified) {
            best = best.max(v);
        }
    }
    best.clamp(0.0, 1.0)
}

/// Track evaluation context for Semantic Tone DSL expressions.
#[derive(Debug, Clone, Default)]
pub struct TrackContext {
    pub tones: HashMap<String, f64>,
    pub tags: HashMap<String, f64>,
    pub channel_scores: HashMap<String, f64>,
    pub embedding: Option<Vec<f32>>,
    pub prototypes: HashMap<String, Vec<f32>>,
}

impl TrackContext {
    pub fn get_tone(&self, axis: &str) -> f64 {
        self.tones.get(&axis.to_lowercase()).copied().unwrap_or(0.0)
    }

    pub fn get_tag(&self, term: &str, kind: Option<&str>) -> f64 {
        lookup_tag(&self.tags, term, kind)
    }
}

impl TrackContextRef for TrackContext {
    fn get_tone(&self, axis: &str) -> f64 {
        TrackContext::get_tone(self, axis)
    }

    fn get_tag(&self, term: &str, kind: Option<&str>) -> f64 {
        TrackContext::get_tag(self, term, kind)
    }

    fn get_channel_score(&self, key: &str) -> Option<f64> {
        self.channel_scores.get(key).copied()
    }

    fn embedding(&self) -> Option<&[f32]> {
        self.embedding.as_deref()
    }

    fn prototype(&self, target: &str) -> Option<&[f32]> {
        self.prototypes.get(target).map(Vec::as_slice)
    }
}

/// Zero-clone borrowed evaluation context for Semantic Tone DSL expressions.
#[derive(Debug, Clone, Copy)]
pub struct BorrowedTrackContext<'a> {
    pub tones: &'a HashMap<String, f64>,
    pub bpm: f64,
    pub bpm_confidence: f64,
    pub feel_hz: f64,
    pub tags: &'a HashMap<String, f64>,
    pub channel_scores: &'a HashMap<String, f64>,
    pub embedding: Option<&'a [f32]>,
    pub prototypes: Option<&'a HashMap<String, Vec<f32>>>,
}

impl TrackContextRef for BorrowedTrackContext<'_> {
    fn get_tone(&self, axis: &str) -> f64 {
        let lower = axis.to_lowercase();
        match lower.as_str() {
            "bpm" => self.bpm,
            "bpm_confidence" => self.bpm_confidence,
            "feel_hz" => self.feel_hz,
            _ => self.tones.get(&lower).copied().unwrap_or(0.0),
        }
    }

    fn get_tag(&self, term: &str, kind: Option<&str>) -> f64 {
        lookup_tag(self.tags, term, kind)
    }

    fn get_channel_score(&self, key: &str) -> Option<f64> {
        self.channel_scores.get(key).copied()
    }

    fn embedding(&self) -> Option<&[f32]> {
        self.embedding
    }

    fn prototype(&self, target: &str) -> Option<&[f32]> {
        self.prototypes
            .and_then(|map| map.get(target).map(Vec::as_slice))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ChannelRef {
    Slug(String),
}

impl ChannelRef {
    pub fn to_key(&self) -> String {
        match self {
            Self::Slug(s) => s.to_lowercase(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    And(Vec<Expr>),
    Or(Vec<Expr>),
    Not(Box<Expr>),
    Weight(Vec<(f64, Expr)>),
    Channel(ChannelRef),
    Range {
        axis: String,
        lo: f64,
        hi: f64,
        softness: Option<f64>,
    },
    Gauss {
        axis: String,
        center: f64,
        sigma: f64,
    },
    Tag {
        term: String,
        kind: Option<String>,
    },
    Sim {
        target: String,
        metric: String,
    },
}

impl Expr {
    /// Returns `true` if this DSL expression references the track embedding (`SIM(...)`).
    ///
    /// Built-in channels in [`SEMANTIC_TONE_CHANNELS`] only reference scalar tones, tags,
    /// and boolean/weight combinators, so `Channel(_)` returns `false`.
    pub fn uses_embedding(&self) -> bool {
        match self {
            Self::And(args) | Self::Or(args) => args.iter().any(Self::uses_embedding),
            Self::Not(arg) => arg.uses_embedding(),
            Self::Weight(terms) => terms.iter().any(|(_, e)| e.uses_embedding()),
            Self::Channel(_) | Self::Range { .. } | Self::Gauss { .. } | Self::Tag { .. } => false,
            Self::Sim { .. } => true,
        }
    }

    /// Canonical DSL string representation.
    pub fn to_dsl(&self) -> String {
        match self {
            Self::And(args) => format!(
                "AND({})",
                args.iter().map(Self::to_dsl).collect::<Vec<_>>().join(", ")
            ),
            Self::Or(args) => format!(
                "OR({})",
                args.iter().map(Self::to_dsl).collect::<Vec<_>>().join(", ")
            ),
            Self::Not(arg) => format!("NOT({})", arg.to_dsl()),
            Self::Weight(terms) => {
                let parts: Vec<String> = terms
                    .iter()
                    .map(|(w, e)| format!("{w}: {}", e.to_dsl()))
                    .collect();
                format!("WEIGHT({})", parts.join(", "))
            }
            Self::Channel(ChannelRef::Slug(s)) => format!("CHANNEL(\"{s}\")"),
            Self::Range {
                axis,
                lo,
                hi,
                softness,
            } => match softness {
                Some(s) => format!("RANGE({axis}, {lo}, {hi}, {s})"),
                None => format!("RANGE({axis}, {lo}, {hi})"),
            },
            Self::Gauss {
                axis,
                center,
                sigma,
            } => format!("GAUSS({axis}, {center}, {sigma})"),
            Self::Tag { term, kind } => match kind {
                Some(k) => format!("TAG(\"{term}\", \"{k}\")"),
                None => format!("TAG(\"{term}\")"),
            },
            Self::Sim { target, metric } => {
                if metric == "cosine" {
                    format!("SIM(\"{target}\")")
                } else {
                    format!("SIM(\"{target}\", \"{metric}\")")
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Tokenizer & Recursive-Descent Parser
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Ident(String),
    StringLit(String),
    Number(f64),
    LParen,
    RParen,
    Comma,
    Colon,
}

fn tokenize(input: &str) -> Result<Vec<Token>, DslError> {
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < bytes.len() {
        let ch = bytes[i] as char;
        if ch.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        match ch {
            '(' => {
                out.push(Token::LParen);
                i += 1;
            }
            ')' => {
                out.push(Token::RParen);
                i += 1;
            }
            ',' => {
                out.push(Token::Comma);
                i += 1;
            }
            ':' => {
                out.push(Token::Colon);
                i += 1;
            }
            '"' | '\'' => {
                let quote = ch;
                i += 1;
                let mut s = String::new();
                let mut closed = false;
                while i < bytes.len() {
                    let c = bytes[i] as char;
                    if c == '\\' && i + 1 < bytes.len() {
                        s.push(bytes[i + 1] as char);
                        i += 2;
                        continue;
                    }
                    if c == quote {
                        i += 1;
                        closed = true;
                        break;
                    }
                    s.push(c);
                    i += 1;
                }
                if !closed {
                    return Err(DslError("Unterminated string literal".to_owned()));
                }
                out.push(Token::StringLit(s));
            }
            c if c.is_ascii_digit() || c == '+' || c == '-' || c == '.' => {
                let start = i;
                i += 1;
                while i < bytes.len() {
                    let nc = bytes[i] as char;
                    let is_exp_sign = (nc == '+' || nc == '-')
                        && i > start
                        && matches!(bytes[i - 1] as char, 'e' | 'E');
                    if nc.is_ascii_digit() || nc == '.' || nc == 'e' || nc == 'E' || is_exp_sign {
                        i += 1;
                    } else {
                        break;
                    }
                }
                let raw = &input[start..i];
                let num: f64 = raw
                    .parse()
                    .map_err(|_| DslError(format!("Invalid number literal: {raw}")))?;
                out.push(Token::Number(num));
            }
            c if c.is_ascii_alphabetic() || c == '_' => {
                let start = i;
                i += 1;
                while i < bytes.len() {
                    let nc = bytes[i] as char;
                    if nc.is_ascii_alphanumeric() || matches!(nc, '_' | '.' | '-') {
                        i += 1;
                    } else {
                        break;
                    }
                }
                out.push(Token::Ident(input[start..i].to_owned()));
            }
            _ => {
                return Err(DslError(format!("Unexpected character '{ch}' at {i}")));
            }
        }
    }
    Ok(out)
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Result<Token, DslError> {
        if self.pos >= self.tokens.len() {
            return Err(DslError("Unexpected end of DSL expression".to_owned()));
        }
        let tok = self.tokens[self.pos].clone();
        self.pos += 1;
        Ok(tok)
    }

    fn expect(&mut self, expected: Token) -> Result<(), DslError> {
        let tok = self.next()?;
        if tok != expected {
            return Err(DslError(format!("Expected {expected:?}, got {tok:?}")));
        }
        Ok(())
    }

    fn parse_number(&mut self) -> Result<f64, DslError> {
        match self.next()? {
            Token::Number(v) => Ok(v),
            other => Err(DslError(format!("Expected number, got {other:?}"))),
        }
    }

    fn parse_string_or_ident(&mut self) -> Result<String, DslError> {
        match self.next()? {
            Token::StringLit(s) | Token::Ident(s) => Ok(s),
            other => Err(DslError(format!("Expected string or ident, got {other:?}"))),
        }
    }

    fn parse_expr(&mut self, depth: usize) -> Result<Expr, DslError> {
        if depth > MAX_DSL_DEPTH {
            return Err(DslError(format!(
                "DSL nesting depth exceeds limit ({MAX_DSL_DEPTH})"
            )));
        }
        let op = match self.next()? {
            Token::Ident(s) => s.to_uppercase(),
            other => return Err(DslError(format!("Expected operator name, got {other:?}"))),
        };
        self.expect(Token::LParen)?;

        match op.as_str() {
            "AND" => {
                let args = self.parse_expr_list(depth + 1)?;
                if args.is_empty() {
                    return Err(DslError("AND requires at least 1 argument".to_owned()));
                }
                self.expect(Token::RParen)?;
                Ok(Expr::And(args))
            }
            "OR" => {
                let args = self.parse_expr_list(depth + 1)?;
                if args.is_empty() {
                    return Err(DslError("OR requires at least 1 argument".to_owned()));
                }
                self.expect(Token::RParen)?;
                Ok(Expr::Or(args))
            }
            "NOT" => {
                let arg = self.parse_expr(depth + 1)?;
                self.expect(Token::RParen)?;
                Ok(Expr::Not(Box::new(arg)))
            }
            "WEIGHT" => {
                let mut terms = Vec::new();
                loop {
                    let w = self.parse_number()?;
                    self.expect(Token::Colon)?;
                    let e = self.parse_expr(depth + 1)?;
                    terms.push((w, e));
                    if matches!(self.peek(), Some(Token::Comma)) {
                        self.next()?;
                    } else {
                        break;
                    }
                }
                self.expect(Token::RParen)?;
                Ok(Expr::Weight(terms))
            }
            "CHANNEL" => {
                let slug = self.parse_string_or_ident()?;
                let ch = ChannelRef::Slug(slug.trim().to_lowercase());
                self.expect(Token::RParen)?;
                Ok(Expr::Channel(ch))
            }
            "RANGE" => {
                let axis = self.parse_string_or_ident()?;
                self.expect(Token::Comma)?;
                let lo = self.parse_number()?;
                self.expect(Token::Comma)?;
                let hi = self.parse_number()?;
                let softness = if matches!(self.peek(), Some(Token::Comma)) {
                    self.next()?;
                    Some(self.parse_number()?)
                } else {
                    None
                };
                self.expect(Token::RParen)?;
                if hi < lo {
                    return Err(DslError(format!("RANGE hi ({hi}) < lo ({lo})")));
                }
                Ok(Expr::Range {
                    axis,
                    lo,
                    hi,
                    softness,
                })
            }
            "GAUSS" => {
                let axis = self.parse_string_or_ident()?;
                self.expect(Token::Comma)?;
                let center = self.parse_number()?;
                self.expect(Token::Comma)?;
                let sigma = self.parse_number()?;
                self.expect(Token::RParen)?;
                if sigma <= 0.0 {
                    return Err(DslError(format!("GAUSS sigma must be > 0, got {sigma}")));
                }
                Ok(Expr::Gauss {
                    axis,
                    center,
                    sigma,
                })
            }
            "TAG" => {
                let term = self.parse_string_or_ident()?;
                let kind = if matches!(self.peek(), Some(Token::Comma)) {
                    self.next()?;
                    Some(self.parse_string_or_ident()?)
                } else {
                    None
                };
                self.expect(Token::RParen)?;
                Ok(Expr::Tag { term, kind })
            }
            "SIM" => {
                let target = self.parse_string_or_ident()?;
                let metric = if matches!(self.peek(), Some(Token::Comma)) {
                    self.next()?;
                    self.parse_string_or_ident()?.to_lowercase()
                } else {
                    "cosine".to_owned()
                };
                self.expect(Token::RParen)?;
                Ok(Expr::Sim { target, metric })
            }
            _ => Err(DslError(format!("Unknown DSL operator: {op}"))),
        }
    }

    fn parse_expr_list(&mut self, depth: usize) -> Result<Vec<Expr>, DslError> {
        let mut items = Vec::new();
        if matches!(self.peek(), Some(Token::RParen)) {
            return Ok(items);
        }
        loop {
            items.push(self.parse_expr(depth)?);
            if matches!(self.peek(), Some(Token::Comma)) {
                self.next()?;
            } else {
                break;
            }
        }
        Ok(items)
    }
}

pub fn parse_dsl(text: &str) -> Result<Expr, DslError> {
    let tokens = tokenize(text)?;
    if tokens.is_empty() {
        return Err(DslError("Empty DSL expression".to_owned()));
    }
    let mut parser = Parser { tokens, pos: 0 };
    let expr = parser.parse_expr(0)?;
    if parser.pos != parser.tokens.len() {
        return Err(DslError("Unexpected trailing tokens in DSL".to_owned()));
    }
    Ok(expr)
}

// ---------------------------------------------------------------------------
// 13 Declarative Semantic Tone Channels
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelCategory {
    TimeOfDay,
    Mood,
}

#[derive(Debug, Clone, Copy)]
pub struct SemanticToneChannelSpec {
    pub index: usize,
    pub slug: &'static str,
    pub display_name: &'static str,
    pub category: ChannelCategory,
    pub dsl: &'static str,
    pub threshold: f64,
}

pub const SEMANTIC_TONE_CHANNELS: [SemanticToneChannelSpec; 13] = [
    SemanticToneChannelSpec {
        index: 0,
        slug: "morning",
        display_name: "Morning",
        category: ChannelCategory::TimeOfDay,
        dsl: "WEIGHT(0.30: GAUSS(energy, 0.45, 0.25), 0.25: RANGE(valence, 0.50, 1.0, 0.20), 0.20: RANGE(brightness, 0.45, 0.90, 0.20), 0.15: RANGE(bpm, 85, 128, 18), 0.10: NOT(RANGE(intensity, 0.78, 1.0, 0.12)))",
        threshold: 0.52,
    },
    SemanticToneChannelSpec {
        index: 1,
        slug: "daytime",
        display_name: "Daytime",
        category: ChannelCategory::TimeOfDay,
        dsl: "WEIGHT(0.30: RANGE(energy, 0.48, 0.85, 0.18), 0.25: RANGE(valence, 0.45, 0.95, 0.20), 0.25: RANGE(bpm, 95, 140, 20), 0.20: RANGE(danceability, 0.40, 0.90, 0.20))",
        threshold: 0.52,
    },
    SemanticToneChannelSpec {
        index: 2,
        slug: "evening",
        display_name: "Evening",
        category: ChannelCategory::TimeOfDay,
        dsl: "WEIGHT(0.30: GAUSS(energy, 0.42, 0.22), 0.25: RANGE(bpm, 75, 118, 18), 0.25: RANGE(harmonic_complexity, 0.35, 0.90, 0.20), 0.20: NOT(RANGE(intensity, 0.72, 1.0, 0.15)))",
        threshold: 0.52,
    },
    SemanticToneChannelSpec {
        index: 3,
        slug: "night",
        display_name: "Night",
        category: ChannelCategory::TimeOfDay,
        dsl: "WEIGHT(0.30: GAUSS(energy, 0.38, 0.25), 0.25: RANGE(brightness, 0.0, 0.55, 0.20), 0.25: RANGE(valence, 0.10, 0.60, 0.20), 0.20: RANGE(bpm, 68, 125, 20))",
        threshold: 0.52,
    },
    SemanticToneChannelSpec {
        index: 4,
        slug: "midnight",
        display_name: "Midnight",
        category: ChannelCategory::TimeOfDay,
        dsl: "WEIGHT(0.35: RANGE(calmness, 0.62, 1.0, 0.18), 0.25: RANGE(energy, 0.0, 0.35, 0.18), 0.20: RANGE(bpm, 50, 96, 16), 0.20: RANGE(percussiveness, 0.0, 0.38, 0.18))",
        threshold: 0.55,
    },
    SemanticToneChannelSpec {
        index: 5,
        slug: "energetic",
        display_name: "Energetic",
        category: ChannelCategory::Mood,
        dsl: "WEIGHT(0.35: GAUSS(energy, 0.88, 0.22), 0.25: GAUSS(feel, 0.78, 0.24), 0.20: GAUSS(bpm, 145, 28), 0.20: RANGE(percussiveness, 0.50, 1.0, 0.20))",
        threshold: 0.55,
    },
    SemanticToneChannelSpec {
        index: 6,
        slug: "relax",
        display_name: "Relax",
        category: ChannelCategory::Mood,
        dsl: "WEIGHT(0.35: GAUSS(calmness, 0.90, 0.22), 0.25: GAUSS(acousticness, 0.85, 0.25), 0.20: RANGE(energy, 0.0, 0.35, 0.18), 0.20: RANGE(bpm, 50, 100, 18))",
        threshold: 0.55,
    },
    SemanticToneChannelSpec {
        index: 7,
        slug: "upbeat",
        display_name: "Upbeat",
        category: ChannelCategory::Mood,
        dsl: "WEIGHT(0.35: GAUSS(valence, 0.88, 0.20), 0.25: GAUSS(brightness, 0.82, 0.22), 0.20: GAUSS(energy, 0.72, 0.22), 0.20: RANGE(danceability, 0.50, 1.0, 0.20))",
        threshold: 0.55,
    },
    SemanticToneChannelSpec {
        index: 8,
        slug: "mellow",
        display_name: "Mellow",
        category: ChannelCategory::Mood,
        dsl: "WEIGHT(0.30: GAUSS(energy, 0.35, 0.20), 0.25: GAUSS(calmness, 0.72, 0.22), 0.25: NOT(RANGE(intensity, 0.58, 1.0, 0.15)), 0.20: GAUSS(brightness, 0.40, 0.22))",
        threshold: 0.54,
    },
    SemanticToneChannelSpec {
        index: 9,
        slug: "lounge",
        display_name: "Lounge",
        category: ChannelCategory::Mood,
        dsl: "WEIGHT(0.30: GAUSS(danceability, 0.58, 0.22), 0.25: GAUSS(energy, 0.42, 0.20), 0.25: GAUSS(bpm, 105, 18), 0.20: NOT(RANGE(intensity, 0.65, 1.0, 0.15)))",
        threshold: 0.54,
    },
    SemanticToneChannelSpec {
        index: 10,
        slug: "emotional",
        display_name: "Emotional",
        category: ChannelCategory::Mood,
        dsl: "WEIGHT(0.30: GAUSS(vocal_presence, 0.80, 0.22), 0.25: GAUSS(dynamic_range, 0.70, 0.25), 0.25: GAUSS(acousticness, 0.78, 0.25), 0.20: GAUSS(valence, 0.30, 0.24))",
        threshold: 0.52,
    },
    SemanticToneChannelSpec {
        index: 11,
        slug: "dance",
        display_name: "Dance",
        category: ChannelCategory::Mood,
        dsl: "WEIGHT(0.35: GAUSS(danceability, 0.92, 0.20), 0.25: GAUSS(bpm_confidence, 0.92, 0.22), 0.20: GAUSS(bpm, 124, 16), 0.20: GAUSS(percussiveness, 0.82, 0.22))",
        threshold: 0.55,
    },
    SemanticToneChannelSpec {
        index: 12,
        slug: "extreme",
        display_name: "Extreme",
        category: ChannelCategory::Mood,
        dsl: "WEIGHT(0.40: GAUSS(intensity, 0.95, 0.18), 0.25: GAUSS(energy, 0.95, 0.18), 0.20: GAUSS(feel, 0.92, 0.18), 0.15: GAUSS(bpm, 180, 26))",
        threshold: 0.58,
    },
];

pub fn find_channel(ch_ref: &ChannelRef) -> Option<&'static SemanticToneChannelSpec> {
    match ch_ref {
        ChannelRef::Slug(slug) => {
            let key = slug.trim().to_lowercase();
            SEMANTIC_TONE_CHANNELS.iter().find(|c| c.slug == key)
        }
    }
}

// ---------------------------------------------------------------------------
// Evaluator
// ---------------------------------------------------------------------------

pub fn evaluate_dsl<C: TrackContextRef + ?Sized>(expr: &Expr, ctx: &C) -> Result<f64, DslError> {
    let mut visiting = HashSet::new();
    eval_inner(expr, ctx, &mut visiting)
}

fn eval_inner<C: TrackContextRef + ?Sized>(
    expr: &Expr,
    ctx: &C,
    visiting: &mut HashSet<String>,
) -> Result<f64, DslError> {
    let val = match expr {
        Expr::And(args) => {
            let mut acc = 1.0f64;
            for a in args {
                acc *= eval_inner(a, ctx, visiting)?;
            }
            acc
        }
        Expr::Or(args) => {
            let mut comp = 1.0f64;
            for a in args {
                let v = eval_inner(a, ctx, visiting)?;
                comp *= 1.0 - v;
            }
            1.0 - comp
        }
        Expr::Not(arg) => 1.0 - eval_inner(arg, ctx, visiting)?,
        Expr::Weight(terms) => {
            let w_sum: f64 = terms.iter().map(|(w, _)| w.abs()).sum();
            if w_sum <= 1e-12 {
                0.0
            } else {
                let mut acc = 0.0f64;
                for (w, e) in terms {
                    acc += w * eval_inner(e, ctx, visiting)?;
                }
                acc / w_sum
            }
        }
        Expr::Channel(ch_ref) => {
            let key = ch_ref.to_key();
            if let Some(v) = ctx.get_channel_score(&key) {
                v
            } else if let Some(spec) = find_channel(ch_ref) {
                let canonical = spec.slug.to_owned();
                if !visiting.insert(canonical.clone()) {
                    return Err(DslError(format!("Cyclic CHANNEL reference: {canonical}")));
                }
                let parsed = parse_dsl(spec.dsl)?;
                let res = eval_inner(&parsed, ctx, visiting);
                visiting.remove(&canonical);
                res?
            } else {
                0.0
            }
        }
        Expr::Range {
            axis,
            lo,
            hi,
            softness,
        } => {
            let v = ctx.get_tone(axis);
            if v >= *lo && v <= *hi {
                1.0
            } else {
                let soft = softness.unwrap_or_else(|| {
                    let span = hi - lo;
                    if span > 1.0 { 0.15 * span } else { 0.10 }
                });
                if soft <= 0.0 {
                    0.0
                } else {
                    let dist = if v < *lo { lo - v } else { v - hi };
                    (-0.5 * (dist / soft).powi(2)).exp()
                }
            }
        }
        Expr::Gauss {
            axis,
            center,
            sigma,
        } => {
            let v = ctx.get_tone(axis);
            (-0.5 * ((v - center) / sigma).powi(2)).exp()
        }
        Expr::Tag { term, kind } => ctx.get_tag(term, kind.as_deref()),
        Expr::Sim { target, metric } => eval_sim(ctx, target, metric)?,
    };
    Ok(val.clamp(0.0, 1.0))
}

fn eval_sim<C: TrackContextRef + ?Sized>(
    ctx: &C,
    target: &str,
    metric: &str,
) -> Result<f64, DslError> {
    let b = ctx
        .prototype(target)
        .ok_or_else(|| DslError(format!("Missing SIM prototype: {target}")))?;
    let Some(a) = ctx.embedding() else {
        return Ok(0.0);
    };
    if a.len() != b.len() || a.is_empty() {
        return Ok(0.0);
    }
    match metric {
        "cosine" => {
            let mut dot = 0.0f64;
            let mut na = 0.0f64;
            let mut nb = 0.0f64;
            for (&x, &y) in a.iter().zip(b.iter()) {
                let xf = x as f64;
                let yf = y as f64;
                dot += xf * yf;
                na += xf * xf;
                nb += yf * yf;
            }
            let denom = na.sqrt() * nb.sqrt();
            if denom <= 1e-12 {
                Ok(0.0)
            } else {
                Ok((0.5 * ((dot / denom) + 1.0)).clamp(0.0, 1.0))
            }
        }
        "l2" => {
            let sq: f64 = a
                .iter()
                .zip(b.iter())
                .map(|(&x, &y)| {
                    let d = (x as f64) - (y as f64);
                    d * d
                })
                .sum();
            Ok((-0.5 * sq).exp())
        }
        _ => Err(DslError(format!("Unsupported SIM metric: {metric}"))),
    }
}

/// Score all 13 Semantic Tone channels for `ctx`, keyed by canonical channel slug.
pub fn score_all_channels<C: TrackContextRef + ?Sized>(
    ctx: &C,
) -> Result<HashMap<&'static str, f64>, DslError> {
    let mut scores = HashMap::with_capacity(SEMANTIC_TONE_CHANNELS.len());
    for ch in &SEMANTIC_TONE_CHANNELS {
        let expr = parse_dsl(ch.dsl)?;
        scores.insert(ch.slug, evaluate_dsl(&expr, ctx)?);
    }
    Ok(scores)
}

// ---------------------------------------------------------------------------
// Rune MixOperator Serializer / Deserializer
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuneMixClause {
    pub operator: String,
    pub parameter: String,
}

impl RuneMixClause {
    pub fn serialize(&self) -> Result<String, DslError> {
        let p = self.parameter.trim();
        if p.is_empty() {
            return Err(DslError(format!("Empty parameter for {}", self.operator)));
        }
        Ok(format!("{}({p})", self.operator))
    }
}

pub fn serialize_mix_clauses(clauses: &[RuneMixClause]) -> Result<String, DslError> {
    let mut parts = Vec::with_capacity(clauses.len());
    for c in clauses {
        parts.push(c.serialize()?);
    }
    Ok(parts.join("\n"))
}

pub fn deserialize_mix_clauses(text: &str) -> Result<Vec<RuneMixClause>, DslError> {
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i] as char).is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let op_start = i;
        while i < bytes.len() && bytes[i] != b'(' {
            i += 1;
        }
        if i >= bytes.len() {
            return Err(DslError("Missing '(' in Rune mix clause".to_owned()));
        }
        let op = text[op_start..i].trim().to_owned();
        if !op.contains("::") {
            return Err(DslError(format!("Invalid Rune MixOperator syntax: {op}")));
        }
        i += 1; // skip '('
        let mut depth = 1usize;
        let mut in_quote: Option<char> = None;
        let param_start = i;
        while i < bytes.len() && depth > 0 {
            let c = bytes[i] as char;
            if let Some(q) = in_quote {
                if c == '\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if c == q {
                    in_quote = None;
                }
            } else {
                match c {
                    '"' | '\'' => in_quote = Some(c),
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
            }
            i += 1;
        }
        if depth != 0 {
            return Err(DslError(format!("Unbalanced parentheses in {op}")));
        }
        let param = text[param_start..i].trim().to_owned();
        i += 1; // skip ')'
        out.push(RuneMixClause {
            operator: op,
            parameter: param,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dsl_demorgan_and_mix_roundtrip() {
        let mut ctx = TrackContext::default();
        ctx.tones.insert("energy".to_owned(), 0.8);
        ctx.tones.insert("bpm".to_owned(), 124.0);
        ctx.tags.insert("mood:happy".to_owned(), 0.9);
        ctx.tags.insert("electronic".to_owned(), 0.85);

        let lhs = evaluate_dsl(
            &parse_dsl("NOT(OR(TAG(\"happy\", \"mood\"), TAG(\"electronic\")))").unwrap(),
            &ctx,
        )
        .unwrap();
        let rhs = evaluate_dsl(
            &parse_dsl("AND(NOT(TAG(\"happy\", \"mood\")), NOT(TAG(\"electronic\")))").unwrap(),
            &ctx,
        )
        .unwrap();
        assert!((lhs - rhs).abs() < 1e-12);

        let clauses = vec![
            RuneMixClause {
                operator: "pipe::station".to_owned(),
                parameter: "energetic".to_owned(),
            },
            RuneMixClause {
                operator: "filter::tag.mood.not".to_owned(),
                parameter: "ambient".to_owned(),
            },
            RuneMixClause {
                operator: "filter::tone.bpm.min".to_owned(),
                parameter: "110".to_owned(),
            },
        ];
        let text = serialize_mix_clauses(&clauses).unwrap();
        let parsed = deserialize_mix_clauses(&text).unwrap();
        assert_eq!(parsed, clauses);
    }

    #[test]
    fn dsl_parser_bounds_nesting_depth() {
        let deep = format!(
            "{}CHANNEL(\"night\"){}",
            "NOT(".repeat(MAX_DSL_DEPTH + 2),
            ")".repeat(MAX_DSL_DEPTH + 2)
        );
        assert!(parse_dsl(&deep).is_err());
    }

    #[test]
    fn unqualified_tag_resolves_qualified_keys_and_missing_sim_errors() {
        let mut ctx = TrackContext::default();
        ctx.tags.insert("genre:ambient".to_owned(), 0.72);
        ctx.tags.insert("mood:ambient".to_owned(), 0.45);
        assert!((ctx.get_tag("ambient", None) - 0.72).abs() < 1e-12);
        assert!((ctx.get_tag("ambient", Some("mood")) - 0.45).abs() < 1e-12);
        assert!((ctx.get_tag("ambient", Some("instrument")) - 0.0).abs() < 1e-12);

        let sim_expr = parse_dsl("SIM(\"nonexistent_proto\")").unwrap();
        assert!(evaluate_dsl(&sim_expr, &ctx).is_err());
    }

    #[test]
    fn borrowed_track_context_is_bit_identical_to_owned_track_context() {
        let mut base_tones = HashMap::new();
        base_tones.insert("energy".to_owned(), 0.73);
        base_tones.insert("valence".to_owned(), 0.61);
        base_tones.insert("brightness".to_owned(), 0.54);
        base_tones.insert("danceability".to_owned(), 0.82);
        base_tones.insert("calmness".to_owned(), 0.27);
        base_tones.insert("intensity".to_owned(), 0.68);
        base_tones.insert("acousticness".to_owned(), 0.31);
        base_tones.insert("percussiveness".to_owned(), 0.77);
        base_tones.insert("harmonic_complexity".to_owned(), 0.48);
        base_tones.insert("vocal_presence".to_owned(), 0.65);
        base_tones.insert("dynamic_range".to_owned(), 0.59);
        base_tones.insert("feel".to_owned(), 0.71);
        // Ensure scalar fields override any stale map entry identically.
        base_tones.insert("bpm".to_owned(), 99.0);

        let mut tags = HashMap::new();
        tags.insert("mood:energetic".to_owned(), 0.88);
        tags.insert("genre:electronic".to_owned(), 0.91);
        tags.insert("instrument:synth".to_owned(), 0.64);

        let mut channel_scores = HashMap::new();
        channel_scores.insert("dance".to_owned(), 0.83);

        let embedding = vec![0.5_f32, -0.25, 0.75, 0.125];
        let mut prototypes = HashMap::new();
        prototypes.insert("warm".to_owned(), vec![0.4_f32, 0.1, 0.8, 0.2]);

        let mut owned_tones = base_tones.clone();
        owned_tones.insert("bpm".to_owned(), 126.5);
        owned_tones.insert("bpm_confidence".to_owned(), 0.92);
        owned_tones.insert("feel_hz".to_owned(), 2.1);

        let owned = TrackContext {
            tones: owned_tones,
            tags: tags.clone(),
            channel_scores: channel_scores.clone(),
            embedding: Some(embedding.clone()),
            prototypes: prototypes.clone(),
        };
        let borrowed = BorrowedTrackContext {
            tones: &base_tones,
            bpm: 126.5,
            bpm_confidence: 0.92,
            feel_hz: 2.1,
            tags: &tags,
            channel_scores: &channel_scores,
            embedding: Some(&embedding),
            prototypes: Some(&prototypes),
        };

        let owned_channels = score_all_channels(&owned).unwrap();
        let borrowed_channels = score_all_channels(&borrowed).unwrap();
        for ch in &SEMANTIC_TONE_CHANNELS {
            assert_eq!(
                owned_channels[ch.slug].to_bits(),
                borrowed_channels[ch.slug].to_bits(),
                "channel {} diverged",
                ch.slug
            );
        }

        for expr_str in [
            "AND(CHANNEL(\"dance\"), OR(TAG(\"energetic\", \"mood\"), TAG(\"electronic\")), NOT(RANGE(bpm, 60, 100, 10)))",
            "WEIGHT(0.4: SIM(\"warm\", \"cosine\"), 0.3: SIM(\"warm\", \"l2\"), 0.3: GAUSS(feel_hz, 2.0, 0.5))",
            "CHANNEL(\"morning\")",
        ] {
            let expr = parse_dsl(expr_str).unwrap();
            let a = evaluate_dsl(&expr, &owned).unwrap();
            let b = evaluate_dsl(&expr, &borrowed).unwrap();
            assert_eq!(a.to_bits(), b.to_bits(), "expr {expr_str} diverged");
        }
    }

    #[test]
    fn track_context_normalizes_tag_slugs() {
        let mut tags = HashMap::new();
        tags.insert("mood:film".to_owned(), 0.82);
        tags.insert("genre:hip_hop".to_owned(), 0.68);
        tags.insert("genre:drum_and_bass".to_owned(), 0.74);

        let ctx = TrackContext {
            tags,
            ..Default::default()
        };
        assert!((ctx.get_tag("hip-hop", Some("genre")) - 0.68).abs() < 1e-12);
        assert!((ctx.get_tag("  Hip  Hop ", Some("genre")) - 0.68).abs() < 1e-12);
        assert!((ctx.get_tag("drum and bass", Some("genre")) - 0.74).abs() < 1e-12);
        assert!((ctx.get_tag("Drum--and   Bass", None) - 0.74).abs() < 1e-12);
        assert!((ctx.get_tag("FILM", Some("mood")) - 0.82).abs() < 1e-12);
    }

    #[test]
    fn uses_embedding_detects_sim_recursively_across_ast() {
        for scalar in [
            "RANGE(bpm, 90, 130, 10)",
            "GAUSS(energy, 0.7, 0.2)",
            "TAG(\"happy\", \"mood\")",
            "TAG(\"electronic\")",
            "CHANNEL(\"morning\")",
            "AND(RANGE(valence, 0.5, 1.0), NOT(TAG(\"ambient\", \"genre\")))",
            "OR(CHANNEL(\"dance\"), WEIGHT(0.6: GAUSS(bpm, 120, 15), 0.4: TAG(\"pop\")))",
        ] {
            let expr = parse_dsl(scalar).unwrap();
            assert!(!expr.uses_embedding(), "expected false for {scalar}");
        }

        for emb in [
            "SIM(\"warm\")",
            "SIM(\"warm\", \"l2\")",
            "NOT(SIM(\"warm\"))",
            "AND(RANGE(bpm, 90, 130), SIM(\"warm\"))",
            "OR(TAG(\"ambient\"), WEIGHT(0.2: SIM(\"dark\", \"cosine\"), 0.8: GAUSS(energy, 0.3, 0.2)))",
        ] {
            let expr = parse_dsl(emb).unwrap();
            assert!(expr.uses_embedding(), "expected true for {emb}");
        }

        // Confirm none of the static built-in channels depend on embeddings.
        for spec in &SEMANTIC_TONE_CHANNELS {
            let parsed = parse_dsl(spec.dsl).unwrap();
            assert!(
                !parsed.uses_embedding(),
                "built-in channel {} unexpectedly uses embedding",
                spec.slug
            );
        }
    }
}
