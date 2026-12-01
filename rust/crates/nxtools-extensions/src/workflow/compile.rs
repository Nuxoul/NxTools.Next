use super::{
    Control, MAX_LIST_ITEMS, MAX_NOTIFICATION_TITLE_BYTES, MAX_STEPS, MAX_TEXT_BYTES,
    MAX_VARIABLE_NAME_BYTES, MAX_VARIABLES, PlannedStep, TextBinding, WORKFLOW_VERSION,
    WorkflowAction as Action, WorkflowActionKind as Kind, WorkflowDefinition, WorkflowError,
    WorkflowErrorCode as Code, WorkflowPlan, WorkflowStep, WorkflowValue, WorkflowValueType,
    WorkflowVariable, check_destination, check_size,
};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

const MAX_NESTING: usize = 8;
const MAX_REPEATS: u32 = 100;

type VariableTypes = HashMap<Uuid, WorkflowValueType>;

impl WorkflowDefinition {
    pub fn compile(&self) -> Result<WorkflowPlan, WorkflowError> {
        self.compile_for(super::WorkflowRole::ClipboardAction)
    }

    pub fn compile_for(&self, role: super::WorkflowRole) -> Result<WorkflowPlan, WorkflowError> {
        if self.version != WORKFLOW_VERSION {
            return Err(WorkflowError::new(
                Code::UnsupportedVersion,
                None,
                "version",
            ));
        }
        if self.steps.len() > MAX_STEPS {
            return Err(WorkflowError::new(Code::TooManySteps, None, "steps"));
        }
        let variable_types = validate_variables(&self.variables)
            .map_err(|(field, code)| WorkflowError::new(code, None, field))?;
        let mut indices = HashMap::with_capacity(self.steps.len());
        for (index, step) in self.steps.iter().enumerate() {
            if indices.insert(step.id, index).is_some() {
                return Err(WorkflowError::new(
                    Code::DuplicateStepId,
                    Some(step.id),
                    "id",
                ));
            }
        }
        let mut steps = Vec::with_capacity(self.steps.len());
        for (index, step) in self.steps.iter().enumerate() {
            let error = |field, code| WorkflowError::new(code, Some(step.id), field);
            let kind = step.action.kind();
            let mut planned = PlannedStep {
                id: step.id,
                kind,
                action: None,
                mappings: Vec::new(),
                control: Control::Next,
                post_delay_ms: step.post_delay_ms,
                failure_policy: step.failure_policy,
                encode_source: step.outputs.iter().any(|mapping| mapping.output==super::WorkflowOutput::UrlEncodedContent)
                    || self.steps.iter().filter(|consumer| consumer.enabled).flat_map(|consumer| consumer.action.bindings()).map(|(_,binding)| binding).chain(self.result.bindings()).any(|binding| matches!(binding,TextBinding::StepOutput {step_id,output:super::WorkflowOutput::UrlEncodedContent} if *step_id==step.id))
                    || self.steps.iter().filter(|consumer| consumer.enabled).filter_map(|consumer| consumer.action.value_binding()).any(|binding| matches!(binding,super::ValueBinding::StepOutput {step_id,output:super::WorkflowOutput::UrlEncodedContent} if *step_id==step.id)),
            };
            if !step.enabled {
                if kind.is_control() {
                    return Err(error("enabled", Code::DisabledControl));
                }
                steps.push(planned);
                continue;
            }
            validate_parameters(step)?;
            if !step.action.available_for(role) {
                return Err(error("action", Code::IncompatibleAction));
            }
            if kind.is_control() && step.failure_policy == super::FailurePolicy::Continue {
                return Err(error("failure_policy", Code::InvalidControl));
            }
            if let Some(binding) = step.action.value_binding() {
                let actual = validate_value_binding(self, binding, index, role, &variable_types)
                    .map_err(|code| error("binding", code))?;
                let expected = match &step.action {
                    Action::ReadClipboard { .. } => WorkflowValueType::Number,
                    Action::JoinValues { .. } => WorkflowValueType::TextList,
                    Action::IfValue { equals, .. } => equals.value_type(),
                    Action::BindVariable { variable_id, .. } => *variable_types
                        .get(variable_id)
                        .ok_or_else(|| error("variable_id", Code::MissingVariable))?,
                    _ => actual,
                };
                if actual != expected {
                    return Err(error("binding", Code::VariableTypeMismatch));
                }
            }
            if let Some((id, value_type)) = step.action.typed_variable() {
                check_variable(&variable_types, id, value_type)
                    .map_err(|code| error("variable_id", code))?;
            }
            for (field, binding) in step.action.bindings() {
                match binding {
                    TextBinding::Literal { value } => step
                        .action
                        .check_binding_text(value)
                        .map_err(|code| error(field, code))?,
                    TextBinding::Input => {}
                    TextBinding::Variable { variable_id } => {
                        check_variable(&variable_types, *variable_id, WorkflowValueType::Text)
                            .map_err(|code| error(field, code))?;
                    }
                    TextBinding::Context { field } => {
                        let schema = field
                            .schema(role)
                            .ok_or_else(|| error("context", Code::IncompatibleContext))?;
                        if schema.value_type != WorkflowValueType::Text {
                            return Err(error("binding", Code::VariableTypeMismatch));
                        }
                    }
                    TextBinding::StepOutput { step_id, output } => {
                        validate_output(self, *step_id, *output, index)
                            .map_err(|code| error(field, code))?;
                        if output.value_type() != WorkflowValueType::Text {
                            return Err(error(field, Code::VariableTypeMismatch));
                        }
                    }
                    TextBinding::Step { step_id } => {
                        let &slot = indices
                            .get(step_id)
                            .ok_or_else(|| error(field, Code::MissingProducer))?;
                        if slot >= index {
                            return Err(error(field, Code::ForwardProducer));
                        }
                        let producer = &self.steps[slot];
                        if !producer.enabled {
                            return Err(error(field, Code::DisabledProducer));
                        }
                        if !producer.action.yields_text() {
                            return Err(error(field, Code::NonTextProducer));
                        }
                    }
                }
            }
            if !step.outputs.is_empty() {
                let supported = step.action.outputs();
                let mut destinations = HashSet::new();
                let mut outputs = HashSet::new();
                for mapping in &step.outputs {
                    if !supported.contains(&mapping.output) {
                        return Err(error("outputs", Code::UnsupportedOutput));
                    }
                    if !destinations.insert(mapping.variable_id)
                        || !outputs.insert(mapping.output as u8)
                    {
                        return Err(error("outputs", Code::DuplicateOutputDestination));
                    }
                    check_variable(
                        &variable_types,
                        mapping.variable_id,
                        mapping.output.value_type(),
                    )
                    .map_err(|code| error("outputs", code))?;
                }
                planned.mappings.clone_from(&step.outputs);
            }
            planned.action = Some(step.action.clone());
            steps.push(planned);
        }
        link_controls(&mut steps)?;
        validate_result(self, role, &variable_types)?;
        Ok(WorkflowPlan {
            steps,
            role,
            result: self.result.clone(),
            variables: self
                .variables
                .iter()
                .map(|var| (var.id, var.default.clone()))
                .collect(),
        })
    }
}

