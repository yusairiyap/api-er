//! Undo and redo for a list. Each step remembers only the rows it changed, so undoing one
//! leaves alone what a script or another view changed in the meantime.

use std::time::{Duration, Instant};

const KEEP: usize = 200;
/// Keystrokes closer together than this are one step.
const TYPING: Duration = Duration::from_millis(900);

#[derive(Clone, Debug)]
struct Step<T> {
    at: usize,
    old: Vec<T>,
    new: Vec<T>,
}

impl<T: Clone + PartialEq> Step<T> {
    /// What differs between the two lists, or nothing.
    fn between(before: &[T], after: &[T]) -> Option<Self> {
        if before == after {
            return None;
        }
        let at = before.iter().zip(after).take_while(|(a, b)| a == b).count();
        let tail = before[at..].iter().rev().zip(after[at..].iter().rev()).take_while(|(a, b)| a == b);
        let tail = tail.count();
        Some(Self {
            at,
            old: before[at..before.len() - tail].to_vec(),
            new: after[at..after.len() - tail].to_vec(),
        })
    }

    fn flipped(self) -> Self {
        Self { at: self.at, old: self.new, new: self.old }
    }

    /// Put `old` back where `new` is now. False when those rows are gone.
    fn revert(&self, list: &mut Vec<T>) -> bool {
        let n = self.new.len();
        let here = |at: usize| list.get(at..at + n) == Some(&self.new[..]);
        let at = if n == 0 {
            Some(self.at.min(list.len()))
        } else if here(self.at) {
            Some(self.at)
        } else {
            (0..list.len()).find(|at| here(*at))
        };
        if let Some(at) = at {
            list.splice(at..at + n, self.old.iter().cloned());
        }
        at.is_some()
    }
}

#[derive(Debug)]
pub struct History<T> {
    undo: Vec<Step<T>>,
    redo: Vec<Step<T>>,
    /// How the list looked before the typing that is still going on.
    typing: Option<(Vec<T>, Instant)>,
}

impl<T> Default for History<T> {
    fn default() -> Self {
        Self { undo: vec![], redo: vec![], typing: None }
    }
}

impl<T: Clone + PartialEq> History<T> {
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// `typing` joins quick changes in a row into one step.
    pub fn record(&mut self, before: &[T], after: &[T], typing: bool) {
        if before == after {
            return;
        }
        self.redo.clear();
        let joined = self.typing.take().filter(|(_, at)| typing && at.elapsed() < TYPING);
        let start = match joined {
            Some((start, _)) => {
                self.undo.pop();
                start
            }
            None => before.to_vec(),
        };
        // Typed and taken back again is still a step, an empty one, so the next join has one to pop.
        let step = Step::between(&start, after).unwrap_or(Step { at: 0, old: vec![], new: vec![] });
        self.undo.push(step);
        if self.undo.len() > KEEP {
            self.undo.remove(0);
        }
        self.typing = typing.then(|| (start, Instant::now()));
    }

    /// Change `list` to how it was one step ago. False when there is nothing to undo.
    pub fn undo(&mut self, list: &mut Vec<T>) -> bool {
        Self::replay(&mut self.undo, &mut self.redo, &mut self.typing, list)
    }

    pub fn redo(&mut self, list: &mut Vec<T>) -> bool {
        Self::replay(&mut self.redo, &mut self.undo, &mut self.typing, list)
    }

    fn replay(
        from: &mut Vec<Step<T>>,
        to: &mut Vec<Step<T>>,
        typing: &mut Option<(Vec<T>, Instant)>,
        list: &mut Vec<T>,
    ) -> bool {
        *typing = None;
        while let Some(s) = from.pop() {
            // Steps whose rows are gone are skipped, so one press always does something visible.
            if s.old != s.new && s.revert(list) {
                to.push(s.flipped());
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Make a change the way a table does: report it, then keep it.
    fn change(
        h: &mut History<&'static str>,
        list: &mut Vec<&'static str>,
        to: &[&'static str],
        typing: bool,
    ) {
        h.record(list, to, typing);
        *list = to.to_vec();
    }

    #[test]
    fn deleted_rows_come_back_in_place() {
        let (mut h, mut l) = (History::default(), vec!["a", "b", "c"]);
        change(&mut h, &mut l, &["a", "c"], false);
        change(&mut h, &mut l, &["c"], false);
        assert!(h.undo(&mut l) && h.undo(&mut l) && !h.undo(&mut l));
        assert_eq!(l, ["a", "b", "c"]);
        assert!(h.redo(&mut l));
        assert_eq!(l, ["a", "c"]);
        change(&mut h, &mut l, &["a", "x"], false);
        assert!(!h.can_redo());
    }

    #[test]
    fn typing_is_one_step() {
        let (mut h, mut l) = (History::default(), vec!["a"]);
        for to in [["t"], ["to"], ["tok"]] {
            change(&mut h, &mut l, &to, true);
        }
        assert!(h.undo(&mut l));
        assert_eq!(l, ["a"]);
        assert!(!h.can_undo() && h.redo(&mut l));
        assert_eq!(l, ["tok"]);
    }

    #[test]
    fn changes_from_elsewhere_survive() {
        let (mut h, mut l) = (History::default(), vec!["a", "b", "c"]);
        change(&mut h, &mut l, &["a", "c"], false);
        // A script adds a row on top and changes one.
        l = vec!["new", "a2", "c"];
        assert!(h.undo(&mut l));
        assert_eq!(l, ["new", "b", "a2", "c"]);

        let (mut h, mut l) = (History::default(), vec!["a"]);
        change(&mut h, &mut l, &["b"], false);
        l = vec!["gone"];
        assert!(!h.undo(&mut l));
        assert_eq!(l, ["gone"]);
    }
}
