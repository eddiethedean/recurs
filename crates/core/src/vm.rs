use crate::{
    compiler::{Instruction, Op},
    parser::{Atom, Item, Mode, I, L, U},
    Bound, Program, SearchWindow, Source,
};
use std::ops::Range;

/// A stable view for the duration of one operation. Text offsets count code points.
pub trait Subject {
    fn is_bytes(&self) -> bool;
    fn unit_count(&self) -> usize;
    fn unit(&self, at: usize) -> u32;
}

impl Subject for Source<'_> {
    fn is_bytes(&self) -> bool {
        matches!(self, Self::Bytes(_))
    }
    fn unit_count(&self) -> usize {
        match self {
            Self::Bytes(b) => b.len(),
            Self::Text(t) => t.len(),
        }
    }
    fn unit(&self, at: usize) -> u32 {
        match self {
            Self::Bytes(b) => b[at].into(),
            Self::Text(t) => t[at],
        }
    }
}

pub trait InterruptCheck {
    fn interrupted(&mut self) -> bool;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchMode {
    Search,
    Prefix,
    Full,
}

#[derive(Clone, Copy)]
pub struct Request<'a> {
    pub subject: &'a dyn Subject,
    pub window: SearchWindow,
    /// Search starts here. Prefix and Full require this to equal window.pos.
    pub next: usize,
    pub mode: MatchMode,
    pub forbidden_empty: Option<usize>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum MatchError {
    Unsupported,
    Interrupted,
    Memory,
    WrongKind,
    InvalidWindow,
}

#[derive(Debug, PartialEq, Eq)]
pub struct MatchRecord {
    /// Group zero, in absolute subject units.
    pub span: Range<usize>,
    /// Captures 1 through N in definition order, including absent groups.
    pub groups: Vec<Option<Range<usize>>>,
    /// One-based index of the last group closed on the successful path.
    pub lastindex: Option<u32>,
}

impl Instruction {
    pub(crate) fn supported(&self) -> bool {
        match &self.op {
            Op::Atom(Atom::Literal(_)) => self.flags & I == 0,
            Op::Atom(Atom::Set(_, items)) => {
                self.flags & I == 0
                    && (self.flags & L == 0
                        || !items
                            .iter()
                            .any(|item| matches!(item, Item::Category('w' | 'W'))))
            }
            Op::Atom(Atom::Category(c)) => self.flags & L == 0 || !matches!(c, 'w' | 'W'),
            Op::Atom(Atom::Anchor('^' | '$' | 'A' | 'Z' | 'z') | Atom::Dot)
            | Op::Split(_)
            | Op::Jump(_)
            | Op::Open(_)
            | Op::Close(_)
            | Op::Repeat {
                mode: Mode::Greedy | Mode::Lazy,
                ..
            }
            | Op::Next(_)
            | Op::Accept => true,
            _ => false,
        }
    }
}

struct Work<'a> {
    interrupts: &'a mut dyn InterruptCheck,
    remaining: usize,
}

impl Work<'_> {
    fn tick(&mut self) -> Result<(), MatchError> {
        if self.remaining == 0 {
            if self.interrupts.interrupted() {
                return Err(MatchError::Interrupted);
            }
            self.remaining = POLL_INTERVAL;
        }
        self.remaining -= 1;
        Ok(())
    }
}

fn category(c: char, unit: u32, unicode: bool) -> Result<bool, MatchError> {
    if unicode && unit > 127 {
        return Err(MatchError::Unsupported);
    }
    let matches = match c.to_ascii_lowercase() {
        'd' => matches!(unit, 48..=57),
        's' => matches!(unit, 9..=13 | 32) || (unicode && matches!(unit, 28..=31)),
        'w' => matches!(unit, 48..=57 | 65..=90 | 95 | 97..=122),
        _ => unreachable!(),
    };
    Ok(matches != c.is_ascii_uppercase())
}

fn consumes(atom: &Atom, flags: u32, unit: u32, work: &mut Work<'_>) -> Result<bool, MatchError> {
    let unicode = flags & U != 0;
    match atom {
        Atom::Literal(value) => Ok(*value == unit),
        Atom::Dot => Ok(unit != 10 || flags & DOTALL != 0),
        Atom::Category(c) => category(*c, unit, unicode),
        Atom::Set(negative, items) => {
            // A later explicit member may settle membership without Unicode tables.
            let mut unknown = false;
            for item in items {
                work.tick()?;
                let hit = match *item {
                    Item::Literal(value) => unit == value,
                    Item::Range(lo, hi) => (lo..=hi).contains(&unit),
                    Item::Category(_) if unicode && unit > 127 => {
                        unknown = true;
                        continue;
                    }
                    Item::Category(c) => category(c, unit, unicode)?,
                };
                if hit {
                    return Ok(!negative);
                }
            }
            if unknown {
                Err(MatchError::Unsupported)
            } else {
                Ok(*negative)
            }
        }
        _ => Err(MatchError::Unsupported),
    }
}

