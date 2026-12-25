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
    /// Optional contiguous native-endian view of all units. The byte width
    /// must be 1, 2 or 4 and each value must agree with the unit accessor.
    fn packed(&self) -> Option<(&[u8], usize)> {
        None
    }
}

fn packed(subject: &dyn Subject) -> Option<(&[u8], usize)> {
    let (data, width) = subject.packed()?;
    (matches!(width, 1 | 2 | 4) && subject.unit_count().checked_mul(width) == Some(data.len()))
        .then_some((data, width))
}

impl Subject for Source<'_> {
    fn packed(&self) -> Option<(&[u8], usize)> {
        match self {
            Self::Bytes(s) => Some((s, 1)),
            _ => None,
        }
    }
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

type Captures = Vec<Option<Range<usize>>>;

// Cache only spans detached from their last owner. Nothing here holds a
// Python reference, input data, or a live match.
thread_local! {
    static SPARE: std::cell::Cell<Captures> = const { std::cell::Cell::new(Vec::new()) };
}

impl MatchRecord {
    /// Release small capture storage when the consumer is done.
    pub fn recycle_groups(&mut self) {
        let groups = std::mem::take(&mut self.groups);
        if groups.capacity() > 0 && groups.capacity() <= 32 {
            let _ = SPARE.try_with(|slot| slot.set(groups));
        }
    }
}

fn capture_slots(n: usize) -> Result<Captures, MatchError> {
    if !(1..=32).contains(&n) {
        return slots(n);
    }
    let mut v = SPARE.try_with(|slot| slot.take()).unwrap_or_default();
    v.clear();
    v.try_reserve_exact(n).map_err(|_| MatchError::Memory)?;
    v.resize(n, None);
    Ok(v)
}

impl Instruction {
    pub(crate) fn supported(&self) -> bool {
        match &self.op {
            Op::Atom(Atom::Literal(_) | Atom::Ref(_)) => self.flags & I == 0,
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
            | Op::Test(..)
            | Op::Assert { .. }
            | Op::EndAssert
            | Op::EnterAtomic
            | Op::LeaveAtomic
            | Op::Repeat { .. }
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

// Charge the poll budget for both the atom and loop back-edge, and
// also the two capture instructions when present.
fn consume_run<const COST: usize>(
    atom: &Atom,
    flags: u32,
    subject: &dyn Subject,
    mut at: usize,
    limit: usize,
    work: &mut Work<'_>,
) -> Result<usize, MatchError> {
    if let Atom::Set(false, items) = atom {
        if let [Item::Range(lo, hi)] = items.as_slice() {
            if let Some((data, 1)) = packed(subject) {
                let lo = *lo;
                let hi = *hi;
                while limit - at >= 16 {
                    work.tick()?;
                    let mut ok = true;
                    for &byte in &data[at..at + 16] {
                        ok &= (lo..=hi).contains(&(byte as u32));
                    }
                    if !ok {
                        break;
                    }
                    at += 16;
                    work.remaining = work.remaining.saturating_sub(16 * (COST + 1) - 1);
                }
                while at < limit {
                    work.tick()?;
                    if !(lo..=hi).contains(&(data[at] as u32)) {
                        break;
                    }
                    work.remaining = work.remaining.saturating_sub(COST);
                    at += 1;
                }
                return Ok(at);
            }
        }
    }
    if let Atom::Literal(u) = atom {
        if let Some((data, 1)) = packed(subject) {
            if let Ok(byte) = u8::try_from(*u) {
                let block = [byte; 32];
                while limit - at >= 32 {
                    work.tick()?;
                    // Check up to the next interrupt boundary in one batch.
                    // Charge exactly the same budget on a partial batch.
                    let blocks = ((work.remaining + 1).div_ceil(COST * 32)).min((limit - at) / 32);
                    let start = at;
                    for buf in data[start..start + blocks * 32].chunks_exact(32) {
                        if buf != block {
                            break;
                        }
                        at += 32;
                    }
                    if at - start < blocks * 32 {
                        work.remaining = work.remaining.saturating_sub((at - start) * COST);
                        break;
                    }
                    work.remaining = work.remaining.saturating_sub((at - start) * COST - 1);
                }
            }
        }
    }
    while at < limit {
        work.tick()?;
        if !consumes(atom, flags, subject.unit(at), work)? {
            break;
        }
        work.remaining = work.remaining.saturating_sub(COST - 1);
        at += 1;
    }
    Ok(at)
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
    mark_limit: u32,
    // Lower bound for retries of a single-unit greedy run.
    floor: usize,
}

// A frame bounds the choices of one assertion, atomic group or possessive
// iteration. Only a negative assertion or an optional iteration can turn
// exhaustion of its choices into success.
struct Frame {
    depth: usize,
    checkpoint: usize,
    at: usize,
    on_failure: Option<usize>,
    history: History,
}

// No choice survives a possessive iteration. Bound the retained history
// by periodically folding writes back to the repeat's entry checkpoint.
#[derive(Default)]
struct History {
    base: usize,
    threshold: usize,
}

#[derive(Default, Clone)]
struct Dirty {
    touched: bool,
    saved_open: bool,
    saved_close: bool,
}

#[derive(Default, Clone, Copy)]
struct Opening {
    start: usize,
    retried_close: bool,
}

enum Undo {
    Open(usize, Opening, u32),
    Close(usize, Option<Range<usize>>, Option<u32>),
    Repeat(usize, Counter),
    Retried(usize),
}

struct State {
    choices: Vec<Choice>,
    frames: Vec<Frame>,
    log: Vec<Undo>,
    repeats: Vec<Counter>,
    opens: Vec<Opening>,
    highest: u32,
    touched: Vec<usize>,
    dirty: Vec<Dirty>,
    spans: Vec<Option<Range<usize>>>,
    lastindex: Option<u32>,
    #[cfg(test)]
    growth_limit: Option<usize>,
    #[cfg(test)]
    log_limit: Option<usize>,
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
            frames: vec![],
            log: vec![],
            repeats: vec![],
            opens: slots(groups)?,
            highest: 0,
            touched: vec![],
            dirty: slots(groups)?,
            spans: capture_slots(groups)?,
            lastindex: None,
            #[cfg(test)]
            growth_limit: None,
            #[cfg(test)]
            log_limit: None,
        })
    }