pub(super) fn validate_variables(
    variables: &[WorkflowVariable],
) -> Result<VariableTypes, (&'static str, Code)> {
    if variables.len() > MAX_VARIABLES {
        return Err(("variables", Code::TooManyVariables));
    }
    let mut names = HashSet::new();
    let mut types = HashMap::with_capacity(variables.len());
    for variable in variables {
        let name = variable.name.trim();
        check_size(&variable.name, MAX_VARIABLE_NAME_BYTES)
            .map_err(|code| ("variable_name", code))?;
        if name.is_empty() {
            return Err(("variable_name", Code::BlankVariableName));
        }
        if !names.insert(name) {
            return Err(("variable_name", Code::DuplicateVariableName));
        }
        if types
            .insert(variable.id, variable.default.value_type())
            .is_some()
        {
            return Err(("variable_id", Code::DuplicateVariableId));
        }
        check_value(&variable.default).map_err(|code| ("default", code))?;
    }
    Ok(types)
}

pub(super) fn check_value(value: &WorkflowValue) -> Result<(), Code> {
    match value {
        WorkflowValue::Text(text) => check_size(text, MAX_TEXT_BYTES),
        WorkflowValue::TextList(items) => {
            if items.len() > MAX_LIST_ITEMS {
                return Err(Code::TooManyListItems);
            }
            let mut remaining = MAX_TEXT_BYTES;
            for item in items {
                remaining = remaining
                    .checked_sub(item.len())
                    .ok_or(Code::TextTooLarge)?;
            }
            Ok(())
        }
        WorkflowValue::Boolean(_) | WorkflowValue::Number(_) => Ok(()),
    }
}

