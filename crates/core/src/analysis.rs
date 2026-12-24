use crate::{
    parser::{Atom, Kind, Mode, Node, Tree, I, TEMPLATE},
    CompileError, ErrorKind,
};

/// Bounds are ordered so branch ranges can use min and max directly.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Bound {
    Exact(u64),
    Overflow,
    Unbounded,
}
use Bound::*;
impl Bound {
    fn plus(self, other: Self) -> Self {
        match (self, other) {
            (Exact(a), Exact(b)) => a.checked_add(b).map_or(Overflow, Exact),
            _ => self.max(other),
        }
    }
    fn times(self, count: Option<u32>) -> Self {
        match (self, count) {
            (Exact(0), _) | (_, Some(0)) => Exact(0),
            (_, None) => Unbounded,
            (Exact(n), Some(k)) => n.checked_mul(k.into()).map_or(Overflow, Exact),
            _ => self,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Width {
    pub min: Bound,
    pub max: Bound,
}
impl Width {
    fn exact(n: u64) -> Self {
        Self {
            min: Exact(n),
            max: Exact(n),
        }
    }
    fn union(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }
    pub fn nullable(self) -> bool {
        self.min == Exact(0)
    }
}

// A prefix is a search hint. Never grow it by expanding a repeat.
const PREFIX_LIMIT: usize = 128;
#[derive(Debug)]
pub(crate) struct Facts {
    pub width: Width,
    pub prefix: Vec<u32>,
    complete: bool,
}
impl Facts {
    fn new(width: Width) -> Self {
        Self {
            width,
            prefix: vec![],
            complete: width == Width::exact(0),
        }
    }
    fn branch(&mut self, b: Self) {
        self.width = self.width.union(b.width);
        self.complete &= b.complete && self.prefix == b.prefix;
        let same = self
            .prefix
            .iter()
            .zip(b.prefix)
            .take_while(|(x, y)| **x == *y)
            .count();
        self.prefix.truncate(same);
    }
}

pub(crate) fn analyze(tree: &mut Tree) -> Result<Facts, CompileError> {
    let mut groups = vec![Width::exact(0); tree.groups as usize + 1];
    visit(&mut tree.root, &mut groups, tree.profile)
}
fn visit(
    node: &mut Node,
    groups: &mut [Width],
    profile: crate::Profile,
) -> Result<Facts, CompileError> {
    let mut child = |n: &mut Node| visit(n, groups, profile);
    let zero = || Facts::new(Width::exact(0));
    Ok(match &mut node.kind {
        Kind::Atom(Atom::Anchor(_)) => zero(),
        Kind::Atom(Atom::Ref(n)) => Facts::new(groups[*n as usize]),
        Kind::Atom(Atom::Literal(v)) if node.flags & I == 0 => Facts {
            width: Width::exact(1),
            prefix: vec![*v],
            complete: true,
        },
        Kind::Atom(_) => Facts::new(Width::exact(1)),
        Kind::Group(id, body) => {
            let facts = child(body)?;
            if let Some(n) = id {
                groups[*n as usize] = facts.width;
            }
            facts
        }
        Kind::Atomic(body) => child(body)?,
        Kind::Assert {
            behind,
            width,
            body,
            ..
        } => {
            let w = child(body)?.width;
            if *behind {
                if w.min > Exact(profile.lookbehind_limit()) {
                    return Err(CompileError::new(
                        ErrorKind::Syntax,
                        "looks too much behind",
                    ));
                }
                if w.min != w.max {
                    return Err(CompileError::new(
                        ErrorKind::Syntax,
                        "look-behind requires fixed-width pattern",
                    ));
                }
                if let Exact(n) = w.min {
                    *width = n as u32;
                }
            }
            zero()
        }
        Kind::Seq(nodes) => {
            let mut acc = zero();
            for n in nodes {
                let b = child(n)?;
                acc.width.min = acc.width.min.plus(b.width.min);
                acc.width.max = acc.width.max.plus(b.width.max);
                if acc.complete {
                    let room = PREFIX_LIMIT - acc.prefix.len();
                    acc.complete = b.complete && b.prefix.len() <= room;
                    acc.prefix.extend(b.prefix.into_iter().take(room));
                }
            }
            acc
        }
        Kind::Alt(nodes) => {
            let mut acc = child(&mut nodes[0])?;
            for n in &mut nodes[1..] {
                acc.branch(child(n)?);
            }
            acc
        }
        Kind::Conditional(_, yes, no) => {
            let mut acc = child(yes)?;
            acc.branch(child(no)?);
            acc
        }
        Kind::Repeat {
            body,
            min,
            max,
            mode,
        } => {
            if profile.template_flag() && node.flags & TEMPLATE != 0 {
                let op = match mode {
                    Mode::Greedy => "MAX_REPEAT",
                    Mode::Lazy => "MIN_REPEAT",
                    Mode::Possessive => "POSSESSIVE_REPEAT",
                };
                return Err(CompileError::new(
                    ErrorKind::Syntax,
                    format!("internal: unsupported template operator {op}"),
                ));
            }
            let sub = child(body)?;
            let mut facts = Facts::new(Width {
                min: sub.width.min.times(Some(*min)),
                max: sub.width.max.times(*max),
            });
            if *min > 0 {
                facts.prefix = sub.prefix;
                facts.complete |= sub.complete && *min == 1 && *max == Some(1);
            }
            facts
        }
    })
}