    fn reset(&mut self, groups: usize) -> Result<(), MatchError> {
        self.choices.clear();
        self.frames.clear();
        self.log.clear();
        self.repeats.clear();
        self.touched.clear();
        self.highest = 0;
        self.lastindex = None;
        fn zero<T: Default + Clone>(v: &mut Vec<T>, n: usize) -> Result<(), MatchError> {
            v.clear();
            v.try_reserve_exact(n).map_err(|_| MatchError::Memory)?;
            v.resize(n, T::default());
            Ok(())
        }
        if groups == 0 {
            self.opens.clear();
            self.dirty.clear();
            self.spans.clear();
            return Ok(());
        }
        zero(&mut self.opens, groups)?;
        zero(&mut self.dirty, groups)?;
        if self.spans.capacity() == 0 && groups <= 32 {
            self.spans = capture_slots(groups)?;
            Ok(())
        } else {
            zero(&mut self.spans, groups)
        }
    }

    fn heap_size(&self) -> usize {
        fn bytes<T>(v: &Vec<T>) -> usize {
            v.capacity() * std::mem::size_of::<T>()
        }
        bytes(&self.choices)
            + bytes(&self.frames)
            + bytes(&self.log)
            + bytes(&self.repeats)
            + bytes(&self.opens)
            + bytes(&self.dirty)
            + bytes(&self.touched)
            + bytes(&self.spans)
    }

    fn save(&mut self, pc: usize, at: usize, keep_close: bool) -> Result<(), MatchError> {
        #[cfg(test)]
        if self.growth_limit == Some(self.choices.len() + self.frames.len()) {
            return Err(MatchError::Memory);
        }
        self.choices
            .try_reserve(1)
            .map_err(|_| MatchError::Memory)?;
        self.choices.push(Choice {
            pc,
            at,
            checkpoint: self.log.len(),
            floor: at,
            mark_limit: if keep_close { self.highest } else { 0 },
        });
        Ok(())
    }

    fn enter(
        &mut self,
        at: usize,
        on_failure: Option<usize>,
        history: History,
    ) -> Result<(), MatchError> {
        #[cfg(test)]
        if self.growth_limit == Some(self.choices.len() + self.frames.len()) {
            return Err(MatchError::Memory);
        }
        self.frames.try_reserve(1).map_err(|_| MatchError::Memory)?;
        self.frames.push(Frame {
            depth: self.choices.len(),
            checkpoint: self.log.len(),
            at,
            on_failure,
            history,
        });
        Ok(())
    }

    fn commit(&mut self) -> Frame {
        let frame = self.frames.pop().unwrap();
        self.choices.truncate(frame.depth);
        // Outer choices and frames can still undo the committed captures.
        if self.choices.is_empty() && self.frames.is_empty() {
            self.log.clear();
        }
        frame
    }

    fn record(&mut self, undo: Undo) -> Result<(), MatchError> {
        if !self.choices.is_empty() || !self.frames.is_empty() {
            #[cfg(test)]
            if self.log_limit == Some(self.log.len()) {
                return Err(MatchError::Memory);
            }
            self.log.try_reserve(1).map_err(|_| MatchError::Memory)?;
            self.log.push(undo);
        }
        Ok(())
    }

