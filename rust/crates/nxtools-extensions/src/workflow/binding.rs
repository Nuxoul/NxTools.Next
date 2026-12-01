use super::*;
pub(super) type FieldOutputs = BTreeMap<Uuid, BTreeMap<WorkflowOutput, WorkflowValue>>;
pub(super) fn value<'a>(
    binding: &'a ValueBinding,
    input: &'a WorkflowInput,
    outputs: &'a FieldOutputs,
    variables: &'a BTreeMap<Uuid, WorkflowValue>,
) -> Result<&'a WorkflowValue, WorkflowErrorCode> {
    use WorkflowErrorCode as C;
    match binding {
        ValueBinding::Literal { value } => Ok(value),
        ValueBinding::Context { field } => input.fields.get(field).ok_or(C::MissingContext),
        ValueBinding::StepOutput { step_id, output } => outputs
            .get(step_id)
            .ok_or(C::ProducerNotExecuted)?
            .get(output)
            .ok_or(C::MissingOutput),
        ValueBinding::Variable { variable_id } => {
            variables.get(variable_id).ok_or(C::MissingVariable)
        }
    }
}
pub(super) fn text<'a>(
    binding: &'a TextBinding,
    input: &'a WorkflowInput,
    outputs: &'a FieldOutputs,
    variables: &'a BTreeMap<Uuid, WorkflowValue>,
) -> Result<&'a str, WorkflowErrorCode> {
    use WorkflowErrorCode as C;
    let value = match binding {
        TextBinding::Literal { value } => return Ok(value),
        TextBinding::Input => return Ok(&input.text),
        TextBinding::Context { field } => input.fields.get(field).ok_or(C::MissingContext)?,
        TextBinding::Step { step_id } => outputs
            .get(step_id)
            .ok_or(C::ProducerNotExecuted)?
            .get(&WorkflowOutput::Content)
            .ok_or(C::MissingOutput)?,
        TextBinding::StepOutput { step_id, output } => outputs
            .get(step_id)
            .ok_or(C::ProducerNotExecuted)?
            .get(output)
            .ok_or(C::MissingOutput)?,
        TextBinding::Variable { variable_id } => {
            variables.get(variable_id).ok_or(C::MissingVariable)?
        }
    };
    match value {
        WorkflowValue::Text(value) => Ok(value),
        _ => Err(C::VariableTypeMismatch),
    }
}
pub(super) fn outcome(
    config: &WorkflowResultBinding,
    input: &WorkflowInput,
    outputs: &FieldOutputs,
    variables: &BTreeMap<Uuid, WorkflowValue>,
) -> Result<WorkflowOutcome, WorkflowErrorCode> {
    let remaining = std::cell::Cell::new(crate::invocation::MAX_FRAME_BYTES - 1024);
    let resolve = |binding: &TextBinding| {
        let value = text(binding, input, outputs, variables)?;
        remaining.set(
            remaining
                .get()
                .checked_sub(value.len())
                .ok_or(WorkflowErrorCode::TextTooLarge)?,
        );
        Ok(value.to_owned())
    };
    Ok(match config {
        WorkflowResultBinding::Action => WorkflowOutcome::Action,
        WorkflowResultBinding::NotHandled => WorkflowOutcome::NotHandled,
        WorkflowResultBinding::Resolve {
            handled,
            url,
            file_name,
            context,
            valid_for_ms,
        } => {
            if let Some(handled) = handled
                && !boolean(handled, input, outputs, variables)?
            {
                return Ok(WorkflowOutcome::NotHandled);
            }
            let result = WorkflowResolvedRequest {
                url: resolve(url)?,
                file_name: file_name.as_ref().map(resolve).transpose()?,
                context: context.clone(),
                valid_for_ms: *valid_for_ms,
            };
            result::check_resolved(&result)?;
            WorkflowOutcome::Resolved(result)
        }
        WorkflowResultBinding::Candidates { items } => {
            let mut resolved = Vec::with_capacity(items.len());
            for item in items {
                if let Some(condition) = &item.when
                    && !boolean(condition, input, outputs, variables)?
                {
                    continue;
                }
                let item = crate::ProviderItem {
                    id: item.id.clone(),
                    title: resolve(&item.title)?,
                    subtitle: resolve(&item.subtitle)?,
                    action: item.action.resolve(&resolve)?,
                };
                result::check_candidate(&item)?;
                resolved.push(item);
            }
            if serde_json::to_vec(&resolved).map_or(true, |bytes| {
                bytes.len() > crate::invocation::MAX_FRAME_BYTES - 1024
            }) {
                return Err(WorkflowErrorCode::TextTooLarge);
            }
            WorkflowOutcome::Candidates(resolved)
        }
    })
}
fn boolean(
    binding: &ValueBinding,
    input: &WorkflowInput,
    outputs: &FieldOutputs,
    variables: &BTreeMap<Uuid, WorkflowValue>,
) -> Result<bool, WorkflowErrorCode> {
    match value(binding, input, outputs, variables)? {
        WorkflowValue::Boolean(value) => Ok(*value),
        _ => Err(WorkflowErrorCode::VariableTypeMismatch),
    }
}
