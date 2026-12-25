use crate::{CompileError as Error, ErrorKind, Profile, Source, Warning};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::ops::Range;

pub(crate) const TEMPLATE: u32 = 1;
pub(crate) const I: u32 = 2;
pub(crate) const L: u32 = 4;
pub(crate) const U: u32 = 32;
const X: u32 = 64;
const A: u32 = 256;
const MODES: u32 = A | L | U;
const DEPTH: usize = 96;
type Result<T> = std::result::Result<T, Error>;
fn syntax(at: usize, msg: impl Into<String>) -> Error {
    Error::syntax(at, msg)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Item {
    Literal(u32),
    Range(u32, u32),
    Category(char),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Atom {
    Literal(u32),
    Set(bool, Vec<Item>),
    Category(char),
    Dot,
    Anchor(char),
    Ref(u32),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Greedy,
    Lazy,
    Possessive,
}
#[derive(Debug)]
pub(crate) enum Kind {
    Atom(Atom),
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    Group(Option<u32>, Box<Node>),
    Atomic(Box<Node>),
    Assert {
        negative: bool,
        behind: bool,
        width: u32,
        body: Box<Node>,
    },
    Conditional(u32, Box<Node>, Box<Node>),
    Repeat {
        min: u32,
        max: Option<u32>,
        mode: Mode,
        body: Box<Node>,
    },
}
#[derive(Debug)]
pub(crate) struct Node {
    pub kind: Kind,
    pub span: Range<usize>,
    pub flags: u32,
}
#[derive(Debug)]
pub(crate) struct Tree {
    pub profile: Profile,
    pub bytes: bool,
    pub root: Node,
    pub groups: u32,
    pub names: BTreeMap<String, u32>,
    pub flags: u32,
}
struct Parser<'a> {
    profile: Profile,
    bytes: bool,
    src: Cow<'a, [u32]>,
    pos: usize,
    flags: u32,
    names: BTreeMap<String, u32>,
    closed: Vec<bool>,
    conditions: Vec<(u32, usize)>,
    behind: Option<u32>,
    warnings: &'a mut Vec<Warning>,
    global: bool,
    depth: usize,
    digit_limit: usize,
}

pub(crate) fn parse(
    profile: Profile,
    source: Source<'_>,
    flags: u32,
    digit_limit: usize,
    warnings: &mut Vec<Warning>,
) -> Result<Tree> {
    let (src, bytes) = match source {
        Source::Text(s) if s.iter().any(|&c| c > 0x10ffff) => {
            return Err(Error::new(
                ErrorKind::InvalidCodePoint,
                "invalid code point",
            ))
        }
        Source::Text(s) => (Cow::Borrowed(s), false),
        Source::Bytes(s) => (Cow::Owned(s.iter().copied().map(u32::from).collect()), true),
    };
    let mut p = Parser {
        profile,
        bytes,
        src,
        pos: 0,
        flags,
        names: BTreeMap::new(),
        closed: vec![false],
        conditions: vec![],
        behind: None,
        warnings,
        global: true,
        depth: 0,
        digit_limit,
    };
    let root = p.expr()?;
    // CPython resolves global flags before trailing tokens and deferred references.
    let flags = p.flags;
    let conflict = if bytes && flags & U != 0 {
        Some("cannot use UNICODE flag with a bytes pattern")
    } else if !bytes && flags & L != 0 {
        Some("cannot use LOCALE flag with a str pattern")
    } else if flags & A != 0 && flags & U != 0 {
        Some("ASCII and UNICODE flags are incompatible")
    } else if flags & A != 0 && flags & L != 0 {
        Some("ASCII and LOCALE flags are incompatible")
    } else {
        None
    };
    if let Some(msg) = conflict {
        return Err(Error::new(ErrorKind::Flags, msg));
    }
    if p.peek().is_some() {
        return Err(syntax(p.pos, "unbalanced parenthesis"));
    }
    for (n, at) in p.conditions {
        if n as usize >= p.closed.len() {
            return Err(syntax(at, format!("invalid group reference {n}")));
        }
    }
    Ok(Tree {
        profile,
        bytes,
        root,
        groups: p.closed.len() as u32 - 1,
        names: p.names,
        flags: effective(flags, bytes),
    })
}
fn effective(flags: u32, bytes: bool) -> u32 {
    if !bytes && flags & MODES == 0 {
        flags | U
    } else {
        flags
    }
}

impl Parser<'_> {
    // Syntax is ASCII. Keep literal values in the original buffer, including surrogates.
    fn peek(&self) -> Option<char> {
        self.src
            .get(self.pos)
            .map(|&v| char::from_u32(v).unwrap_or(char::REPLACEMENT_CHARACTER))
    }
    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }
    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn string(&self, start: usize, end: usize) -> String {
        self.src[start..end]
            .iter()
            .map(|&c| char::from_u32(c).unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect()
    }
    // Unquoted diagnostics embed the token as written. Bytes use ASCII
    // backslash escapes, while text may include non-scalar Python code points.
    fn token_error(&self, start: usize, prefix: &str, token: &[u32]) -> Error {
        let mut message = prefix.to_owned();
        let mut surrogate = false;
        for &unit in token {
            match char::from_u32(unit) {
                Some(c) if self.bytes && !c.is_ascii() => write!(message, "\\x{unit:02x}").unwrap(),
                Some(c) => message.push(c),
                None => {
                    surrogate = true;
                    write!(message, "\\u{unit:04x}").unwrap();
                }
            }
        }
        let mut error = syntax(start, message);
        if surrogate {
            error.message_codepoints = Some(
                prefix
                    .chars()
                    .map(u32::from)
                    .chain(token.iter().copied())
                    .collect(),
            );
        }
        error
    }

    fn unknown_extension(&mut self, at: usize) -> Error {
        // The extension's final token may be an escape, e.g. (?P\d).
        if self.src[self.pos - 1] == u32::from('\\') && self.next().is_none() {
            return syntax(self.pos - 1, "bad escape (end of pattern)");
        }
        if let Err(error) = self.check_lookahead() {
            return error;
        }
        self.token_error(at + 1, "unknown extension ", &self.src[at + 1..self.pos])
    }

    fn node(&self, start: usize, kind: Kind) -> Node {
        Node {
            kind,
            span: start..self.pos,
            flags: effective(self.flags, self.bytes),
        }
    }
    fn expr(&mut self) -> Result<Node> {
        let start = self.pos;
        let first = self.seq()?;
        if self.peek() != Some('|') {
            return Ok(first);
        }
        self.global = false;
        let mut alts = vec![first];
        while self.eat('|') {
            alts.push(self.seq()?);
        }
        Ok(self.node(start, Kind::Alt(alts)))
    }
    fn seq(&mut self) -> Result<Node> {
        let start = self.pos;
        let mut nodes: Vec<Node> = Vec::new();
        while let Some(c) = self.peek() {
            if matches!(c, ')' | '|') {
                break;
            }
            let at = self.pos;
            self.pos += 1;
            if c != '\\' {
                self.check_lookahead()?;
            }
            if self.flags & X != 0 {
                if " \t\n\r\x0b\x0c".contains(c) {
                    continue;
                }
                if c == '#' {
                    self.comment('\n')?;
                    continue;
                }
            }
            if let Some((min, max)) = self.quantifier(c, at)? {
                let Some(body) = nodes.pop() else {
                    return Err(syntax(at, "nothing to repeat"));
                };
                match body.kind {
                    Kind::Atom(Atom::Anchor(_)) => return Err(syntax(at, "nothing to repeat")),
                    Kind::Repeat { .. } => return Err(syntax(at, "multiple repeat")),
                    _ => {}
                }
                let mode = if self.eat('?') {
                    Mode::Lazy
                } else if self.eat('+') {
                    Mode::Possessive
                } else {
                    Mode::Greedy
                };
                nodes.push(self.node(
                    body.span.start,
                    Kind::Repeat {
                        min,
                        max,
                        mode,
                        body: Box::new(body),
                    },
                ));
                continue;
            }
            let kind = match c {
                '(' => match self.group(at)? {
                    Some(k) => k,
                    None => continue,
                },
                '[' => Kind::Atom(self.set(at)?),
                '\\' => Kind::Atom(self.escape(at, false)?),
                '^' | '$' => Kind::Atom(Atom::Anchor(c)),
                '.' => Kind::Atom(Atom::Dot),
                _ => Kind::Atom(Atom::Literal(self.src[at])),
            };
            self.global = false;
            nodes.push(self.node(at, kind));
        }
        if nodes.len() == 1 {
            Ok(nodes.pop().unwrap())
        } else {
            Ok(self.node(start, Kind::Seq(nodes)))
        }
    }
    // CPython reads the next token before reporting errors on the current one.
    fn check_lookahead(&self) -> Result<()> {
        if self.pos + 1 == self.src.len() && self.peek() == Some('\\') {
            return Err(syntax(self.pos, "bad escape (end of pattern)"));
        }
        Ok(())
    }

    fn comment(&mut self, end: char) -> Result<bool> {
        while let Some(c) = self.next() {
            if c == end {
                return Ok(true);
            }
            if c == '\\' && self.next().is_none() {
                return Err(syntax(self.pos - 1, "bad escape (end of pattern)"));
            }
        }
        Ok(false)
    }
    fn check_digits(&self, count: usize) -> Result<()> {
        let limit = self.digit_limit;
        if limit != 0 && count > limit {
            return Err(Error::new(ErrorKind::DigitLimit, format!(
                "Exceeds the limit ({limit} digits) for integer string conversion: value has {count} digits; use sys.set_int_max_str_digits() to increase the limit"
            )));
        }
        Ok(())
    }
    fn digits(&mut self) -> Option<(u32, usize)> {
        let start = self.pos;
        let mut n = 0u32;
        while let Some(d) = self.peek().and_then(|c| c.to_digit(10)) {
            n = n.saturating_mul(10).saturating_add(d);
            self.pos += 1;
        }
        (self.pos != start).then_some((n, self.pos - start))
    }
    fn quantifier(&mut self, c: char, at: usize) -> Result<Option<(u32, Option<u32>)>> {
        let bounds = match c {
            '*' => (0, None),
            '+' => (1, None),
            '?' => (0, Some(1)),
            '{' => {
                let lo = self.digits();
                let comma = self.eat(',');
                let hi = if comma { self.digits() } else { lo };
                if (!comma && lo.is_none()) || !self.eat('}') {
                    self.pos = at + 1;
                    return Ok(None);
                }
                self.check_lookahead()?;
                // Only convert counts once the closing brace confirms a repeat.
                let bound = |(value, count)| {
                    self.check_digits(count)?;
                    if value >= self.profile.repeat_limit() {
                        return Err(Error::new(
                            ErrorKind::Overflow,
                            "the repetition number is too large",
                        ));
                    }
                    Ok(value)
                };
                let min = lo.map(bound).transpose()?.unwrap_or(0);
                let hi = hi.map(bound).transpose()?;
                if hi.is_some_and(|n| n < min) {
                    return Err(syntax(at + 1, "min repeat greater than max repeat"));
                }
                (min, hi)
            }
            _ => return Ok(None),
        };
        Ok(Some(bounds))
    }
    fn name(&mut self, end: char, label: &str) -> Result<String> {
        let start = self.pos;
        while self.peek().is_some_and(|c| c != end) {
            self.check_lookahead()?;
            self.eat('\\');
            self.pos += 1;
        }
        if start == self.pos {
            return Err(syntax(start, format!("missing {label}")));
        }
        let name = self.string(start, self.pos);
        if !self.eat(end) {
            return Err(syntax(start, format!("missing {end}, unterminated name")));
        }
        self.check_lookahead()?;
        Ok(name)
    }
    fn group_name(&mut self, end: char) -> Result<String> {
        let start = self.pos;
        let name = self.name(end, "group name")?;
        self.validate_name(&name, start)?;
        Ok(name)
    }

    fn validate_name(&mut self, name: &str, start: usize) -> Result<()> {
        // The original units distinguish a lone surrogate from U+FFFD.
        let units = &self.src[start..self.pos - 1];
        let surrogate = units.iter().any(|&v| char::from_u32(v).is_none());
        if !surrogate && units.iter().any(|&v| v > 255) {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "Unicode group identifiers require character tables",
            ));
        }
        // U+00B7 is an identifier continuation even though it isn't a letter.
        let valid = !surrogate
            && name.chars().enumerate().all(|(i, c)| {
                c == '_' || c.is_alphabetic() || (i > 0 && (c.is_ascii_digit() || c == '·'))
            });
        let legacy = self.bytes && !name.is_ascii();
        if !valid || legacy {
            let message = format!(
                "bad character in group name {}",
                quote_name(units, self.bytes)
            );
            if !valid || !self.profile.legacy_group_names() {
                return Err(syntax(start, message));
            }
            self.warnings.push(Warning {
                message,
                position: start,
                deprecated: true,
            });
        }
        Ok(())
    }

    fn condition(&mut self) -> Result<u32> {
        let start = self.pos;
        let name = self.name(')', "group name")?;
        let mut digits = name.as_str();
        let legacy = self.profile.legacy_group_names() && !name.bytes().all(|c| c.is_ascii_digit());
        if legacy {
            digits = name.trim().strip_prefix('+').unwrap_or(name.trim());
        }
        if !digits.is_empty()
            && digits
                .split('_')
                .all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit()))
            && (legacy || !digits.contains('_'))
        {
            let digits = digits.replace('_', "");
            if let Err(error) = self.check_digits(digits.len()) {
                if self.profile.legacy_group_names() {
                    return Err(syntax(
                        start,
                        format!(
                            "bad character in group name {}",
                            quote_name(&self.src[start..self.pos - 1], self.bytes)
                        ),
                    ));
                }
                return Err(error);
            }
            let num = digits.parse::<u32>().unwrap_or(u32::MAX);
            if num == 0 {
                return Err(syntax(start, "bad group number"));
            }
            if num >= self.profile.group_limit() {
                return Err(syntax(start, format!("invalid group reference {name}")));
            }
            if legacy {
                self.warnings.push(Warning {
                    message: format!("bad character in group name '{name}'"),
                    position: start,
                    deprecated: true,
                });
            }
            self.conditions.push((num, start));
            Ok(num)
        } else {
            self.validate_name(&name, start)?;
            self.lookup(&name, start)
        }
    }
    fn reference(&self, n: u32, at: usize) -> Result<Atom> {
        match self.closed.get(n as usize) {
            None => return Err(syntax(at + 1, format!("invalid group reference {n}"))),
            Some(false) => return Err(syntax(at, "cannot refer to an open group")),
            _ => {}
        }
        self.check_behind(n)?;
        Ok(Atom::Ref(n))
    }
    fn check_behind(&self, n: u32) -> Result<()> {
        if self.behind.is_some() && self.closed.get(n as usize) != Some(&true) {
            return Err(syntax(self.pos, "cannot refer to an open group"));
        }
        if self.behind.is_some_and(|first| n >= first) {
            return Err(syntax(
                self.pos,
                "cannot refer to group defined in the same lookbehind subpattern",
            ));
        }
        Ok(())
    }
    fn lookup(&self, name: &str, at: usize) -> Result<u32> {
        self.names.get(name).copied().ok_or_else(|| {
            syntax(
                at,
                format!(
                    "unknown group name {}",
                    quote_name(&self.src[at..self.pos - 1], self.bytes)
                ),
            )
        })
    }
    fn group(&mut self, at: usize) -> Result<Option<Kind>> {
        let outer_flags = self.flags;
        let outer_behind = self.behind;
        let mut capture = true;
        let mut atomic = false;
        let mut assertion = None;
        let mut condition = None;
        let mut named = None;
        if self.eat('?') {
            capture = false;
            let extension = self.pos;
            self.check_lookahead()?;
            match self
                .next()
                .ok_or_else(|| syntax(self.pos, "unexpected end of pattern"))?
            {
                ':' => {}
                '#' => {
                    if !self.comment(')')? {
                        return Err(syntax(at, "missing ), unterminated comment"));
                    }
                    return Ok(None);
                }
                'P' => match self.next() {
                    Some('<') => {
                        capture = true;
                        named = Some(self.group_name('>')?);
                    }
                    Some('=') => {
                        let start = self.pos;
                        let name = self.group_name(')')?;
                        let n = self.lookup(&name, start)?;
                        return Ok(Some(Kind::Atom(self.reference(n, start)?)));
                    }
                    Some(_) => return Err(self.unknown_extension(at)),
                    None => return Err(syntax(self.pos, "unexpected end of pattern")),
                },
                '>' => atomic = true,
                c @ ('=' | '!' | '<') => {
                    let behind = c == '<';
                    let op = if behind {
                        self.behind.get_or_insert(self.closed.len() as u32);
                        match self.next() {
                            Some(op @ ('=' | '!')) => op,
                            Some(_) => return Err(self.unknown_extension(at)),
                            None => return Err(syntax(self.pos, "unexpected end of pattern")),
                        }
                    } else {
                        c
                    };
                    assertion = Some((op == '!', behind));
                }
                '(' => {
                    let n = self.condition()?;
                    self.check_behind(n)?;
                    condition = Some(n)
                }
                c if flag(c, self.profile) != 0 || c == '-' => {
                    self.pos = extension;
                    if self.inline_flags(at)? {
                        return Ok(None);
                    }
                }
                _ => return Err(self.unknown_extension(at)),
            }
        }
        self.global = false;
        if self.depth >= DEPTH {
            return Err(Error::new(
                ErrorKind::Recursion,
                "maximum recursion depth exceeded",
            ));
        }
        self.depth += 1;
        let id = if capture {
            let n = self.closed.len() as u32;
            if n >= self.profile.group_limit() {
                return Err(syntax(at, "too many groups"));
            }
            self.closed.push(false);
            if let Some(name) = named {
                if let Some(old) = self.names.insert(name.clone(), n) {
                    return Err(syntax(
                        at + 4,
                        format!(
                            "redefinition of group name {} as group {n}; was group {old}",
                            quote_name(&self.src[at + 4..self.pos - 1], self.bytes)
                        ),
                    ));
                }
            }
            Some(n)
        } else {
            None
        };
        let kind = if let Some(n) = condition {
            let yes = self.seq()?;
            let no = if self.eat('|') {
                self.seq()?
            } else {
                self.node(self.pos, Kind::Seq(vec![]))
            };
            if self.peek() == Some('|') {
                return Err(syntax(
                    self.pos,
                    "conditional backref with more than two branches",
                ));
            }
            Kind::Conditional(n, Box::new(yes), Box::new(no))
        } else {
            let body = Box::new(self.expr()?);
            if atomic {
                Kind::Atomic(body)
            } else if let Some((negative, behind)) = assertion {
                Kind::Assert {
                    negative,
                    behind,
                    width: 0,
                    body,
                }
            } else {
                Kind::Group(id, body)
            }
        };
        if !self.eat(')') {
            return Err(syntax(at, "missing ), unterminated subpattern"));
        }
        if let Some(n) = id {
            self.closed[n as usize] = true;
        }
        self.depth -= 1;
        self.flags = outer_flags;
        self.behind = outer_behind;
        Ok(Some(kind))
    }
    fn inline_flags(&mut self, at: usize) -> Result<bool> {
        let mut add = 0;
        let mut del = 0;
        let mut removing = false;
        while let Some(c) = self.peek() {
            if add & TEMPLATE != 0 && matches!(c, '-' | ':') {
                return Err(syntax(
                    self.pos,
                    "bad inline flags: cannot turn on global flag",
                ));
            }
            if c == '-' && !removing {
                self.pos += 1;
                self.check_lookahead()?;
                removing = true;
                continue;
            }
            let bit = flag(c, self.profile);
            if bit == 0 {
                // CPython uses str.isalpha here, so letters beyond ASCII count too.
                if c.is_alphabetic() {
                    return Err(syntax(self.pos, "unknown flag"));
                }
                break;
            }
            self.pos += 1;
            self.check_lookahead()?;
            if removing {
                if bit & MODES != 0 {
                    return Err(syntax(
                        self.pos,
                        "bad inline flags: cannot turn off flags 'a', 'u' and 'L'",
                    ));
                }
                del |= bit;
            } else {
                if bit == L && !self.bytes {
                    return Err(syntax(
                        self.pos,
                        "bad inline flags: cannot use 'L' flag with a str pattern",
                    ));
                }
                if bit == U && self.bytes {
                    return Err(syntax(
                        self.pos,
                        "bad inline flags: cannot use 'u' flag with a bytes pattern",
                    ));
                }
                add |= bit;
                if (add & MODES).count_ones() > 1 {
                    return Err(syntax(
                        self.pos,
                        "bad inline flags: flags 'a', 'u' and 'L' are incompatible",
                    ));
                }
            }
        }
        if !removing && self.eat(')') {
            self.check_lookahead()?;
            if !self.global {
                return Err(syntax(
                    at,
                    "global flags not at the start of the expression",
                ));
            }
            self.flags |= add;
            return Ok(true);
        }
        if removing && del == 0 {
            return Err(syntax(self.pos, "missing flag"));
        }
        if !self.eat(':') {
            return Err(syntax(
                self.pos,
                if removing {
                    "missing :"
                } else {
                    "missing -, : or )"
                },
            ));
        }
        self.check_lookahead()?;
        if del & TEMPLATE != 0 {
            return Err(syntax(
                self.pos - 1,
                "bad inline flags: cannot turn off global flag",
            ));
        }
        if add & del != 0 {
            return Err(syntax(
                self.pos - 1,
                "bad inline flags: flag turned on and off",
            ));
        }
        if add & MODES != 0 {
            self.flags &= !MODES
        }
        self.flags = (self.flags | add) & !del;
        Ok(false)
    }
    fn escape(&mut self, at: usize, set: bool) -> Result<Atom> {
        let c = self
            .next()
            .ok_or_else(|| syntax(at, "bad escape (end of pattern)"))?;
        self.check_lookahead()?;
        let val = match c {
            'w' | 'W' | 'd' | 'D' | 's' | 'S' => return Ok(Atom::Category(c)),
            'A' | 'Z' | 'B' | 'b' if !set => return Ok(Atom::Anchor(c)),
            'z' if !set && self.profile.end_anchor() => return Ok(Atom::Anchor(c)),
            'a' => 7,
            'b' => 8,
            'f' => 12,
            'n' => 10,
            'r' => 13,
            't' => 9,
            'v' => 11,
            'N' if !self.bytes => {
                if !self.eat('{') {
                    return Err(syntax(self.pos, "missing {"));
                }
                self.name('}', "character name")?;
                return Err(Error::new(
                    ErrorKind::Unsupported,
                    "Unicode character names require character tables",
                ));
            }
            'x' | 'u' | 'U' if c == 'x' || !self.bytes => {
                let count = match c {
                    'x' => 2,
                    'u' => 4,
                    _ => 8,
                };
                let mut v = 0;
                for _ in 0..count {
                    self.check_lookahead()?;
                    let Some(d) = self.peek().and_then(|ch| ch.to_digit(16)) else {
                        return Err(syntax(
                            at,
                            format!("incomplete escape {}", self.string(at, self.pos)),
                        ));
                    };
                    self.pos += 1;
                    v = v * 16 + d;
                }
                self.check_lookahead()?;
                if v > 0x10ffff {
                    return Err(syntax(
                        at,
                        format!("bad escape {}", self.string(at, self.pos)),
                    ));
                }
                v
            }
            '0'..='9' => {
                let octal = self.src[at + 1..]
                    .get(..3)
                    .is_some_and(|s| s.iter().all(|d| (48..56).contains(d)));
                if c == '0' || octal || set {
                    let mut v = c
                        .to_digit(8)
                        .ok_or_else(|| syntax(at, format!("bad escape \\{c}")))?;
                    for _ in 0..2 {
                        let Some(d) = self.peek().and_then(|ch| ch.to_digit(8)) else {
                            break;
                        };
                        self.pos += 1;
                        v = v * 8 + d;
                    }
                    self.check_lookahead()?;
                    if v > 255 {
                        return Err(syntax(
                            at,
                            format!(
                                "octal escape value {} outside of range 0-0o377",
                                self.string(at, self.pos)
                            ),
                        ));
                    }
                    v
                } else {
                    let mut n = c as u32 - 48;
                    if let Some(d) = self.peek().and_then(|ch| ch.to_digit(10)) {
                        self.pos += 1;
                        n = n * 10 + d;
                    }
                    self.check_lookahead()?;
                    return self.reference(n, at);
                }
            }
            _ if c.is_ascii_alphabetic() => return Err(syntax(at, format!("bad escape \\{c}"))),
            _ => self.src[at + 1],
        };
        Ok(Atom::Literal(val))
    }
    fn warn(&mut self, what: &str) {
        self.warnings.push(Warning {
            message: format!("Possible {what}"),
            position: self.pos,
            deprecated: false,
        })
    }
    fn item(&mut self, at: usize) -> Result<Item> {
        let start = self.pos;
        match self.next() {
            None => Err(syntax(at, "unterminated character set")),
            Some('\\') => match self.escape(start, true)? {
                Atom::Category(c) => Ok(Item::Category(c)),
                Atom::Literal(v) => Ok(Item::Literal(v)),
                _ => unreachable!(),
            },
            _ => Ok(Item::Literal(self.src[start])),
        }
    }
    fn set(&mut self, at: usize) -> Result<Atom> {
        if self.peek() == Some('[') {
            self.warn("nested set")
        }
        let negative = self.eat('^');
        let mut items = vec![];
        loop {
            if !items.is_empty() && self.eat(']') {
                break;
            }
            let start = self.pos;
            if !items.is_empty() && self.src.get(start) == self.src.get(start + 1) {
                match self.peek() {
                    Some('&') => self.warn("set intersection"),
                    Some('|') => self.warn("set union"),
                    Some('~') => self.warn("set symmetric difference"),
                    Some('-') => self.warn("set difference"),
                    _ => {}
                }
            }
            let left = self.item(at)?;
            if self.peek() != Some('-') {
                items.push(left);
                continue;
            }
            if self.src.get(self.pos + 1) == Some(&45) {
                self.warn("set difference")
            }
            self.pos += 1;
            if self.eat(']') {
                items.extend([left, Item::Literal(45)]);
                break;
            }
            let right_start = self.pos;
            let right = self.item(at)?;
            self.check_lookahead()?;
            match (left, right) {
                (Item::Literal(a), Item::Literal(b)) if a <= b => items.push(Item::Range(a, b)),
                _ => {
                    // CPython reports the tokenizer's endpoints, excluding digits
                    // consumed later by hex, Unicode and octal escape parsing.
                    let endpoint = |i: usize| {
                        let len = if self.src[i] == u32::from('\\') { 2 } else { 1 };
                        &self.src[i..i + len]
                    };
                    let token =
                        [endpoint(start), &[u32::from('-')], endpoint(right_start)].concat();
                    return Err(self.token_error(
                        self.pos - token.len(),
                        "bad character range ",
                        &token,
                    ));
                }
            }
        }
        Ok(Atom::Set(negative, items))
    }
}
fn flag(c: char, profile: Profile) -> u32 {
    match c {
        't' if profile.template_flag() => TEMPLATE,
        'i' => I,
        'L' => L,
        'm' => 8,
        's' => 16,
        'u' => U,
        'x' => X,
        'a' => A,
        _ => 0,
    }
}

// Python uses repr for text group names and ascii for byte group names.
fn quote_name(units: &[u32], bytes: bool) -> String {
    let quote = if units.contains(&u32::from('\'')) && !units.contains(&u32::from('"')) {
        '"'
    } else {
        '\''
    };
    let mut result = String::from(quote);
    for &u in units {
        match char::from_u32(u) {
            Some(c) if c == quote || c == '\\' => {
                result.push('\\');
                result.push(c);
            }
            Some('\n') => result.push_str("\\n"),
            Some('\t') => result.push_str("\\t"),
            Some('\r') => result.push_str("\\r"),
            Some(c)
                if c.is_control() || matches!(c, '\u{a0}' | '\u{ad}') || bytes && !c.is_ascii() =>
            {
                write!(result, "\\x{u:02x}").unwrap()
            }
            Some(c) => result.push(c),
            None => write!(result, "\\u{u:04x}").unwrap(),
        }
    }
    result.push(quote);
    result
}