    fn compact(&mut self, history: &mut History, work: &mut Work<'_>) -> Result<(), MatchError> {
        if self.log.len() <= history.threshold {
            return Ok(());
        }
        // Only the first write to each capture is needed to undo the
        // entire repeat. Local counters are initialized on re-entry.
        let mut write = history.base;
        for read in history.base..self.log.len() {
            work.tick()?;
            let saved = match self.log[read] {
                Undo::Open(i, ..) => &mut self.dirty[i].saved_open,
                Undo::Close(i, ..) => &mut self.dirty[i].saved_close,
                Undo::Repeat(..) | Undo::Retried(_) => continue,
            };
            if !*saved {
                *saved = true;
                self.log.swap(write, read);
                write += 1;
            }
        }
        self.log.truncate(write);
        for undo in &self.log[history.base..] {
            work.tick()?;
            match *undo {
                Undo::Open(i, ..) => self.dirty[i].saved_open = false,
                Undo::Close(i, ..) => self.dirty[i].saved_close = false,
                Undo::Repeat(..) | Undo::Retried(_) => unreachable!(),
            }
        }
        // Amortize scans even when each iteration touches a new group.
        history.threshold = write.saturating_add((write - history.base).max(16));
        Ok(())
    }

    fn repeat(
        &mut self,
        code: &[Instruction],
        entry: usize,
        at: usize,
        completed: bool,
        work: &mut Work<'_>,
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
        if self.repeats.len() <= slot {
            self.repeats
                .try_reserve(slot + 1 - self.repeats.len())
                .map_err(|_| MatchError::Memory)?;
            self.repeats.resize(slot + 1, Counter::default());
        }
        let old = self.repeats[slot];
        let mut history = History::default();
        if mode == Mode::Possessive {
            if completed {
                history = self.commit().history;
                self.compact(&mut history, work)?;
            } else {
                history.base = self.log.len();
                history.threshold = history.base.saturating_add(16);
            }
        }
        let count = if completed {
            old.count.checked_add(1).ok_or(MatchError::Memory)?
        } else {
            0
        };

        // Only an optional empty iteration can block the next one.
        // Greedy and lazy bodies keep their alternatives for later retries.
        if max.is_some_and(|limit| count >= limit as usize)
            || (count > min as usize && old.start == at)
        {
            return Ok(end);
        }
        // Each repeat has a unique slot, initialized on entry. Only a choice
        // inside this frame can resume the counter after a later write.
        if mode != Mode::Possessive
            && self.choices.len() > self.frames.last().map_or(0, |f| f.depth)
        {
            self.record(Undo::Repeat(slot, old))?;
        }
        self.repeats[slot] = Counter { count, start: at };
        let body = entry + 1;
        if mode == Mode::Possessive {
            self.enter(at, (count >= min as usize).then_some(end), history)?;
            return Ok(body);
        }
        if count < min as usize {
            return Ok(body);
        }
        let (first, fallback) = if mode == Mode::Lazy {
            (end, body)
        } else {
            (body, end)
        };
        self.save(fallback, at, code[entry].keep_close)?;
        Ok(first)
    }

    fn retry(&mut self, work: &mut Work<'_>) -> Result<Option<(usize, usize)>, MatchError> {
        while self
            .frames
            .last()
            .is_some_and(|f| f.depth == self.choices.len())
        {
            work.tick()?;
            let frame = self.frames.pop().unwrap();
            self.restore(frame.checkpoint, 0, work)?;
            if let Some(pc) = frame.on_failure {
                return Ok(Some((pc, frame.at)));
            }
        }
        let Some(choice) = self.choices.last_mut() else {
            // No earlier checkpoint remains. Start the next candidate clean.
            for i in self.touched.drain(..) {
                self.dirty[i].touched = false;
                work.tick()?;
                self.spans[i] = None;
                self.opens[i] = Opening::default();
            }
            self.highest = 0;
            self.lastindex = None;
            return Ok(None);
        };
        work.tick()?;
        let (pc, at, checkpoint, mark_limit) =
            (choice.pc, choice.at, choice.checkpoint, choice.mark_limit);
        if at > choice.floor {
            choice.at -= 1;
        } else {
            self.choices.pop();
        }
        self.restore(checkpoint, mark_limit, work)?;
        Ok(Some((pc, at)))
    }

    fn restore(
        &mut self,
        checkpoint: usize,
        mark_limit: u32,
        work: &mut Work<'_>,
    ) -> Result<(), MatchError> {
        let mut retried = Vec::new();
        while self.log.len() > checkpoint {
            work.tick()?;
            match self.log.pop().unwrap() {
                Undo::Open(i, old, highest) => {
                    self.opens[i] = old;
                    self.highest = highest;
                }
                Undo::Close(i, old, last) => {
                    // Some retries restore only the mark limit after a
                    // failed suffix. A closing mark below that limit remains
                    // visible to a condition inside the still-open group.
                    if i + 1 < mark_limit as usize && !self.opens[i].retried_close {
                        retried.try_reserve(1).map_err(|_| MatchError::Memory)?;
                        retried.push(i);
                        self.opens[i].retried_close = true;
                    }
                    self.spans[i] = old;
                    self.lastindex = last;
                }
                // An earlier retry may itself have exposed a closing mark.
                // Preserve it through consecutive mark-limit retries.
                Undo::Retried(i) => {
                    if i + 1 < mark_limit as usize {
                        retried.try_reserve(1).map_err(|_| MatchError::Memory)?;
                        retried.push(i);
                    } else {
                        self.opens[i].retried_close = false;
                    }
                }
                Undo::Repeat(slot, old) => self.repeats[slot] = old,
            }
        }
        // An Open undone above already discarded its own closing mark.
        // Let enclosing choices undo the remaining marks independently.
        for i in retried {
            work.tick()?;
            if self.opens[i].retried_close {
                self.record(Undo::Retried(i))?;
            }
        }
        Ok(())
    }

