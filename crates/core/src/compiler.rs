use crate::{
    analysis::Facts,
    parser::{Atom, Kind, Mode, Node, Tree},
    Profile, Width,
};
use std::{collections::BTreeMap, ops::Range};

/// Immutable code and metadata. Each VM invocation owns its counters.
#[derive(Debug)]
pub struct Program {
    profile: Profile,
    bytes: bool,
    flags: u32,
    groups: u32,
    names: BTreeMap<String, u32>,
    facts: Facts,
    pub(crate) code: Vec<Instruction>,
    pub(crate) executable: bool,
    pub(crate) linear: bool,
    pub(crate) needs_scratch: bool,
    pub(crate) short: Option<ShortSearch>,
    counters: usize,
}
impl Program {
    pub fn profile(&self) -> Profile {
        self.profile
    }
    pub fn is_bytes(&self) -> bool {
        self.bytes
    }
    pub fn flags(&self) -> u32 {
        self.flags
    }
    pub fn groups(&self) -> u32 {
        self.groups
    }
    pub fn group_names(&self) -> &BTreeMap<String, u32> {
        &self.names
    }
    pub fn width(&self) -> Width {
        self.facts.width
    }
    pub fn prefix(&self) -> &[u32] {
        &self.facts.prefix
    }
    pub fn instruction_count(&self) -> usize {
        self.code.len()
    }
    pub fn counter_slots(&self) -> usize {
        self.counters
    }
}

#[allow(dead_code)]
#[derive(Debug)]
pub(crate) struct Instruction {
    pub(crate) op: Op,
    pub(crate) keep_close: bool,
    pub(crate) final_run: bool,
    span: Range<usize>,
    pub(crate) flags: u32,
}
#[derive(Debug)]
pub(crate) enum Op {
    Atom(Atom),
    Split(usize),
    Jump(usize),
    Open(u32),
    Close(u32),
    Test(u32, usize),
    Assert {
        negative: bool,
        behind: Option<u32>,
        end: usize,
    },
    EndAssert,
    EnterAtomic,
    LeaveAtomic,
    Repeat {
        single_unit: bool,
        slot: usize,
        min: u32,
        max: Option<u32>,
        mode: Mode,
        end: usize,
    },
    Next(usize),
    Accept,
}

// CPython checks the remaining window before even a zero-minimum
// REPEAT_ONE. Remember which bodies it treats as a single consuming unit.
fn single_unit_repeat(node: &Node) -> bool {
    match &node.kind {
        Kind::Group(None, body) => single_unit_repeat(body),
        Kind::Atom(Atom::Literal(_) | Atom::Dot | Atom::Set(..) | Atom::Category(_)) => true,
        Kind::Alt(arms) => {
            // Distinct literal and positive class arms collapse to a set.
            // Identical arms instead leave an empty branch after their prefix.
            fn member(mut arm: &Node) -> Option<&Atom> {
                while let Kind::Group(None, inner) = &arm.kind {
                    if inner.flags != arm.flags {
                        return None;
                    }
                    arm = inner;
                }
                match &arm.kind {
                    Kind::Atom(
                        a @ (Atom::Literal(_) | Atom::Set(false, _) | Atom::Category(_)),
                    ) => Some(a),
                    _ => None,
                }
            }
            let Some(first) = member(&arms[0]) else {
                return false;
            };
            let mut distinct = false;
            for arm in &arms[1..] {
                let Some(atom) = member(arm) else {
                    return false;
                };
                distinct |= atom != first;
            }
            distinct
        }
        _ => false,
    }
}

// Only the final character may vary. No shorter arm, capture, or flag
// change can be discarded by replacing the alternatives with a class.
fn common_literal_prefix(arms: &[Node], flags: u32) -> Option<(&[Node], Atom)> {
    use crate::parser::Item;
    if !(2..=32).contains(&arms.len()) {
        return None;
    }
    let Kind::Seq(first) = &arms[0].kind else {
        return None;
    };
    let (_, head) = first.split_last()?;
    if head.is_empty() {
        return None;
    }
    let mut endings = Vec::new();
    for arm in arms {
        let Kind::Seq(nodes) = &arm.kind else {
            return None;
        };
        let (last, prefix) = nodes.split_last()?;
        if prefix.len() != head.len() || last.flags != flags {
            return None;
        }
        for (a, b) in prefix.iter().zip(head) {
            if a.flags != flags
                || !matches!((&a.kind,&b.kind),(Kind::Atom(Atom::Literal(x)),Kind::Atom(Atom::Literal(y))) if x==y)
            {
                return None;
            }
        }
        let Kind::Atom(Atom::Literal(u)) = last.kind else {
            return None;
        };
        if endings.contains(&Item::Literal(u)) {
            return None;
        }
        endings.push(Item::Literal(u));
    }
    Some((head, Atom::Set(false, endings)))
}