fn anchor(kind: char, flags: u32, r: Request<'_>, at: usize) -> bool {
    let multi = flags & MULTILINE != 0;
    let endpos = r.window.endpos;
    match kind {
        'A' => at == 0,
        '^' => at == 0 || (multi && r.subject.unit(at - 1) == 10),
        'Z' | 'z' => at == endpos,
        // A reversed prefix window can still see a newline at pos.
        '$' => {
            at == endpos
                || (at < r.subject.unit_count()
                    && (multi || at + 1 == endpos)
                    && r.subject.unit(at) == 10)
        }
        _ => unreachable!(),
    }
}

#[derive(Clone, Copy, Default)]
struct Counter {
    count: usize,
    start: usize,
}

struct Choice {
    pc: usize,
    at: usize,
    checkpoint: usize,
}

enum Undo {
    Open(usize, usize),
    Close(usize, Option<Range<usize>>, Option<u32>),
    Repeat(usize, Counter),
}

struct State {
    choices: Vec<Choice>,
    log: Vec<Undo>,
    repeats: Vec<Counter>,
    opens: Vec<usize>,
    spans: Vec<Option<Range<usize>>>,
    lastindex: Option<u32>,
    #[cfg(test)]
    growth_limit: Option<usize>,
}

fn slots<T: Default + Clone>(len: usize) -> Result<Vec<T>, MatchError> {
    let mut data = Vec::new();
    data.try_reserve_exact(len)
        .map_err(|_| MatchError::Memory)?;
    data.resize(len, T::default());
    Ok(data)
}

impl State {
    fn new(p: &Program) -> Result<Self, MatchError> {
        let groups = p.groups() as usize;
        Ok(Self {
            choices: vec![],
            log: vec![],
            repeats: slots(p.counter_slots())?,
            opens: slots(groups)?,
            spans: slots(groups)?,
            lastindex: None,
            #[cfg(test)]
            growth_limit: None,
        })
    }

    fn save(&mut self, pc: usize, at: usize) -> Result<(), MatchError> {
        #[cfg(test)]
        if self.growth_limit == Some(self.choices.len()) {
            return Err(MatchError::Memory);
        }
        self.choices
            .try_reserve(1)
            .map_err(|_| MatchError::Memory)?;
        self.choices.push(Choice {
            pc,
            at,
            checkpoint: self.log.len(),
        });
        Ok(())
    }

    fn record(&mut self, undo: Undo) -> Result<(), MatchError> {
        if !self.choices.is_empty() {
            self.log.try_reserve(1).map_err(|_| MatchError::Memory)?;
            self.log.push(undo);
        }
        Ok(())
    }

    fn repeat(
        &mut self,
        code: &[Instruction],
        entry: usize,
        at: usize,
        completed: bool,
    ) -> Result<usize, MatchError> {
        let Op::Repeat {
            slot,
            min,
            max,
            mode,
            end,
            ..
        } = code[entry].op
        else {
            unreachable!()
        };
        let old = self.repeats[slot];
        let count = if completed {
            old.count.checked_add(1).ok_or(MatchError::Memory)?
        } else {
            0
        };

        // Only an optional empty iteration can block the next one. Choices
        // inside that body are still available if the suffix later fails.
        if max.is_some_and(|limit| count >= limit as usize)
            || (count > min as usize && old.start == at)
        {
            return Ok(end);
        }
        self.record(Undo::Repeat(slot, old))?;
        self.repeats[slot] = Counter { count, start: at };
        let body = entry + 1;
        if count < min as usize {
            return Ok(body);
        }
        let (first, fallback) = if mode == Mode::Lazy {
            (end, body)
        } else {
            (body, end)
        };
        self.save(fallback, at)?;
        Ok(first)
    }