fn check_variable(
    types: &VariableTypes,
    id: Uuid,
    expected: WorkflowValueType,
) -> Result<(), Code> {
    let actual = types.get(&id).ok_or(Code::MissingVariable)?;
    if *actual != expected {
        return Err(Code::VariableTypeMismatch);
    }
    Ok(())
}

fn validate_parameters(step: &WorkflowStep) -> Result<(), WorkflowError> {
    let error = |field, code| WorkflowError::new(code, Some(step.id), field);
    let size =
        |field, text: &str| check_size(text, MAX_TEXT_BYTES).map_err(|code| error(field, code));
    let nonempty = |field, text: &str, code| {
        if text.is_empty() {
            Err(error(field, code))
        } else {
            size(field, text)
        }
    };
    size("name", &step.name)?;
    size("comment", &step.comment)?;
    match &step.action {
        Action::Replace { find, replace, .. } => {
            nonempty("find", find, Code::EmptyFind)?;
            size("replace", replace)
        }
        Action::Find { find, .. } => nonempty("find", find, Code::EmptyFind),
        Action::Notify { title, .. } => check_destination(title, MAX_NOTIFICATION_TITLE_BYTES)
            .map_err(|code| error("title", code)),
        Action::Concat { separator, .. }
        | Action::Join { separator, .. }
        | Action::JoinValues { separator, .. } => size("separator", separator),
        Action::Split { separator, .. } => nonempty("separator", separator, Code::EmptySeparator),
        Action::Extract { start, end, .. } => {
            nonempty("start", start, Code::EmptyDelimiter)?;
            nonempty("end", end, Code::EmptyDelimiter)
        }
        Action::SetVariable { value, .. } => {
            check_value(value).map_err(|code| error("value", code))
        }
        Action::IfVariable { equals, .. } => {
            check_value(equals).map_err(|code| error("equals", code))
        }
        Action::IfValue { equals, .. } => check_value(equals).map_err(|code| error("equals", code)),
        Action::Program {
            arguments,
            working_directory,
            ..
        } => {
            if arguments.len() > 128
                || arguments
                    .iter()
                    .any(|arg| arg.len() > 32_768 || arg.contains('\0'))
                || working_directory.len() > 32_768
                || working_directory.contains('\0')
            {
                return Err(error("arguments", Code::InvalidResult));
            }
            Ok(())
        }
        Action::If { value, .. } => size("value", value),
        Action::Repeat { count } if !(1..=MAX_REPEATS).contains(count) => {
            Err(error("count", Code::InvalidRepeatCount))
        }
        _ => Ok(()),
    }
}

enum Block {
    If {
        start: usize,
        else_index: Option<usize>,
    },
    Repeat {
        start: usize,
    },
}

fn link_controls(steps: &mut [PlannedStep]) -> Result<(), WorkflowError> {
    let mut blocks = Vec::with_capacity(MAX_NESTING);
    for index in 0..steps.len() {
        let id = steps[index].id;
        let invalid = || WorkflowError::new(Code::InvalidControl, Some(id), "action");
        match steps[index].kind {
            kind @ (Kind::If | Kind::IfVariable | Kind::IfValue | Kind::Repeat) => {
                if blocks.len() == MAX_NESTING {
                    return Err(WorkflowError::new(Code::NestingLimit, Some(id), "action"));
                }
                blocks.push(if kind == Kind::Repeat {
                    Block::Repeat { start: index }
                } else {
                    Block::If {
                        start: index,
                        else_index: None,
                    }
                });
            }
            Kind::Else => match blocks.last_mut() {
                Some(Block::If { else_index, .. }) if else_index.is_none() => {
                    *else_index = Some(index)
                }
                _ => return Err(invalid()),
            },
            Kind::EndIf => {
                let Some(Block::If { start, else_index }) = blocks.pop() else {
                    return Err(invalid());
                };
                steps[start].control = Control::If {
                    alternative: else_index.unwrap_or(index),
                    has_else: else_index.is_some(),
                };
                if let Some(otherwise) = else_index {
                    steps[otherwise].control = Control::Else { end: index };
                }
            }
            Kind::EndRepeat => {
                let Some(Block::Repeat { start }) = blocks.pop() else {
                    return Err(invalid());
                };
                steps[index].control = Control::EndRepeat { start };
            }
            _ => {}
        }
    }
    if let Some(Block::If { start, .. } | Block::Repeat { start }) = blocks.pop() {
        return Err(WorkflowError::new(
            Code::InvalidControl,
            Some(steps[start].id),
            "action",
        ));
    }
    Ok(())
}

