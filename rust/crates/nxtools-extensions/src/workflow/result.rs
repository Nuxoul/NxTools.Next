//! Explicit role results; search actions are declarations, never effects during calculation.
use super::{TextBinding, WorkflowErrorCode as Code};
use crate::{ExtensionEffect, ProviderItem};
use serde::{Deserialize, Serialize};

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkflowResultBinding {
    #[default]
    Action,
    NotHandled,
    Resolve {
        url: TextBinding,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handled: Option<super::ValueBinding>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file_name: Option<TextBinding>,
        /// None preserves inherited request context; Some replaces it as one unit.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context: Option<WorkflowRequestContext>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        valid_for_ms: Option<u64>,
    },
    Candidates {
        items: Vec<WorkflowCandidate>,
    },
}
impl WorkflowResultBinding {
    pub fn is_action(&self) -> bool {
        matches!(self, Self::Action)
    }
    pub fn bindings(&self) -> Vec<&TextBinding> {
        match self {
            Self::Resolve { url, file_name, .. } => {
                std::iter::once(url).chain(file_name.iter()).collect()
            }
            Self::Candidates { items } => items
                .iter()
                .flat_map(|item| {
                    std::iter::once(&item.title)
                        .chain(std::iter::once(&item.subtitle))
                        .chain(item.action.bindings())
                })
                .collect(),
            _ => Vec::new(),
        }
    }
    pub fn bindings_mut(&mut self) -> Vec<&mut TextBinding> {
        match self {
            Self::Resolve { url, file_name, .. } => {
                std::iter::once(url).chain(file_name.iter_mut()).collect()
            }
            Self::Candidates { items } => items
                .iter_mut()
                .flat_map(|item| {
                    std::iter::once(&mut item.title)
                        .chain(std::iter::once(&mut item.subtitle))
                        .chain(item.action.bindings_mut())
                })
                .collect(),
            _ => Vec::new(),
        }
    }
    pub fn value_bindings(&self) -> Vec<&super::ValueBinding> {
        match self {
            Self::Resolve { handled, .. } => handled.iter().collect(),
            Self::Candidates { items } => {
                items.iter().filter_map(|item| item.when.as_ref()).collect()
            }
            _ => Vec::new(),
        }
    }
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowHeader {
    pub name: String,
    pub value: String,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowRequestContext {
    pub headers: Vec<WorkflowHeader>,
    pub cookie: Option<String>,
    pub referrer: Option<String>,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowCandidate {
    pub id: String,
    pub title: TextBinding,
    pub subtitle: TextBinding,
    pub action: WorkflowCandidateAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<super::ValueBinding>,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkflowCandidateAction {
    Open {
        target: TextBinding,
    },
    Copy {
        text: TextBinding,
    },
    Program {
        executable: TextBinding,
        arguments: Vec<TextBinding>,
        working_directory: TextBinding,
    },
    Query {
        text: TextBinding,
    },
}
impl WorkflowCandidateAction {
    fn bindings(&self) -> Vec<&TextBinding> {
        match self {
            Self::Open { target } => vec![target],
            Self::Copy { text } | Self::Query { text } => vec![text],
            Self::Program {
                executable,
                arguments,
                working_directory,
            } => std::iter::once(executable)
                .chain(arguments)
                .chain(std::iter::once(working_directory))
                .collect(),
        }
    }
    fn bindings_mut(&mut self) -> Vec<&mut TextBinding> {
        match self {
            Self::Open { target } => vec![target],
            Self::Copy { text } | Self::Query { text } => vec![text],
            Self::Program {
                executable,
                arguments,
                working_directory,
            } => std::iter::once(executable)
                .chain(arguments)
                .chain(std::iter::once(working_directory))
                .collect(),
        }
    }
    pub(super) fn resolve(
        &self,
        text: &impl Fn(&TextBinding) -> Result<String, Code>,
    ) -> Result<ExtensionEffect, Code> {
        Ok(match self {
            Self::Open { target } => ExtensionEffect::Open {
                target: text(target)?,
            },
            Self::Copy { text: binding } => ExtensionEffect::Copy {
                text: text(binding)?,
            },
            Self::Query { text: binding } => ExtensionEffect::Query {
                text: text(binding)?,
            },
            Self::Program {
                executable,
                arguments,
                working_directory,
            } => ExtensionEffect::Program {
                executable: text(executable)?,
                arguments: arguments.iter().map(text).collect::<Result<_, _>>()?,
                working_directory: text(working_directory)?,
            },
        })
    }
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowResolvedRequest {
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<WorkflowRequestContext>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub valid_for_ms: Option<u64>,
}
#[derive(Clone, PartialEq, Eq)]
pub enum WorkflowOutcome {
    Action,
    NotHandled,
    Resolved(WorkflowResolvedRequest),
    Candidates(Vec<ProviderItem>),
}

pub(super) fn check_candidate(item: &ProviderItem) -> Result<(), Code> {
    // Match the existing ProviderItem/ExtensionEffect field limits; no second candidate wire type.
    if !crate::valid_id(&item.id)
        || !crate::valid_text(&item.title, 256)
        || item.subtitle.len() > 4096
    {
        return Err(Code::InvalidResult);
    }
    check_effect(&item.action)
}
pub(super) fn check_effect(effect: &ExtensionEffect) -> Result<(), Code> {
    let valid = match effect {
        ExtensionEffect::Open { target } => crate::valid_text(target, 32_768),
        ExtensionEffect::Copy { text } | ExtensionEffect::Query { text } => {
            text.len() <= 32_768 && !text.contains('\0')
        }
        ExtensionEffect::Program {
            executable,
            arguments,
            working_directory,
        } => {
            crate::valid_text(executable, 32_768)
                && arguments.len() <= 128
                && arguments
                    .iter()
                    .all(|arg| arg.len() <= 32_768 && !arg.contains('\0'))
                && working_directory.len() <= 32_768
                && !working_directory.contains('\0')
        }
        ExtensionEffect::Invoke { .. } => false,
    };
    if valid {
        Ok(())
    } else {
        Err(Code::InvalidResult)
    }
}
pub(super) fn check_resolved(result: &WorkflowResolvedRequest) -> Result<(), Code> {
    let parsed = url::Url::parse(&result.url).map_err(|_| Code::InvalidResult)?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(Code::InvalidResult);
    }
    if result.file_name.as_ref().is_some_and(|name| {
        name.trim().is_empty()
            || name.len() > 32_768
            || name.contains(['\0', '/', '\\', ':', '*', '?', '"', '<', '>', '|'])
            || matches!(name.as_str(), "." | "..")
    }) {
        return Err(Code::InvalidResult);
    }
    if serde_json::to_vec(result).map_or(true, |bytes| bytes.len() > super::MAX_TEXT_BYTES) {
        return Err(Code::TextTooLarge);
    }
    Ok(())
}