    fn retry(&mut self, work: &mut Work<'_>) -> Result<Option<Choice>, MatchError> {
        let Some(choice) = self.choices.pop() else {
            // Every Open and fresh Repeat initializes its own slot. Only closed
            // groups could otherwise leak into the next search candidate.
            if self.lastindex.take().is_some() {
                for span in &mut self.spans {
                    work.tick()?;
                    *span = None;
                }
            }
            return Ok(None);
        };
        work.tick()?;
        while self.log.len() > choice.checkpoint {
            work.tick()?;
            match self.log.pop().unwrap() {
                Undo::Open(i, old) => self.opens[i] = old,
                Undo::Close(i, old, last) => {
                    self.spans[i] = old;
                    self.lastindex = last;
                }
                Undo::Repeat(slot, old) => self.repeats[slot] = old,
            }
        }
        Ok(Some(choice))
    }
}

trait Matcher {
    fn find(
        &self,
        request: Request<'_>,
        interrupts: &mut dyn InterruptCheck,
    ) -> Result<Option<MatchRecord>, MatchError>;
}

impl Program {
    /// Execute one operation without retaining the subject or any scratch state.
    pub fn find(
        &self,
        request: Request<'_>,
        interrupts: &mut dyn InterruptCheck,
    ) -> Result<Option<MatchRecord>, MatchError> {
        if self.is_bytes() != request.subject.is_bytes() {
            return Err(MatchError::WrongKind);
        }
        if !self.executable {
            return Err(MatchError::Unsupported);
        }
        let len = request.subject.unit_count();
        if request.window.pos > len
            || request.window.endpos > len
            || request.next < request.window.pos
            || (request.mode != MatchMode::Search && request.next != request.window.pos)
        {
            return Err(MatchError::InvalidWindow);
        }
        Vm(self).find(request, interrupts)
    }
}

struct Vm<'a>(&'a Program);

const DOTALL: u32 = 16;
const MULTILINE: u32 = 8;
const POLL_INTERVAL: usize = 4096;

impl Vm<'_> {
    fn candidates(&self, r: Request<'_>) -> std::ops::RangeInclusive<usize> {
        let SearchWindow { pos, endpos } = r.window;
        if r.mode != MatchMode::Search {
            // An empty prefix may still match in a reversed window.
            return pos..=pos;
        }
        // Even the shortest match must fit between its start and endpos.
        let last = match self.0.width().min {
            Bound::Exact(min) => usize::try_from(min)
                .ok()
                .and_then(|n| endpos.checked_sub(n)),
            Bound::Overflow | Bound::Unbounded => None,
        };
        let Some(last) = last else {
            return std::ops::RangeInclusive::new(1, 0);
        };
        // A later start cannot satisfy an initial absolute anchor. Use its
        // scoped flags, since the enclosing pattern can have a different mode.
        let first = &self.0.code[0];
        let absolute = match first.op {
            Op::Atom(Atom::Anchor('A')) => true,
            Op::Atom(Atom::Anchor('^')) => first.flags & MULTILINE == 0,
            _ => false,
        };
        r.next..=if absolute { last.min(r.next) } else { last }
    }
}

impl Matcher for Vm<'_> {
    fn find(
        &self,
        r: Request<'_>,
        interrupts: &mut dyn InterruptCheck,
    ) -> Result<Option<MatchRecord>, MatchError> {
        self.run(r, interrupts, State::new(self.0)?)
    }
}

