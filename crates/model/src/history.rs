use crate::{Command, EditError, Project};
use std::mem::{discriminant, replace};

const LIMIT: usize = 500;

/// The current project plus undo and redo states.
#[derive(Default)]
pub struct History {
    project: Project,
    undo: Vec<Project>,
    redo: Vec<Project>,
    /// The last edit, while a drag of the same control is still in progress.
    gesture: Option<Command>,
}

impl History {
    pub fn new(project: Project) -> Self {
        Self { project, ..Default::default() }
    }
    pub fn project(&self) -> &Project {
        &self.project
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Applies an edit. With `gesture`, consecutive edits of one kind (a knob drag) undo as one.
    pub fn apply(&mut self, command: Command, gesture: bool) -> Result<(), EditError> {
        let mut next = self.project.clone();
        next.apply(&command)?;
        let merge = gesture
            && self.gesture.as_ref().is_some_and(|g| discriminant(g) == discriminant(&command));
        let previous = replace(&mut self.project, next);
        if !merge {
            self.push(previous);
        }
        self.redo.clear();
        self.gesture = gesture.then_some(command);
        Ok(())
    }

    /// Swaps in a whole project, such as an earlier version, as one undoable step.
    pub fn replace(&mut self, project: Project) {
        let previous = replace(&mut self.project, project);
        self.push(previous);
        self.redo.clear();
        self.gesture = None;
    }

    fn push(&mut self, previous: Project) {
        if self.undo.len() == LIMIT {
            self.undo.remove(0);
        }
        self.undo.push(previous);
    }

    /// Call when a drag ends, so the next one is a separate undo step.
    pub fn end_gesture(&mut self) {
        self.gesture = None;
    }

    pub fn undo(&mut self) -> bool {
        self.gesture = None;
        let Some(p) = self.undo.pop() else { return false };
        self.redo.push(replace(&mut self.project, p));
        true
    }

    pub fn redo(&mut self) -> bool {
        self.gesture = None;
        let Some(p) = self.redo.pop() else { return false };
        self.undo.push(replace(&mut self.project, p));
        true
    }
}
