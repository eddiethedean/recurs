use crate::{
    compiler::{Instruction, Op},
    parser::{Atom, I},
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
    WrongKind,
    InvalidWindow,
}

#[derive(Debug, PartialEq, Eq)]
pub struct MatchRecord {
    pub span: Range<usize>,
}

impl Instruction {
    pub(crate) fn supported(&self) -> bool {
        match self.op {
            Op::Atom(Atom::Literal(_)) => self.flags & I == 0,
            Op::Atom(Atom::Anchor('^' | '$' | 'A' | 'Z' | 'z')) | Op::Accept => true,
            _ => false,
        }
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
        let endpos = r.window.endpos;
        let candidates = self.candidates(r);
        let mut remaining = 0;
        'candidate: for start in candidates {
            let mut at = start;
            for ins in &self.0.code {
                if remaining == 0 {
                    if interrupts.interrupted() {
                        return Err(MatchError::Interrupted);
                    }
                    remaining = POLL_INTERVAL;
                }
                remaining -= 1;
                match ins.op {
                    Op::Atom(Atom::Literal(value)) => {
                        if at >= endpos || r.subject.unit(at) != value {
                            continue 'candidate;
                        }
                        at += 1;
                    }
                    Op::Atom(Atom::Anchor(kind)) => {
                        let multi = ins.flags & MULTILINE != 0;
                        let ok = match kind {
                            'A' => at == 0,
                            '^' => at == 0 || (multi && r.subject.unit(at - 1) == 10),
                            'Z' | 'z' => at == endpos,
                            '$' => {
                                // A reversed prefix window can still see a newline at pos.
                                at == endpos
                                    || (at < r.subject.unit_count()
                                        && (multi || at + 1 == endpos)
                                        && r.subject.unit(at) == 10)
                            }
                            _ => return Err(MatchError::Unsupported),
                        };
                        if !ok {
                            continue 'candidate;
                        }
                    }
                    Op::Accept => {
                        if (r.mode == MatchMode::Full && at != endpos)
                            || (at == start && r.forbidden_empty == Some(at))
                        {
                            continue 'candidate;
                        }
                        return Ok(Some(MatchRecord { span: start..at }));
                    }
                    _ => return Err(MatchError::Unsupported),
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
}
