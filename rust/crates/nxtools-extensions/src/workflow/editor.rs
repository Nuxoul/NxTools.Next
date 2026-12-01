//! Structural authoring commands. Dependency errors remain visible through the definition compiler.

use super::{
    MAX_STEPS, TextBinding, WorkflowDefinition, WorkflowErrorCode, WorkflowStep, WorkflowVariable,
    compile::validate_variables,
};
use std::collections::{HashMap, HashSet, VecDeque};
use uuid::Uuid;

pub const MAX_UNDO_EDITS: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WorkflowEditError {
    #[error("insertion position is outside the procedure")]
    InvalidIndex,
    #[error("step identity is duplicated")]
    DuplicateStepId,
    #[error("step no longer exists")]
    MissingStep,
    #[error("workflow exceeds the step limit")]
    TooManySteps,
    #[error("variable no longer exists")]
    MissingVariable,
    #[error("variable is referenced by a step")]
    ReferencedVariable,
    #[error("invalid variable: {0}")]
    InvalidVariable(WorkflowErrorCode),
}

/// In-memory step clipboard; keep one in the application rather than writing to the OS clipboard.
/// A successful first paste consumes the cut privilege, but the definitions remain reusable.
pub struct StepClipboard {
    steps: Vec<WorkflowStep>,
    cut_from: Option<Uuid>,
}

impl StepClipboard {
    pub fn steps(&self) -> &[WorkflowStep] {
        &self.steps
    }
}

#[derive(Clone)]
struct Snapshot {
    definition: WorkflowDefinition,
    selection: Vec<Uuid>,
}

pub struct WorkflowDraft {
    id: Uuid,
    revision: u64,
    current: Snapshot,
    undo: VecDeque<Snapshot>,
    redo: VecDeque<Snapshot>,
}

impl WorkflowDraft {
    pub fn new(definition: WorkflowDefinition) -> Self {
        Self {
            id: Uuid::new_v4(),
            revision: 0,
            current: Snapshot {
                definition,
                selection: Vec::new(),
            },
            undo: VecDeque::new(),
            redo: VecDeque::new(),
        }
    }

    pub fn definition(&self) -> &WorkflowDefinition {
        &self.current.definition
    }

    pub fn selection(&self) -> &[Uuid] {
        &self.current.selection
    }

