//! Original finite password coordination; extract retries only a no-output preparation test.
use crate::{
    ArchiveError, OperationControl, Result,
    interaction::{InteractionPort, Prompt, PromptResponse, PromptTicket, SecretPassword},
    keyring::Keyring,
    worker::{WorkerFrame, WorkerRequest, write_frame},
    worker_job::Preparation,
    worker_metadata::MetadataCredit,
    worker_output::ReplyPort,
};
use nxtools_protocol::archive_password::ArchivePasswordMember;
use serde::{Deserialize, Serialize};
use std::{io::Write, sync::Arc};
use uuid::Uuid;
use zeroize::Zeroize;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PasswordReply {
    pub ticket: PromptTicket,
    pub password: Option<String>,
}
impl PasswordReply {
    pub fn response(mut self) -> Result<PromptResponse> {
        if self
            .password
            .as_ref()
            .is_some_and(|value| value.len() > 4096 || value.contains('\0'))
        {
            return Err(ArchiveError::UnsupportedOperation);
        }
        Ok(self
            .password
            .take()
            .map_or(PromptResponse::Cancel, |value| {
                PromptResponse::Password(SecretPassword::from_owned(value))
            }))
    }
}
impl Drop for PasswordReply {
    fn drop(&mut self) {
        if let Some(value) = &mut self.password {
            value.zeroize();
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PasswordState {
    pub state: String,
    pub attempt_id: Uuid,
    pub attempt: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<PromptTicket>,
    /// Private UI name of the member waiting for its password; absent for an encrypted listing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<ArchivePasswordMember>,
}
fn emit<W: Write>(
    output: &mut W,
    operation: Uuid,
    state: &str,
    attempt: u32,
    attempt_id: Uuid,
    error: Option<ArchiveError>,
    prompt: Option<(PromptTicket, Option<ArchivePasswordMember>)>,
) -> Result<()> {
    let (ticket, member) = prompt.map_or((None, None), |(ticket, member)| (Some(ticket), member));
    let mut frame = WorkerFrame::state(operation, "password_state");
    frame.password_state = Some(PasswordState {
        state: state.into(),
        attempt_id,
        attempt,
        error_code: error.map(|e| format!("{e:?}")),
        ticket,
        member,
    });
    write_frame(output, &frame).map_err(|_| ArchiveError::IoFailure)
}
pub(crate) fn execute<W: Write + Send>(
    request: &mut WorkerRequest,
    control: &OperationControl,
    output: &mut W,
    replies: ReplyPort,
    metadata: &MetadataCredit,
    interaction: &InteractionPort,
    source_lease: Option<&crate::worker::NativeReadLease>,
) -> Result<(u64, u64)> {
    // One original source acquisition/Job. Only the passwords change; all request intent stays.
    let mut password = request.password.take().map(SecretPassword::from_owned);
    let extracting = matches!(
        request.operation.as_str(),
        "extract" | "modify_zip" | "modify_7z"
    );
    if extracting {
        use std::io::Read as _;
        let mut signature = [0; 8];
        let count = std::fs::File::open(&request.path)?.read(&mut signature)?;
        if !(count >= 4
            && matches!(
                &signature[..4],
                b"PK\x03\x04" | b"PK\x05\x06" | b"ALZ\x01" | b"EGGA"
            )
            || count >= 6 && &signature[..6] == b"7z\xbc\xaf\x27\x1c"
            || count >= 7 && &signature[..7] == b"Rar!\x1a\x07\0"
            || count == 8 && &signature == b"Rar!\x1a\x07\x01\0")
        {
            if request.browser_entry.is_some() {
                return super::worker::execute_attempt(
                    request,
                    control,
                    output,
                    replies,
                    metadata,
                    interaction,
                    source_lease,
                );
            }
            return Err(ArchiveError::UnsupportedOperation);
        }
    }
    // A fresh read-only request cannot carry conflict/output/delete authority into preparation.
    let mut preparation = extracting.then(|| {
        let mut read = WorkerRequest::open(request.operation_id, request.path.clone());
        read.version = request.version;
        read.operation = "test".into();
        read.codepage = request.codepage;
        read.limits = request.limits;
        read.job_execution = request.job_execution;
        read.volume_paths = request.volume_paths.clone();
        if request.output_readmission.is_some()
            || request.browser_entry.is_some()
            || request
                .job_extract
                .as_ref()
                .is_some_and(|options| options.selection.is_some())
        {
            let original = crate::ResourceLimits::default();
            read.limits.max_entry_bytes = original.max_entry_bytes;
            read.limits.max_output_bytes = original.max_output_bytes;
        }
        // An edit re-reads its complete source, whatever members it changes.
        read.prepared = (request.operation == "extract").then(|| Preparation::of(request));
        read
    });
    // An edit encrypts new members with THE archive password, and a drag grant retains exactly one
    // proven secret. Only a plain read may combine several passwords.
    let keyring = (!matches!(request.operation.as_str(), "modify_zip" | "modify_7z")
        && request.browser_authorize.is_none())
    .then(|| Arc::new(Keyring::default()));
    if let Some(keyring) = &keyring
        && let Some(preset) = password.take()
    {
        keyring.offer(preset, None)?;
    }
    // Attempts are finite for the member that is currently stuck, not for the whole archive: an
    // answer that opened its member is progress, so the next locked member starts at one again.
    let mut stuck = None;
    let mut number = 1;
    loop {
        control.checkpoint()?;
        let attempt = control.attempt();
        emit(
            output,
            request.operation_id,
            "running",
            number,
            attempt.operation_id(),
            None,
            None,
        )?;
        let read = preparation.as_mut().unwrap_or(&mut *request);
        read.password = password.as_ref().map(|value| value.expose().to_owned());
        read.keyring = keyring.clone();
        let result = super::worker::execute_attempt(
            read,
            if read.browser_authorize.is_some()
                || read.read_contract.is_some()
                || read.job_execution == Some(true)
            {
                control
            } else {
                &attempt
            },
            output,
            replies.clone(),
            metadata,
            interaction,
            source_lease,
        );
        if let Some(mut value) = read.password.take() {
            value.zeroize();
        }
        let error = result.as_ref().err().copied();
        emit(
            output,
            request.operation_id,
            "attempt_finished",
            number,
            attempt.operation_id(),
            error,
            None,
        )?;
        match result {
            Ok(_) if extracting => {
                control.checkpoint()?;
                emit(
                    output,
                    request.operation_id,
                    if request.operation == "modify_zip" {
                        "modifying"
                    } else {
                        "extracting"
                    },
                    number,
                    control.operation_id(),
                    None,
                    None,
                )?;
                request.password = password.as_ref().map(|value| value.expose().to_owned());
                request.keyring = keyring;
                // Native output MUST retain the runner's original ID, never a preparation ID.
                let extracted = super::worker::execute_attempt(
                    request,
                    control,
                    output,
                    replies,
                    metadata,
                    interaction,
                    source_lease,
                );
                request.keyring = None;
                if let Some(mut value) = request.password.take() {
                    value.zeroize();
                }
                return extracted; // No extract error, cancellation or publication can restart preparation.
            }
            Err(error @ (ArchiveError::PasswordRequired | ArchiveError::WrongPassword)) => {
                let blocked = match &keyring {
                    Some(keyring) => keyring.blocked()?,
                    None => None,
                };
                let (key, member) =
                    blocked.map_or((None, None), |(key, member)| (Some(key), member));
                if key != stuck {
                    stuck = key;
                    number = 1;
                }
                if number >= 3 {
                    return Err(error);
                }
                drop(password.take());
                let response = interaction.request_notified(
                    Prompt::Password {
                        retry: error == ArchiveError::WrongPassword,
                    },
                    control,
                    |pending| {
                        emit(
                            output,
                            request.operation_id,
                            "awaiting_password",
                            number,
                            attempt.operation_id(),
                            Some(error),
                            Some((
                                pending.ticket,
                                member.as_deref().and_then(ArchivePasswordMember::new),
                            )),
                        )
                    },
                )?;
                let PromptResponse::Password(value) = response else {
                    return Err(ArchiveError::Cancelled);
                };
                match &keyring {
                    Some(keyring) => keyring.offer(value, key)?,
                    None => password = Some(value),
                }
                number += 1;
            }
            other => return other,
        }
    }
}