    fn open(&mut self, g: u32, at: usize) -> Result<(), MatchError> {
        let i = g as usize - 1;
        if !self.dirty[i].touched {
            self.touched
                .try_reserve(1)
                .map_err(|_| MatchError::Memory)?;
            self.touched.push(i);
            self.dirty[i].touched = true;
        }
        self.record(Undo::Open(i, self.opens[i], self.highest))?;
        self.highest = self.highest.max(g);
        self.opens[i] = Opening {
            start: at,
            retried_close: false,
        };
        Ok(())
    }
    fn close(&mut self, g: u32, at: usize) -> Result<(), MatchError> {
        let i = g as usize - 1;
        self.record(Undo::Close(i, self.spans[i].clone(), self.lastindex))?;
        self.spans[i] = Some(self.opens[i].start..at);
        self.lastindex = Some(g);
        Ok(())
    }
    fn participates(&self, group: u32) -> bool {
        let i = group as usize - 1;
        let opening = self.opens[i];
        // A conditional can refer to an enclosing group. If it reopened
        // after a gap, the previous iteration's end precedes its new start.
        opening.retried_close
            || self.spans[i]
                .as_ref()
                .is_some_and(|span| span.end >= opening.start)
    }

    fn reference(
        &self,
        group: u32,
        r: Request<'_>,
        at: &mut usize,
        work: &mut Work<'_>,
    ) -> Result<bool, MatchError> {
        let Some(span) = &self.spans[group as usize - 1] else {
            return Ok(false);
        };
        if span.len() > r.window.endpos.saturating_sub(*at) {
            return Ok(false);
        }
        for (offset, i) in span.clone().enumerate() {
            work.tick()?;
            if r.subject.unit(i) != r.subject.unit(*at + offset) {
                return Ok(false);
            }
        }
        *at += span.len();
        Ok(true)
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
    /// Execute one operation without retaining the subject. Small capture searches may reuse thread-local storage.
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
        if request.mode == MatchMode::Search {
            if let Some(plan) = &self.short {
                if let Some((data, 1)) = packed(request.subject) {
                    return self.packed_search::<false>(plan, data, request, interrupts);
                }
            }
        }
        if self.linear
            && request.mode != MatchMode::Search
            && request.window.pos <= request.window.endpos
        {
            return Vm(self).linear(request, interrupts);
        }
        Vm(self).find(request, interrupts)
    }

    // Keep substring-finder initialization off the common path. The
    // second specialization handles many misleading first bytes.
    fn packed_search<const SUBSTRING: bool>(
        &self,
        plan: &crate::compiler::ShortSearch,
        data: &[u8],
        r: Request<'_>,
        interrupts: &mut dyn InterruptCheck,
    ) -> Result<Option<MatchRecord>, MatchError> {
        let n = plan.len as usize;
        let end = r.window.endpos;
        let mut start = r.next;
        let mut work = Work {
            interrupts,
            remaining: 0,
        };
        let Some(last) = end.checked_sub(plan.minimum as usize) else {
            return Ok(None);
        };
        let finder = SUBSTRING.then(|| memchr::memmem::Finder::new(&plan.literal[..n]));
        while start <= last {
            work.tick()?;
            // Each candidate start counts toward the poll budget. Include
            // the last candidate's entire prefix even across a poll boundary.
            let stop = last.min(start.saturating_add(work.remaining));
            let offset = match &finder {
                Some(f) => f.find(&data[start..stop + n]),
                None => memchr::memchr(plan.literal[0], &data[start..=stop]),
            };
            let Some(delta) = offset else {
                if stop == last {
                    break;
                }
                start = stop + 1;
                work.remaining = 0;
                continue;
            };
            work.remaining -= delta;
            start += delta;
            let mut at = start + n;
            if SUBSTRING || data[start..at] == plan.literal[..n] {
                if let Op::Repeat { min, max, .. } = self.code[n].op {
                    let body = &self.code[n + 1];
                    let Op::Atom(ref atom) = body.op else {
                        unreachable!()
                    };
                    let limit = max.map_or(end, |m| end.min(at.saturating_add(m as usize)));
                    let stop = consume_run::<1>(atom, body.flags, r.subject, at, limit, &mut work)?;
                    if stop - at < min as usize {
                        start += 1;
                        continue;
                    }
                    at = stop;
                }
                return Ok(Some(MatchRecord {
                    span: start..at,
                    groups: vec![],
                    lastindex: None,
                }));
            }
            // A false first byte can be common (e.g., "B" repeated when
            // searching for "BUG-"). Hand the remaining candidates to the
            // substring finder, preserving overlaps and window.pos.
            if last - start > 64 {
                return self.packed_search::<true>(
                    plan,
                    data,
                    Request {
                        next: start + 1,
                        ..r
                    },
                    interrupts,
                );
            }
            start += 1;
        }
        Ok(None)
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
        let groups = self.0.groups() as usize;
        if self.0.needs_scratch || (1..=256).contains(&groups) {
            return self.with_scratch(r, interrupts, groups);
        }
        self.run(r, interrupts, &mut State::new(self.0)?)
    }
}