    /// Increments for definition edits, including undo and redo, but not for selection changes.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn set_selection(&mut self, selection: Vec<Uuid>) {
        self.current.selection = self
            .definition()
            .steps
            .iter()
            .map(|step| step.id)
            .filter(|id| selection.contains(id))
            .collect();
    }

    /// Default insertion gap after the last selected row, or at the end with no selection.
    pub fn insertion_after_selection(&self) -> usize {
        let steps = &self.definition().steps;
        steps
            .iter()
            .rposition(|step| self.selection().contains(&step.id))
            .map_or(steps.len(), |index| index + 1)
    }

    pub fn insert(&mut self, index: usize, step: WorkflowStep) -> Result<(), WorkflowEditError> {
        self.check_insert(index, 1)?;
        if self
            .definition()
            .steps
            .iter()
            .any(|other| other.id == step.id)
        {
            return Err(WorkflowEditError::DuplicateStepId);
        }
        self.insert_steps(index, vec![step]);
        Ok(())
    }

    /// Replaces editable data for the stable ID; parameter validation uses the same compiler as Run.
    pub fn update(&mut self, step: WorkflowStep) -> Result<bool, WorkflowEditError> {
        let index = self
            .definition()
            .steps
            .iter()
            .position(|current| current.id == step.id)
            .ok_or(WorkflowEditError::MissingStep)?;
        if self.definition().steps[index] == step {
            return Ok(false);
        }
        let mut next = self.current.clone();
        next.definition.steps[index] = step;
        Ok(self.commit(next))
    }

    pub fn set_result(&mut self, result: super::WorkflowResultBinding) -> bool {
        let mut next = self.current.clone();
        next.definition.result = result;
        self.commit(next)
    }

    /// Inserts a new definition or updates the existing variable with the same stable ID.
    pub fn upsert_variable(
        &mut self,
        mut variable: WorkflowVariable,
    ) -> Result<bool, WorkflowEditError> {
        variable.name = variable.name.trim().to_owned();
        let index = self.variable_index(variable.id);
        if let Some(index) = index {
            let old = &self.definition().variables[index];
            if *old == variable {
                return Ok(false);
            }
            if old.default.value_type() != variable.default.value_type()
                && self.references_variable(variable.id)
            {
                return Err(WorkflowEditError::ReferencedVariable);
            }
        }
        let mut next = self.current.clone();
        if let Some(index) = index {
            next.definition.variables[index] = variable;
        } else {
            next.definition.variables.push(variable);
        }
        validate_variables(&next.definition.variables)
            .map_err(|(_, code)| WorkflowEditError::InvalidVariable(code))?;
        Ok(self.commit(next))
    }

    pub fn delete_variable(&mut self, id: Uuid) -> Result<bool, WorkflowEditError> {
        let index = self
            .variable_index(id)
            .ok_or(WorkflowEditError::MissingVariable)?;
        if self.references_variable(id) {
            return Err(WorkflowEditError::ReferencedVariable);
        }
        let mut next = self.current.clone();
        next.definition.variables.remove(index);
        Ok(self.commit(next))
    }

    /// `index` is the variable's position in the resulting list.
    pub fn move_variable(&mut self, id: Uuid, index: usize) -> Result<bool, WorkflowEditError> {
        if index >= self.definition().variables.len() {
            return Err(WorkflowEditError::InvalidIndex);
        }
        let current = self
            .variable_index(id)
            .ok_or(WorkflowEditError::MissingVariable)?;
        if current == index {
            return Ok(false);
        }
        let mut next = self.current.clone();
        let variable = next.definition.variables.remove(current);
        next.definition.variables.insert(index, variable);
        Ok(self.commit(next))
    }

    pub fn delete_selection(&mut self) -> bool {
        if self.selection().is_empty() {
            return false;
        }
        let mut next = self.current.clone();
        next.definition
            .steps
            .retain(|step| !self.selection().contains(&step.id));
        next.selection.clear();
        self.commit(next)
    }

    /// Mixed selections become disabled; a uniformly disabled selection is enabled.
    pub fn toggle_selection(&mut self) -> bool {
        let any_enabled = self.selected().any(|step| step.enabled);
        self.set_selection_enabled(!any_enabled)
    }

    pub fn set_selection_enabled(&mut self, enabled: bool) -> bool {
        if !self.selected().any(|step| step.enabled != enabled) {
            return false;
        }
        let mut next = self.current.clone();
        for step in &mut next.definition.steps {
            if self.selection().contains(&step.id) {
                step.enabled = enabled;
            }
        }
        self.commit(next)
    }

    /// `index` denotes a gap in the original list, before selected rows are removed.
    pub fn move_selection(&mut self, index: usize) -> Result<bool, WorkflowEditError> {
        if index > self.definition().steps.len() {
            return Err(WorkflowEditError::InvalidIndex);
        }
        if self.selection().is_empty() {
            return Ok(false);
        }
        let removed_before = self.definition().steps[..index]
            .iter()
            .filter(|step| self.selection().contains(&step.id))
            .count();
        let mut next = self.current.clone();
        let (block, mut others): (Vec<_>, Vec<_>) = next
            .definition
            .steps
            .into_iter()
            .partition(|step| self.selection().contains(&step.id));
        let adjusted = index - removed_before;
        others.splice(adjusted..adjusted, block);
        next.definition.steps = others;
        Ok(self.commit(next))
    }

    pub fn copy_selection(&self) -> Option<StepClipboard> {
        (!self.selection().is_empty()).then(|| StepClipboard {
            steps: self.selected().cloned().collect(),
            cut_from: None,
        })
    }

    pub fn cut_selection(&mut self) -> Option<StepClipboard> {
        let mut clipboard = self.copy_selection()?;
        clipboard.cut_from = Some(self.id);
        self.delete_selection();
        Some(clipboard)
    }

    /// Inserts at a procedure gap and selects the inserted IDs in their procedure order.
    pub fn paste(
        &mut self,
        index: usize,
        clipboard: &mut StepClipboard,
    ) -> Result<Vec<Uuid>, WorkflowEditError> {
        self.check_insert(index, clipboard.steps.len())?;
        let current_ids = self
            .definition()
            .steps
            .iter()
            .map(|step| step.id)
            .collect::<HashSet<_>>();
        let mut steps = clipboard.steps.clone();
        let preserve_ids = clipboard.cut_from == Some(self.id)
            && steps.iter().all(|step| !current_ids.contains(&step.id));
        if !preserve_ids {
            assign_fresh_ids(&mut steps, current_ids);
        }
        let ids = self.insert_steps(index, steps);
        clipboard.cut_from = None;
        Ok(ids)
    }

    pub fn duplicate_selection(&mut self) -> Result<Vec<Uuid>, WorkflowEditError> {
        let Some(mut clipboard) = self.copy_selection() else {
            return Ok(Vec::new());
        };
        self.paste(self.insertion_after_selection(), &mut clipboard)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(previous) = self.undo.pop_back() else {
            return false;
        };
        let current = std::mem::replace(&mut self.current, previous);
        push_bounded(&mut self.redo, current);
        self.revision += 1;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop_back() else {
            return false;
        };
        let current = std::mem::replace(&mut self.current, next);
        push_bounded(&mut self.undo, current);
        self.revision += 1;
        true
    }

    fn variable_index(&self, id: Uuid) -> Option<usize> {
        self.definition()
            .variables
            .iter()
            .position(|variable| variable.id == id)
    }

    fn references_variable(&self, id: Uuid) -> bool {
        if self.definition().result.value_bindings().iter().any(|binding| matches!(binding,super::ValueBinding::Variable {variable_id} if *variable_id==id)) { return true; }
        self.definition().result.bindings().iter().any(|binding| matches!(binding,TextBinding::Variable {variable_id} if *variable_id==id)) || self.definition().steps.iter().any(|step| {
            step.outputs.iter().any(|mapping| mapping.variable_id == id)
                || matches!(&step.action,super::WorkflowAction::BindVariable {variable_id,..} if *variable_id==id)
                || matches!(step.action.value_binding(),Some(super::ValueBinding::Variable {variable_id}) if *variable_id==id)
                || step.action.typed_variable().is_some_and(|(variable_id, _)| variable_id == id)
                || step.action.bindings().any(|(_, binding)| {
                    matches!(binding, TextBinding::Variable { variable_id } if *variable_id == id)
                })
        })
    }

    fn selected(&self) -> impl Iterator<Item = &WorkflowStep> {
        self.definition()
            .steps
            .iter()
            .filter(|step| self.selection().contains(&step.id))
    }

    fn check_insert(&self, index: usize, count: usize) -> Result<(), WorkflowEditError> {
        let len = self.definition().steps.len();
        if index > len {
            return Err(WorkflowEditError::InvalidIndex);
        }
        if len + count > MAX_STEPS {
            return Err(WorkflowEditError::TooManySteps);
        }
        Ok(())
    }

    fn insert_steps(&mut self, index: usize, steps: Vec<WorkflowStep>) -> Vec<Uuid> {
        let ids: Vec<_> = steps.iter().map(|step| step.id).collect();
        let mut next = self.current.clone();
        next.definition.steps.splice(index..index, steps);
        next.selection.clone_from(&ids);
        self.commit(next);
        ids
    }

    fn commit(&mut self, next: Snapshot) -> bool {
        if self.current.definition == next.definition {
            return false;
        }
        let previous = std::mem::replace(&mut self.current, next);
        push_bounded(&mut self.undo, previous);
        self.redo.clear();
        self.revision += 1;
        true
    }
}

fn push_bounded(history: &mut VecDeque<Snapshot>, snapshot: Snapshot) {
    if history.len() == MAX_UNDO_EDITS {
        history.pop_front();
    }
    history.push_back(snapshot);
}

fn assign_fresh_ids(steps: &mut [WorkflowStep], mut used: HashSet<Uuid>) {
    let mut remap = HashMap::with_capacity(steps.len());
    used.extend(steps.iter().map(|step| step.id));
    for step in &mut *steps {
        let next = loop {
            let id = Uuid::new_v4();
            if used.insert(id) {
                break id;
            }
        };
        remap.insert(step.id, next);
        step.id = next;
    }
    for step in steps {
        for binding in step.action.bindings_mut() {
            if let TextBinding::Step { step_id } | TextBinding::StepOutput { step_id, .. } = binding
                && let Some(new_id) = remap.get(step_id)
            {
                *step_id = *new_id;
            }
        }
        if let Some(super::ValueBinding::StepOutput { step_id, .. }) =
            step.action.value_binding_mut()
            && let Some(new_id) = remap.get(step_id)
        {
            *step_id = *new_id;
        }
    }
}