impl Program {
    fn valid(&self) -> bool {
        let group = |g: u32| g > 0 && g <= self.groups;
        let forward = |i, t| t > i && t < self.code.len();
        self.code.iter().enumerate().all(|(i, ins)| match ins.op {
            Op::Open(g) | Op::Close(g) | Op::Atom(Atom::Ref(g)) => group(g),
            Op::Test(g, t) => group(g) && forward(i, t),
            Op::Split(t) | Op::Jump(t) => forward(i, t),
            Op::Assert { end, .. } => {
                forward(i, end) && matches!(self.code[end - 1].op, Op::EndAssert)
            }
            Op::Repeat { slot, end, .. } => {
                slot < self.counters
                    && forward(i, end)
                    && matches!(self.code[end-1].op,Op::Next(t) if t==i)
            }
            Op::Next(t) => t < i && matches!(self.code[t].op,Op::Repeat{end,..} if end==i+1),
            Op::Accept => i + 1 == self.code.len(),
            _ => true,
        })
    }
    fn push(&mut self, n: &Node, op: Op) -> usize {
        let i = self.code.len();
        self.code.push(Instruction {
            op,
            keep_close: false,
            final_run: false,
            span: n.span.clone(),
            flags: n.flags,
        });
        i
    }
    fn patch(&mut self, i: usize) {
        let target = self.code.len();
        match &mut self.code[i].op {
            Op::Split(t)
            | Op::Jump(t)
            | Op::Test(_, t)
            | Op::Repeat { end: t, .. }
            | Op::Assert { end: t, .. } => *t = target,
            _ => unreachable!(),
        }
    }
    fn lower(&mut self, n: &Node, in_repeat: bool) {
        match &n.kind {
            Kind::Atom(a) => {
                self.push(n, Op::Atom(a.clone()));
            }
            Kind::Seq(nodes) => {
                for sub in nodes {
                    self.lower(sub, in_repeat)
                }
            }
            Kind::Alt(nodes) => {
                if let Some((prefix, last)) = common_literal_prefix(nodes, n.flags) {
                    for v in prefix {
                        self.lower(v, in_repeat);
                    }
                    self.push(n, Op::Atom(last));
                    return;
                }
                let mut exits = vec![];
                for sub in &nodes[..nodes.len() - 1] {
                    let split = self.push(n, Op::Split(0));
                    self.code[split].keep_close = !in_repeat;
                    self.lower(sub, in_repeat);
                    exits.push(self.push(n, Op::Jump(0)));
                    self.patch(split);
                }
                self.lower(nodes.last().unwrap(), in_repeat);
                for i in exits {
                    self.patch(i);
                }
            }
            Kind::Group(id, body) => {
                if let Some(g) = id {
                    self.push(n, Op::Open(*g));
                }
                self.lower(body, in_repeat);
                if let Some(g) = id {
                    self.push(n, Op::Close(*g));
                }
            }
            Kind::Atomic(body) => {
                self.push(n, Op::EnterAtomic);
                self.lower(body, in_repeat);
                self.push(n, Op::LeaveAtomic);
            }
            Kind::Conditional(g, yes, no) => {
                let test = self.push(n, Op::Test(*g, 0));
                self.lower(yes, in_repeat);
                let exit = self.push(n, Op::Jump(0));
                self.patch(test);
                self.lower(no, in_repeat);
                self.patch(exit);
            }
            Kind::Assert {
                negative,
                behind,
                width,
                body,
            } => {
                let entry = self.push(
                    n,
                    Op::Assert {
                        negative: *negative,
                        behind: behind.then_some(*width),
                        end: 0,
                    },
                );
                self.lower(body, in_repeat);
                self.push(n, Op::EndAssert);
                self.patch(entry);
            }
            Kind::Repeat {
                min,
                max,
                mode,
                body,
            } => {
                let single_unit = single_unit_repeat(body);
                let slot = self.counters;
                self.counters += 1;
                let entry = self.push(
                    n,
                    Op::Repeat {
                        single_unit,
                        slot,
                        min: *min,
                        max: *max,
                        mode: *mode,
                        end: 0,
                    },
                );
                // Outside a general repeat CPython restores only the mark
                // limit on branch, single-unit and lazy suffix retries.
                self.code[entry].keep_close = !in_repeat && (single_unit || *mode == Mode::Lazy);
                self.lower(
                    body,
                    in_repeat || (!single_unit && *mode != Mode::Possessive),
                );
                self.push(n, Op::Next(entry));
                self.patch(entry);
            }
        }
    }
}
// Packed searches can finish without any VM state when the entire
// pattern is a nonempty literal and an optional terminal single-atom run.
#[derive(Debug)]
pub(crate) struct ShortSearch {
    pub literal: [u8; 16],
    pub len: u8,
    pub minimum: u8,
}