impl Vm<'_> {
    // The proof in compiler::linear makes every capture write final.
    // Only the result buffer needs storage, even for nested captures.
    #[inline(never)]
    fn linear(
        &self,
        r: Request<'_>,
        interrupts: &mut dyn InterruptCheck,
    ) -> Result<Option<MatchRecord>, MatchError> {
        let code = &self.0.code;
        let mut work = Work {
            interrupts,
            remaining: 0,
        };
        let mut at = r.window.pos;
        let mut groups: Vec<Option<Range<usize>>> = capture_slots(self.0.groups() as usize)?;
        let mut lastindex = None;
        let mut pc = 0;
        loop {
            work.tick()?;
            let ins = &code[pc];
            match ins.op {
                Op::Open(g) => groups[g as usize - 1] = Some(at..at),
                Op::Close(g) => {
                    groups[g as usize - 1].as_mut().unwrap().end = at;
                    lastindex = Some(g);
                }
                Op::Atom(ref atom) => {
                    if at == r.window.endpos
                        || !consumes(atom, ins.flags, r.subject.unit(at), &mut work)?
                    {
                        return Ok(None);
                    }
                    at += 1;
                }
                Op::Repeat {
                    end,
                    min,
                    max,
                    single_unit: true,
                    ..
                } => {
                    let body = &code[pc + 1];
                    let Op::Atom(ref atom) = body.op else {
                        unreachable!()
                    };
                    let limit = max.map_or(r.window.endpos, |n| {
                        r.window.endpos.min(at.saturating_add(n as usize))
                    });
                    let begin = at;
                    at = consume_run::<2>(atom, body.flags, r.subject, at, limit, &mut work)?;
                    if at - begin < min as usize {
                        return Ok(None);
                    }
                    pc = end;
                    continue;
                }
                Op::Repeat { end, .. } => {
                    let Op::Open(g) = code[pc + 1].op else {
                        unreachable!()
                    };
                    let body = &code[pc + 2];
                    let Op::Atom(ref atom) = body.op else {
                        unreachable!()
                    };
                    if at < r.window.endpos
                        && consumes(atom, body.flags, r.subject.unit(at), &mut work)?
                    {
                        groups[g as usize - 1] = Some(at..at + 1);
                        lastindex = Some(g);
                        at += 1
                    }
                    pc = end;
                    continue;
                }
                Op::Accept => {
                    if (r.mode == MatchMode::Full && at != r.window.endpos)
                        || (at == r.window.pos && r.forbidden_empty == Some(at))
                    {
                        return Ok(None);
                    }
                    return Ok(Some(MatchRecord {
                        span: r.window.pos..at,
                        groups,
                        lastindex,
                    }));
                }
                _ => unreachable!(),
            }
            pc += 1;
        }
    }

    // Only raw VM buffers live here. A nested call from a signal handler
    // runs with independent state if this thread is already executing a search.
    #[inline(never)]
    fn with_scratch(
        &self,
        r: Request<'_>,
        interrupts: &mut dyn InterruptCheck,
        groups: usize,
    ) -> Result<Option<MatchRecord>, MatchError> {
        thread_local! {
            static SCRATCH: std::cell::RefCell<Option<State>> = const { std::cell::RefCell::new(None) };
        }
        let result = SCRATCH.try_with(|pool| {
            let Ok(mut guard) = pool.try_borrow_mut() else {
                return None;
            };
            Some((|| {
                let state = match guard.as_mut() {
                    Some(state) => {
                        state.reset(groups)?;
                        state
                    }
                    None => guard.insert(State::new(self.0)?),
                };
                let found = self.run(r, interrupts, state);
                if state.heap_size() > 64 * 1024 {
                    *guard = None
                }
                found
            })())
        });
        match result {
            Ok(Some(result)) => result,
            _ => self.run(r, interrupts, &mut State::new(self.0)?),
        }
    }

    fn run(
        &self,
        r: Request<'_>,
        interrupts: &mut dyn InterruptCheck,
        state: &mut State,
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
        let mut starts = self.candidates(r);
        // Small one-byte subjects: skip only the initial run of misses,
        // without building a substring finder.
        if r.mode == MatchMode::Search
            && (4..64).contains(&starts.end().saturating_sub(*starts.start()))
        {
            if let Some(u) = first.and_then(|u| u8::try_from(u).ok()) {
                if let Some((bytes, 1)) = packed(r.subject) {
                    work.tick()?;
                    let Some(delta) = memchr::memchr(u, &bytes[starts.clone()]) else {
                        return Ok(None);
                    };
                    work.remaining -= delta;
                    starts = (*starts.start() + delta)..=*starts.end();
                }
            }
        }
        // Only use a contiguous run of leading literal instructions. An
        // assertion or capture before a required prefix can have side effects.
        let scan = if first.is_some()
            && r.mode == MatchMode::Search
            && starts.end().saturating_sub(*starts.start()) >= 64
        {
            packed(r.subject)
        } else {
            None
        };
        let mut needle = [0u8; 64];
        let mut width = 0;
        let finder = scan.and_then(|(_, stride)| {
            for ins in code.iter().take(16) {
                let Op::Atom(Atom::Literal(u)) = ins.op else {
                    break;
                };
                let dst = &mut needle[width * stride..(width + 1) * stride];
                match stride {
                    1 if u <= 255 => dst[0] = u as u8,
                    2 if u <= 65535 => dst.copy_from_slice(&(u as u16).to_ne_bytes()),
                    4 => dst.copy_from_slice(&u.to_ne_bytes()),
                    _ => break,
                }
                width += 1;
            }
            (width > 0).then(|| memchr::memmem::Finder::new(&needle[..width * stride]))
        });
        while let Some(mut start) = starts.next() {
            let (mut pc, mut at) = (0, start);
            if let (Some((bytes, stride)), Some(finder)) = (scan, finder.as_ref()) {
                work.tick()?;
                let last = *starts.end();
                let count = (last - start + 1).min(1 + work.remaining);
                let end = start + count;
                // Every candidate fits the minimum width, including the prefix.
                let Some(delta) = finder.find(&bytes[start * stride..(end + width - 1) * stride])
                else {
                    work.remaining -= count - 1;
                    starts = end..=last;
                    continue;
                };
                // A byte hit between code points cannot start a match.
                let unaligned = delta % stride != 0;
                let delta = delta / stride;
                work.remaining -= delta;
                start += delta;
                starts = start + 1..=last;
                if unaligned {
                    continue;
                }
                pc = width;
                at = start + width;
            } else if let Some(unit) = first {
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
                    Op::Atom(Atom::Ref(g)) => state.reference(g, r, &mut at, &mut work)?,
                    Op::Atom(ref atom) => {
                        let hit = at < r.window.endpos
                            && consumes(atom, ins.flags, r.subject.unit(at), &mut work)?;
                        if hit {
                            at += 1;
                        }
                        hit
                    }
                    Op::Split(target) => {
                        state.save(target, at, ins.keep_close)?;
                        true
                    }
                    Op::Jump(target) => {
                        next = target;
                        true
                    }
                    Op::Open(g) => {
                        state.open(g, at)?;
                        true
                    }
                    Op::Close(g) => {
                        state.close(g, at)?;
                        true
                    }
                    Op::Test(g, no) => {
                        if !state.participates(g) {
                            next = no;
                        }
                        true
                    }
                    Op::Assert {
                        negative,
                        behind,
                        end,
                    } => {
                        if let Some(inner) = at.checked_sub(behind.unwrap_or(0) as usize) {
                            state.enter(at, negative.then_some(end), History::default())?;
                            at = inner;
                            true
                        } else {
                            next = end;
                            negative
                        }
                    }
                    Op::EndAssert => {
                        let frame = state.commit();
                        at = frame.at;
                        // A negative assertion now fails. Normal retry restores
                        // its captures along with the rest of the failed path.
                        frame.on_failure.is_none()
                    }
                    Op::EnterAtomic => {
                        state.enter(at, None, History::default())?;
                        true
                    }
                    Op::LeaveAtomic => {
                        state.commit();
                        true
                    }
                    Op::Repeat {
                        single_unit: true, ..
                    } if at > r.window.endpos => false,
                    // A single atom cannot modify captures or counters.
                    // All shorter greedy exits therefore share a checkpoint.
                    Op::Repeat {
                        single_unit: true,
                        mode,
                        min,
                        max,
                        end,
                        ..
                    } if end == pc + 3
                        && matches!(code[pc + 1].op, Op::Atom(_))
                        && mode != Mode::Lazy =>
                    {
                        let body = &code[pc + 1];
                        let Op::Atom(ref atom) = body.op else {
                            unreachable!()
                        };
                        let begin = at;
                        let limit = max.map_or(r.window.endpos, |n| {
                            r.window.endpos.min(at.saturating_add(n as usize))
                        });
                        // Preserve the original per-unit budget on paths that
                        // already used the terminal or possessive loop.
                        at = if mode == Mode::Possessive || matches!(code[end].op, Op::Accept) {
                            consume_run::<1>(atom, body.flags, r.subject, begin, limit, &mut work)?
                        } else {
                            consume_run::<2>(atom, body.flags, r.subject, begin, limit, &mut work)?
                        };
                        next = end;
                        if mode == Mode::Greedy && at - begin > min as usize && !ins.final_run {
                            state.save(end, at - 1, ins.keep_close)?;
                            state.choices.last_mut().unwrap().floor = begin + min as usize;
                        }
                        at - begin >= min as usize
                    }
                    // A possessive repeat around a single captured consuming atom
                    // cannot expose intermediate captures or retry shorter lengths.
                    Op::Repeat {
                        mode: Mode::Possessive,
                        min,
                        max,
                        end,
                        ..
                    } if at <= r.window.endpos && crate::compiler::captured_atom(code, pc, end) => {
                        let Op::Open(g) = code[pc + 1].op else {
                            unreachable!()
                        };
                        let body = &code[pc + 2];
                        let Op::Atom(ref atom) = body.op else {
                            unreachable!()
                        };
                        let begin = at;
                        let limit = max.map_or(r.window.endpos, |n| {
                            r.window.endpos.min(at.saturating_add(n as usize))
                        });
                        at =
                            consume_run::<4>(atom, body.flags, r.subject, begin, limit, &mut work)?;
                        next = end;
                        if at > begin && at - begin >= min as usize {
                            state.open(g, at - 1)?;
                            state.close(g, at)?;
                        }
                        at - begin >= min as usize
                    }
                    Op::Repeat { .. } => {
                        next = state.repeat(code, pc, at, false, &mut work)?;
                        true
                    }
                    Op::Next(entry) => {
                        next = state.repeat(code, entry, at, true, &mut work)?;
                        true
                    }
                    Op::Accept => {
                        if (r.mode != MatchMode::Full || at == r.window.endpos)
                            && (at != start || r.forbidden_empty != Some(at))
                        {
                            return Ok(Some(MatchRecord {
                                span: start..at,
                                groups: std::mem::take(&mut state.spans),
                                lastindex: state.lastindex,
                            }));
                        }
                        false
                    }
                };
                if matched {
                    pc = next;
                } else if let Some(resume) = state.retry(&mut work)? {
                    (pc, at) = resume;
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
    fn specialized_paths_agree_with_general_execution() {
        for (pattern, short, linear) in [
            ("aba[0-9]+", true, false),
            ("aba[0-9]{2,4}+", true, false),
            ("aba", true, false),
            ("ab(a)", false, true),
            ("([a-z]+)-([0-9]+)(x)?", false, true),
            ("((a*))", false, true),
            ("((a*)())", false, false),
            ("([a-z]+)(a)", false, false),
            ("(a+)a", false, false),
            ("(a|ab)", false, false),
            (r"(a)\1", false, false),
            ("(?=(a))", false, false),
            ("(a)*", false, false),
            ("aba.*?", false, false),
        ] {
            let p = compile(
                Profile::for_python(3, 15).unwrap(),
                Source::Bytes(pattern.as_bytes()),
                0,
            )
            .result
            .unwrap();
            assert_eq!((p.short.is_some(), p.linear), (short, linear), "{pattern}");
            for text in [
                "",
                "aa",
                "aba",
                "ababa43",
                "aba3aba42",
                "a-1",
                "ab-32x",
                "ab-32xx",
            ] {
                let subject = Source::Bytes(text.as_bytes());
                for mode in [MatchMode::Search, MatchMode::Prefix, MatchMode::Full] {
                    for (pos, endpos) in [
                        (0, text.len()),
                        (1, text.len()),
                        (0, text.len().saturating_sub(1)),
                        (text.len(), 0),
                    ] {
                        let window = SearchWindow::new(text.len(), pos as isize, endpos as isize);
                        for forbidden_empty in [None, Some(window.pos)] {
                            let r = Request {
                                subject: &subject,
                                window,
                                next: window.pos,
                                mode,
                                forbidden_empty,
                            };
                            assert_eq!(
                                p.find(r, &mut Never),
                                Vm(&p).find(r, &mut Never),
                                "{pattern} on {text:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    struct StopOnSecond(usize);
    impl InterruptCheck for StopOnSecond {
        fn interrupted(&mut self) -> bool {
            self.0 += 1;
            self.0 == 2
        }
    }

    fn packed_program(pattern: &[u8]) -> Program {
        let p = compile(
            Profile::for_python(3, 15).unwrap(),
            Source::Bytes(pattern),
            0,
        )
        .result
        .unwrap();
        assert!(p.short.is_some());
        p
    }

    fn search_request(subject: &dyn Subject) -> Request<'_> {
        Request {
            subject,
            window: SearchWindow {
                pos: 0,
                endpos: subject.unit_count(),
            },
            next: 0,
            mode: MatchMode::Search,
            forbidden_empty: None,
        }
    }

    #[test]
    fn packed_search_keeps_overlaps_and_window_after_a_false_prefix() {
        for pattern in [b"aba".as_slice(), b"aba[0-9]{2,4}+", b"aba[0-9]+"] {
            let p = packed_program(pattern);
            for size in [
                64,
                65,
                66,
                256,
                POLL_INTERVAL - 1,
                POLL_INTERVAL,
                POLL_INTERVAL + 1,
            ] {
                let end = 5 + size;
                for fill in [b'a', b'x'] {
                    // Ignore a match before next. Leave a false prefix at
                    // next, an overlapping hit and another hit past endpos.
                    let mut text = b"aba12aabab".to_vec();
                    text.resize(end, fill);
                    text[end - 7..].copy_from_slice(b"ababa42");
                    text.extend_from_slice(b"aba123");
                    let subject = Source::Bytes(&text);
                    for next in [5, 6, 10] {
                        for endpos in [end, end - 1, end - 2, 10] {
                            let r = Request {
                                window: SearchWindow { pos: 1, endpos },
                                next,
                                ..search_request(&subject)
                            };
                            assert_eq!(
                                p.find(r, &mut Never),
                                Vm(&p).find(r, &mut Never),
                                "size {size}, {pattern:?}, fill {fill}, next {next}, end {endpos}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn packed_search_charges_skipped_bytes_when_polling_a_tail() {
        let p = packed_program(b"id[0-9]+");
        let start = POLL_INTERVAL - 130;
        let mut text = vec![b'x'; POLL_INTERVAL];
        text[start..start + 2].copy_from_slice(b"id");
        text[start + 2..].fill(b'5');
        let subject = Source::Bytes(&text);
        let r = search_request(&subject);
        assert_eq!(
            p.find(r, &mut StopOnSecond(0)),
            Err(MatchError::Interrupted)
        );
        assert_eq!(
            p.find(r, &mut Never).unwrap().unwrap().span,
            start..POLL_INTERVAL
        );
    }

    #[test]
    fn packed_search_poll_boundaries() {
        let p = packed_program(b"aba[0-9]+");
        for prefix in [b'x', b'a'] {
            let mut text = vec![b'x'; POLL_INTERVAL * 3];
            // Initial 'a' forces the substring finder.
            text[0] = prefix;
            let miss = Source::Bytes(&text);
            assert_eq!(
                p.find(search_request(&miss), &mut StopOnSecond(0)),
                Err(MatchError::Interrupted)
            );
            for i in [
                POLL_INTERVAL - 2,
                POLL_INTERVAL - 1,
                POLL_INTERVAL,
                POLL_INTERVAL + 1,
                2 * POLL_INTERVAL + 1,
            ] {
                text[i..i + 5].copy_from_slice(b"aba42");
                let subject = Source::Bytes(&text);
                let r = search_request(&subject);
                assert_eq!(p.find(r, &mut Never).unwrap().unwrap().span, i..i + 5);
                if i > POLL_INTERVAL {
                    assert_eq!(
                        p.find(r, &mut StopOnSecond(0)),
                        Err(MatchError::Interrupted)
                    );
                }
                text[i..i + 5].fill(b'x');
            }
        }
    }

    #[test]
    fn short_search_respects_next_and_minimum_width() {
        let subject = Source::Bytes(b"aba1aba2");
        let r = Request {
            subject: &subject,
            window: SearchWindow::new(8, 0, 8),
            next: 1,
            mode: MatchMode::Search,
            forbidden_empty: None,
        };
        let p = compile(
            Profile::for_python(3, 15).unwrap(),
            Source::Bytes(b"aba[0-9]+"),
            0,
        )
        .result
        .unwrap();
        assert_eq!(p.find(r, &mut Never).unwrap().unwrap().span, 4..8);
        let mut bounded = r;
        bounded.window.endpos = 7;
        assert_eq!(p.find(bounded, &mut Never), Ok(None));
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
    fn committed_iterations_bound_history_with_an_outer_choice() {
        let bytes = vec![b'a'; 4096];
        let request = Request {
            subject: &Source::Bytes(&bytes),
            window: SearchWindow::new(bytes.len(), 0, isize::MAX),
            next: 0,
            mode: MatchMode::Full,
            forbidden_empty: None,
        };
        for (pattern, groups) in [
            ("a++|b", vec![]),
            ("(a)++|b", vec![Some(4095..4096)]),
            ("(a)++b|a{4096}", vec![None]),
            ("(?:(a){2}+)++b|a{4096}", vec![None]),
            ("(?:(a)|(b))++b|a{4096}", vec![None, None]),
        ] {
            let program = compile(
                Profile::for_python(3, 14).unwrap(),
                Source::Bytes(pattern.as_bytes()),
                0,
            )
            .result
            .unwrap();
            let mut state = State::new(&program).unwrap();
            state.log_limit = Some(32);
            let found = Vm(&program)
                .run(request, &mut Never, &mut state)
                .unwrap()
                .unwrap();
            assert_eq!(found.groups, groups, "{pattern}");
            assert_eq!(
                found.lastindex,
                groups
                    .iter()
                    .position(Option::is_some)
                    .map(|i| i as u32 + 1)
            );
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
            Vm(&program).run(r, &mut Never, &mut state),
            Err(MatchError::Memory)
        );
        assert_eq!(
            program.find(r, &mut Never).unwrap().unwrap().groups,
            [Some(3..4)]
        );

        // Fail the inner frame allocation with an outer choice still pending.
        let nested = compile(
            Profile::for_python(3, 14).unwrap(),
            Source::Bytes(b"(?=(?>a))aa|a"),
            0,
        )
        .result
        .unwrap();
        let mut state = State::new(&nested).unwrap();
        state.growth_limit = Some(2);
        assert_eq!(
            Vm(&nested).run(r, &mut Never, &mut state),
            Err(MatchError::Memory)
        );
        assert_eq!(nested.find(r, &mut Never).unwrap().unwrap().span, 0..2);
    }
}
