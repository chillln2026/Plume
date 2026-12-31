use std::fmt::Debug;

use anyhow::Result;

/// Reversible editing command applied to a document or workbook `Target`.
pub trait Command<Target>: Debug {
    fn label(&self) -> &str;
    fn execute(&mut self, target: &mut Target) -> Result<()>;
    fn undo(&mut self, target: &mut Target) -> Result<()>;
}

/// Groups multiple sub-commands into a single atomic Undo/Redo transaction.
#[derive(Debug)]
pub struct BatchCommand<Target> {
    label: String,
    commands: Vec<Box<dyn Command<Target>>>,
}

impl<Target> BatchCommand<Target> {
    pub fn new(label: impl Into<String>, commands: Vec<Box<dyn Command<Target>>>) -> Self {
        Self {
            label: label.into(),
            commands,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }
}

impl<Target: Debug> Command<Target> for BatchCommand<Target> {
    fn label(&self) -> &str {
        &self.label
    }

    fn execute(&mut self, target: &mut Target) -> Result<()> {
        for cmd in &mut self.commands {
            cmd.execute(target)?;
        }
        Ok(())
    }

    fn undo(&mut self, target: &mut Target) -> Result<()> {
        for cmd in self.commands.iter_mut().rev() {
            cmd.undo(target)?;
        }
        Ok(())
    }
}

/// Bounded Undo/Redo history stack with clean/dirty tracking relative to the last save point.
#[derive(Debug)]
pub struct UndoStack<Target> {
    undo_stack: Vec<Box<dyn Command<Target>>>,
    redo_stack: Vec<Box<dyn Command<Target>>>,
    max_depth: usize,
    saved_revision: Option<usize>,
    revision_seq: Vec<usize>,
    next_rev: usize,
}

impl<Target> Default for UndoStack<Target> {
    fn default() -> Self {
        Self::new(500)
    }
}

impl<Target> UndoStack<Target> {
    pub fn new(max_depth: usize) -> Self {
        Self {
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            max_depth: max_depth.max(1),
            saved_revision: Some(0),
            revision_seq: vec![0],
            next_rev: 1,
        }
    }

    /// Executes `cmd` against `target` and records it on the undo stack.
    pub fn execute(&mut self, mut cmd: Box<dyn Command<Target>>, target: &mut Target) -> Result<()> {
        cmd.execute(target)?;
        self.push_executed(cmd);
        Ok(())
    }

    /// Records a command whose mutation has already been applied to `target`.
    pub fn push_executed(&mut self, cmd: Box<dyn Command<Target>>) {
        self.redo_stack.clear();
        self.undo_stack.push(cmd);
        let rev = self.next_rev;
        self.next_rev += 1;
        self.revision_seq.push(rev);

        if self.undo_stack.len() > self.max_depth {
            self.undo_stack.remove(0);
            let dropped_rev = self.revision_seq.remove(0);
            if self.saved_revision == Some(dropped_rev) {
                self.saved_revision = None;
            }
        }
    }

    pub fn undo(&mut self, target: &mut Target) -> Result<Option<String>> {
        let Some(mut cmd) = self.undo_stack.pop() else {
            return Ok(None);
        };
        let label = cmd.label().to_string();
        cmd.undo(target)?;
        self.revision_seq.pop();
        self.redo_stack.push(cmd);
        Ok(Some(label))
    }

    pub fn redo(&mut self, target: &mut Target) -> Result<Option<String>> {
        let Some(mut cmd) = self.redo_stack.pop() else {
            return Ok(None);
        };
        let label = cmd.label().to_string();
        cmd.execute(target)?;
        let rev = self.next_rev;
        self.next_rev += 1;
        self.revision_seq.push(rev);
        self.undo_stack.push(cmd);
        Ok(Some(label))
    }

    #[inline]
    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    #[inline]
    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo_stack.last().map(|c| c.label())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo_stack.last().map(|c| c.label())
    }

    pub fn current_revision(&self) -> usize {
        *self.revision_seq.last().unwrap_or(&0)
    }

    pub fn mark_saved(&mut self) {
        self.saved_revision = Some(self.current_revision());
    }

    pub fn is_dirty(&self) -> bool {
        self.saved_revision != Some(self.current_revision())
    }

    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.revision_seq.clear();
        self.revision_seq.push(0);
        self.saved_revision = Some(0);
        self.next_rev = 1;
    }
}