impl ShortSearch {
    fn plan(code: &[Instruction]) -> Option<Self> {
        let mut literal = [0; 16];
        let mut n = 0;
        while let Op::Atom(Atom::Literal(u)) = code[n].op {
            *literal.get_mut(n)? = u.try_into().ok()?;
            n += 1;
        }
        if n == 0 {
            return None;
        }
        let extra = match code[n].op {
            Op::Accept => 0,
            Op::Repeat {
                single_unit: true,
                mode: Mode::Greedy | Mode::Possessive,
                min,
                end,
                ..
            } if end == n + 3
                && matches!(code[n + 1].op, Op::Atom(_))
                && matches!(code[end].op, Op::Accept) =>
            {
                min
            }
            _ => return None,
        };
        Some(Self {
            minimum: (n as u8).checked_add(extra.try_into().ok()?)?,
            literal,
            len: n as u8,
        })
    }
}

// A shorter greedy exit cannot help if it leaves an already-consumed
// character before a disjoint required literal. Inspect only straight-line
// closes. A lazy run must be immediately followed by the delimiter so
// that none of its skipped exits can modify captures or attempt a test.
fn forced_exit(code: &[Instruction], pc: usize) -> bool {
    let Op::Repeat {
        single_unit: true,
        mode: mode @ (Mode::Greedy | Mode::Lazy),
        end,
        ..
    } = code[pc].op
    else {
        return false;
    };
    if end != pc + 3 {
        return false;
    }
    let lazy = mode == Mode::Lazy;
    let mut tail = end;
    while !lazy && matches!(code[tail].op, Op::Close(_)) {
        tail += 1;
    }
    let want = match code[tail].op {
        Op::Accept => return !lazy,
        Op::Atom(Atom::Literal(v)) => v,
        _ => return false,
    };
    match &code[pc + 1].op {
        Op::Atom(Atom::Literal(u)) => *u != want,
        Op::Atom(Atom::Set(false, items)) => {
            matches!(items.as_slice(), [crate::parser::Item::Range(lo, hi)] if want < *lo || want > *hi)
        }
        _ => false,
    }
}

// An enclosing capture is safe to update just once when its entire
// repeat body is Open, one consuming atom, Close, then the loop back-edge.
pub(crate) fn captured_atom(code: &[Instruction], pc: usize, end: usize) -> bool {
    end == pc + 5
        && matches!(code[pc + 1].op, Op::Open(g) if matches!(code[pc + 3].op, Op::Close(h) if g == h))
        && matches!(
            code[pc + 2].op,
            Op::Atom(Atom::Literal(_) | Atom::Dot | Atom::Category(_) | Atom::Set(..))
        )
}

fn optional_tail(code: &[Instruction], pc: usize) -> bool {
    match code[pc].op {
        Op::Repeat {
            mode: Mode::Greedy,
            min: 0,
            max: Some(1),
            end,
            ..
        } => end + 1 == code.len() && captured_atom(code, pc, end),
        _ => false,
    }
}

// Prove the first path is sufficient at a given start. Only admit programs
// with no references, lookaround or branches. No re-execution on failure.
fn linear(code: &[Instruction]) -> bool {
    let mut pc = 0;
    loop {
        match code[pc].op {
            Op::Open(_)
            | Op::Close(_)
            | Op::Atom(Atom::Literal(_) | Atom::Dot | Atom::Category(_) | Atom::Set(..)) => pc += 1,
            Op::Repeat {
                end,
                mode: Mode::Greedy,
                single_unit: true,
                ..
            } if end == pc + 3 && matches!(code[pc + 1].op, Op::Atom(_)) => {
                if !code[pc].final_run {
                    // If the greedy run leaves input that an optional final
                    // atom can't consume, a shorter run only leaves more.
                    let mut after = end;
                    while matches!(code[after].op, Op::Close(_)) {
                        after += 1
                    }
                    if !optional_tail(code, after) {
                        return false;
                    }
                }
                pc = end;
            }
            Op::Repeat { .. } => return optional_tail(code, pc),
            Op::Accept => return true,
            _ => return false,
        }
    }
}