impl Vm<'_> {
    fn run(
        &self,
        r: Request<'_>,
        interrupts: &mut dyn InterruptCheck,
        mut state: State,
    ) -> Result<Option<MatchRecord>, MatchError> {
        let mut work = Work {
            interrupts,
            remaining: 0,
        };
        let code = &self.0.code;
        // A leading exact literal has no choices or capture writes to undo.
        // Reject its misses before entering the backtracking loop.
        let first = match code[0].op {
            Op::Atom(Atom::Literal(unit)) => Some(unit),
            _ => None,
        };
        for start in self.candidates(r) {
            let (mut pc, mut at) = (0, start);
            if let Some(unit) = first {
                work.tick()?;
                if at >= r.window.endpos || r.subject.unit(at) != unit {
                    continue;
                }
                pc += 1;
                at += 1;
            }
            loop {
                work.tick()?;
                let ins = &code[pc];
                let mut next = pc + 1;
                let matched = match ins.op {
                    Op::Atom(Atom::Anchor(kind)) => anchor(kind, ins.flags, r, at),
                    Op::Atom(ref atom) => {
                        let hit = at < r.window.endpos
                            && consumes(atom, ins.flags, r.subject.unit(at), &mut work)?;
                        if hit {
                            at += 1;
                        }
                        hit
                    }
                    Op::Split(target) => {
                        state.save(target, at)?;
                        true
                    }
                    Op::Jump(target) => {
                        next = target;
                        true
                    }
                    Op::Open(g) => {
                        let i = g as usize - 1;
                        state.record(Undo::Open(i, state.opens[i]))?;
                        state.opens[i] = at;
                        true
                    }
                    Op::Close(g) => {
                        let i = g as usize - 1;
                        state.record(Undo::Close(i, state.spans[i].clone(), state.lastindex))?;
                        state.spans[i] = Some(state.opens[i]..at);
                        state.lastindex = Some(g);
                        true
                    }
                    Op::Repeat {
                        single_unit: true, ..
                    } if at > r.window.endpos => false,
                    Op::Repeat { .. } => {
                        next = state.repeat(code, pc, at, false)?;
                        true
                    }
                    Op::Next(entry) => {
                        next = state.repeat(code, entry, at, true)?;
                        true
                    }
                    Op::Accept => {
                        if (r.mode != MatchMode::Full || at == r.window.endpos)
                            && (at != start || r.forbidden_empty != Some(at))
                        {
                            return Ok(Some(MatchRecord {
                                span: start..at,
                                groups: state.spans,
                                lastindex: state.lastindex,
                            }));
                        }
                        false
                    }
                    _ => return Err(MatchError::Unsupported),
                };
                if matched {
                    pc = next;
                } else if let Some(choice) = state.retry(&mut work)? {
                    pc = choice.pc;
                    at = choice.at;
                } else {
                    break;
                }
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{compile, Profile};

    struct Never;
    impl InterruptCheck for Never {
        fn interrupted(&mut self) -> bool {
            false
        }
    }

    #[test]
    fn search_only_tries_starts_that_fit_the_minimum_width() {
        let input = Source::Bytes(b"aaaaaa");
        let mut request = Request {
            subject: &input,
            window: SearchWindow::new(6, 0, 5),
            next: 1,
            mode: MatchMode::Search,
            forbidden_empty: None,
        };
        let program = compile(
            Profile::for_python(3, 14).unwrap(),
            Source::Bytes(b"aaa$"),
            0,
        )
        .result
        .unwrap();
        let vm = Vm(&program);
        assert!(vm.candidates(request).eq([1, 2]));
        assert_eq!(vm.find(request, &mut Never).unwrap().unwrap().span, 2..5);
        request.next = 3;
        assert!(vm.candidates(request).is_empty());
        request.next = 0;
        request.window.endpos = 2;
        assert!(vm.candidates(request).is_empty());
    }

    #[test]
    fn initial_anchor_limits_candidate_count() {
        let mut input = vec![b'x'; 10_000];
        input.extend_from_slice(b"\ny");
        let request = Request {
            subject: &Source::Bytes(&input),
            window: SearchWindow::new(input.len(), 0, isize::MAX),
            next: 0,
            mode: MatchMode::Search,
            forbidden_empty: None,
        };
        for pattern in [r"\Ay", "^y", r"(?m:\Ay)", "(?m)(?-m:^y)", "(?m:^y)"] {
            let program = compile(
                Profile::for_python(3, 14).unwrap(),
                Source::Bytes(pattern.as_bytes()),
                0,
            )
            .result
            .unwrap();
            let vm = Vm(&program);
            let found = vm.find(request, &mut Never).unwrap().map(|m| m.span);
            if pattern == "(?m:^y)" {
                assert_eq!(found, Some(10001..10002));
            } else {
                assert_eq!(vm.candidates(request).count(), 1);
                assert_eq!(found, None);
            }
        }
    }

    #[test]
    fn growth_failure_aborts_instead_of_taking_an_earlier_exit() {
        let program = compile(
            Profile::for_python(3, 14).unwrap(),
            Source::Bytes(b"(a)*"),
            0,
        )
        .result
        .unwrap();
        let r = Request {
            subject: &Source::Bytes(b"aaaa"),
            window: SearchWindow::new(4, 0, 4),
            next: 0,
            mode: MatchMode::Prefix,
            forbidden_empty: None,
        };
        let mut state = State::new(&program).unwrap();
        state.growth_limit = Some(2);
        assert_eq!(
            Vm(&program).run(r, &mut Never, state),
            Err(MatchError::Memory)
        );
        assert_eq!(
            program.find(r, &mut Never).unwrap().unwrap().groups,
            [Some(3..4)]
        );
    }
}