fn validate_output(
    definition: &WorkflowDefinition,
    id: Uuid,
    output: super::WorkflowOutput,
    index: usize,
) -> Result<(), Code> {
    let (slot, producer) = definition
        .steps
        .iter()
        .enumerate()
        .find(|(_, step)| step.id == id)
        .ok_or(Code::MissingProducer)?;
    if slot >= index {
        return Err(Code::ForwardProducer);
    }
    if !producer.enabled {
        return Err(Code::DisabledProducer);
    }
    if !producer.action.outputs().contains(&output) {
        return Err(Code::UnsupportedOutput);
    }
    Ok(())
}

fn validate_value_binding(
    definition: &WorkflowDefinition,
    binding: &super::ValueBinding,
    index: usize,
    role: super::WorkflowRole,
    variables: &VariableTypes,
) -> Result<WorkflowValueType, Code> {
    use super::ValueBinding as B;
    Ok(match binding {
        B::Literal { value } => {
            check_value(value)?;
            value.value_type()
        }
        B::Context { field } => {
            field
                .schema(role)
                .ok_or(Code::IncompatibleContext)?
                .value_type
        }
        B::Variable { variable_id } => *variables.get(variable_id).ok_or(Code::MissingVariable)?,
        B::StepOutput { step_id, output } => {
            validate_output(definition, *step_id, *output, index)?;
            output.value_type()
        }
    })
}

fn validate_result(
    definition: &WorkflowDefinition,
    role: super::WorkflowRole,
    variables: &VariableTypes,
) -> Result<(), WorkflowError> {
    use super::{WorkflowResultBinding as R, WorkflowRole as Role};
    let error = |code| WorkflowError::new(code, None, "result");
    let compatible = match &definition.result {
        R::Action => !role.calculates(),
        R::NotHandled | R::Resolve { .. } => role == Role::DownloadResolve,
        R::Candidates { items } => {
            let mut ids = HashSet::new();
            if items.len()>crate::MAX_ITEMS || items.iter().any(|item| !crate::valid_id(&item.id) || !ids.insert(&item.id) || matches!(&item.action,super::WorkflowCandidateAction::Program {arguments,..} if arguments.len()>128)) { return Err(error(Code::InvalidResult)); }
            matches!(role, Role::QuickLaunchCommand | Role::QuickLaunchProvider)
        }
    };
    if !compatible {
        return Err(error(Code::IncompatibleResult));
    }
    for binding in definition.result.value_bindings() {
        if validate_value_binding(definition, binding, definition.steps.len(), role, variables)
            .map_err(error)?
            != WorkflowValueType::Boolean
        {
            return Err(error(Code::VariableTypeMismatch));
        }
    }
    for binding in definition.result.bindings() {
        let value_type = match binding {
            TextBinding::Input => WorkflowValueType::Text,
            TextBinding::Literal { value } => {
                check_size(value, MAX_TEXT_BYTES).map_err(error)?;
                WorkflowValueType::Text
            }
            TextBinding::Step { step_id } => {
                validate_output(
                    definition,
                    *step_id,
                    super::WorkflowOutput::Content,
                    definition.steps.len(),
                )
                .map_err(error)?;
                WorkflowValueType::Text
            }
            TextBinding::StepOutput { step_id, output } => {
                validate_output(definition, *step_id, *output, definition.steps.len())
                    .map_err(error)?;
                output.value_type()
            }
            TextBinding::Context { field } => {
                field
                    .schema(role)
                    .ok_or_else(|| error(Code::IncompatibleContext))?
                    .value_type
            }
            TextBinding::Variable { variable_id } => *variables
                .get(variable_id)
                .ok_or_else(|| error(Code::MissingVariable))?,
        };
        if value_type != WorkflowValueType::Text {
            return Err(error(Code::VariableTypeMismatch));
        }
    }
    if serde_json::to_vec(&definition.result)
        .map_or(true, |bytes| bytes.len() > crate::MAX_MANIFEST_BYTES)
    {
        return Err(error(Code::TextTooLarge));
    }
    Ok(())
}