pub(crate) fn emit(tree: Tree, facts: Facts) -> Program {
    let mut p = Program {
        profile: tree.profile,
        bytes: tree.bytes,
        flags: tree.flags,
        groups: tree.groups,
        names: tree.names,
        facts,
        code: vec![],
        executable: false,
        linear: false,
        needs_scratch: false,
        short: None,
        counters: 0,
    };
    p.lower(&tree.root, false);
    p.push(&tree.root, Op::Accept);
    p.executable = p.code.iter().all(Instruction::supported);
    if p.executable {
        for pc in 0..p.code.len() {
            if forced_exit(&p.code, pc) {
                p.code[pc].final_run = true;
                if let Op::Repeat { mode, .. } = &mut p.code[pc].op {
                    *mode = Mode::Greedy;
                }
            }
        }
    }
    if p.executable && p.groups == 0 {
        p.short = ShortSearch::plan(&p.code);
    }
    // Reuse the existing thread-local choice and frame vectors for
    // capture-free searches that would otherwise allocate on every call.
    p.needs_scratch = p.groups == 0
        && p.code.iter().any(|i| match i.op {
            Op::Split(_) | Op::Assert { .. } | Op::EnterAtomic => true,
            Op::Repeat {
                mode, single_unit, ..
            } => !single_unit || (mode != Mode::Possessive && !i.final_run),
            _ => false,
        });
    p.linear = p.executable && (1..=32).contains(&p.groups) && linear(&p.code);
    debug_assert!(p.valid());
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{analysis, parser, Source};

    fn program(s: &[u8]) -> Program {
        let mut tree = parser::parse(
            Profile::for_python(3, 14).unwrap(),
            Source::Bytes(s),
            0,
            4300,
            &mut vec![],
        )
        .unwrap();
        let facts = analysis::analyze(&mut tree).unwrap();
        emit(tree, facts)
    }

    #[test]
    fn only_disjoint_lazy_exits_can_skip_retries() {
        for pattern in ["a*?b", "[a-c]{1,4}?d"] {
            let p = program(pattern.as_bytes());
            assert!(p.code[0].final_run);
            assert!(!p.needs_scratch);
        }
        for pattern in ["a*?a", "[a-c]*?b", "a*?(?=b)b", "a*?", "a*?(b)"] {
            let p = program(pattern.as_bytes());
            assert!(!p.code[0].final_run);
            assert!(matches!(
                p.code[0].op,
                Op::Repeat {
                    mode: Mode::Lazy,
                    ..
                }
            ));
        }
    }

    #[test]
    fn only_factor_distinct_literal_endings() {
        let p = program(b"abc|abd|abe");
        assert!(matches!(p.code[2].op, Op::Atom(Atom::Set(false, _))));
        assert!(!p.needs_scratch);
        for pattern in ["a|ab", "ab|ab", "aa|bb", "ab|a(b)", "ab|a(?i:c)"] {
            let p = program(pattern.as_bytes());
            assert!(matches!(p.code[0].op, Op::Split(_)), "{pattern}");
        }
        assert!(program(b"(?:ab)+").needs_scratch);
    }

    #[test]
    fn ordered_branches_and_commit() {
        let mut p = program(b"(?>a|ab)c");
        assert!(matches!(p.code[0].op, Op::EnterAtomic));
        assert!(matches!(p.code[1].op, Op::Split(4)));
        assert!(matches!(p.code[3].op, Op::Jump(6)));
        assert!(matches!(p.code[6].op, Op::LeaveAtomic));
        assert!(p.valid());
        p.code[3].op = Op::Jump(p.code.len());
        assert!(!p.valid());
    }

    #[test]
    fn scoped_metadata_and_counters() {
        let p = program(b"(?i:a)b+?c++");
        assert_eq!(p.code[0].flags, 2);
        assert_eq!(p.code[1].flags, 0);
        assert_eq!(p.code[1].span, 6..9);
        assert!(matches!(
            p.code[1].op,
            Op::Repeat {
                slot: 0,
                min: 1,
                max: None,
                mode: Mode::Lazy,
                end: 4,
                single_unit: true,
            }
        ));
        assert!(matches!(
            p.code[4].op,
            Op::Repeat {
                slot: 1,
                mode: Mode::Possessive,
                ..
            }
        ));
        assert_eq!(p.counter_slots(), 2);
    }

    #[test]
    fn assertions_and_conditional() {
        let p = program(br"(?P<id>ab)(?<=\1)(?(1)c|d)");
        assert!(matches!(
            p.code[4].op,
            Op::Assert {
                negative: false,
                behind: Some(2),
                end: 7
            }
        ));
        assert!(matches!(p.code[7].op, Op::Test(1, 10)));
        assert!(p.valid());
    }
}
