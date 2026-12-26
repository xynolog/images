//! What is recorded of a conversation: the commands that add to one, and the
//! uploads that bring it a message, or a text a model is given beside it.
//!
//! Whoever is to add to a conversation holds it, from before it looks at the
//! conversation until what it adds is recorded.

use crate::archivist::{Archivist, Refusal, display, read_as, recorded, text};
use crate::commands::sender;
use crate::content::{canonical, checksum, named_by};
use axum::body::Bytes;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::HashSet;
use xynolog::Held;
use xynolog::channels::{
    Channel, ConversationCallTools, ConversationEndRun, ConversationReturnTool,
    ConversationRunEnded, ConversationRunStarted, ConversationStartRun, ConversationToolReturned,
    ConversationToolsCalled, Empty, MarkConversationNamed, MarkNameConversation, YieldAddTurn,
    YieldCreated, YieldTurnAdded,
};
use xynolog::service_texts::{
    archivist_layout_chosen_files_given_text_path, archivist_layout_chosen_files_message_path,
    archivist_messages_refusals_answer_elsewhere, archivist_messages_refusals_id_taken,
    archivist_messages_refusals_not_a_given_text, archivist_messages_refusals_run_over,
    archivist_messages_refusals_shown_elsewhere,
};
use xynolog::types::{
    ContentFormat, ConversationCallToolsCommand, ConversationEndRunCommand, ConversationId,
    ConversationNamedPayload, ConversationReturnToolCommand, ConversationStartRunCommand,
    GivenTextKind, Instrument, MadeAs, MarkNameConversationCommand, OneOrMoreAgents,
    ResourceAtChecksum, ResourceCreatedPayload, ResourceId, RunEndedPayload, RunId,
    RunStartedPayload, ToolReturnedPayload, ToolsCalledPayload, TurnAddedPayload, TurnId,
    YieldAddTurnCommand,
};
use xynolog_archivist_record::agents::{Attribution, attribution, did_to_agent};
use xynolog_archivist_record::conversation::{Conversation, End, Entry, Run};
use xynolog_archivist_record::shard::shard_path;
use xynolog_archivist_record::{Object, RecordError};

/// `command`, as the type Protocol states a command on the channel `C` is.
fn sent_on<C: Channel>(command: &Object) -> Result<C::Payload, Refusal>
where
    C::Payload: Held + DeserializeOwned,
{
    xynolog::read_as(Value::Object(command.clone()))
        .map_err(|fault| Refusal::from(format!("{} is refused: {fault}", C::NAME)))
}

fn id_taken(kind: &str, id: &str) -> Refusal {
    archivist_messages_refusals_id_taken(kind, id).into()
}

fn run_over(id: &RunId) -> Refusal {
    archivist_messages_refusals_run_over(id).into()
}

/// The refusal of anything but a first turn for a conversation that has none.
fn begun(conversation: &Conversation) -> Result<(), Refusal> {
    match conversation.turns() {
        [] => Err(Refusal::conversation_not_found()),
        _ => Ok(()),
    }
}

/// The run `id` of a conversation that has begun.
fn run<'a>(conversation: &'a Conversation, id: &RunId) -> Result<&'a Run, Refusal> {
    begun(conversation)?;
    conversation
        .run(id)
        .ok_or_else(|| Refusal::run_not_found(id))
}

fn has_turn(conversation: &Conversation, id: &TurnId) -> Result<(), Refusal> {
    match conversation.turn(id) {
        Some(_) => Ok(()),
        None => Err(Refusal::turn_not_found(id)),
    }
}

/// Whether `turn` is the one `user` sent: the message `resource_id`, after
/// `prior`, as the answer of `run_id`.
fn is_the_turn(
    turn: &Entry<TurnAddedPayload>,
    user: &str,
    prior: Option<&TurnId>,
    resource_id: &ResourceId,
    run_id: Option<&RunId>,
) -> bool {
    turn.by.as_str() == user
        && turn.what.prior_turn_id.as_ref() == prior
        && turn.what.message.resource_id == *resource_id
        && turn.what.run_id.as_ref() == run_id
}

/// Refuse a turn that cannot come after `prior`, or cannot be the answer of the
/// run `run_id`.
fn refuse_misplaced(
    conversation: &Conversation,
    prior: Option<&TurnId>,
    run_id: Option<&RunId>,
) -> Result<(), Refusal> {
    if let Some(prior) = prior {
        has_turn(conversation, prior)?;
    }
    let Some(run_id) = run_id else {
        return Ok(());
    };
    let run = conversation
        .run(run_id)
        .ok_or_else(|| Refusal::run_not_found(run_id))?;
    if run.end.is_some() {
        return Err(run_over(run_id));
    }
    let answers = &run.started.what.answers_turn_id;
    if prior.is_some_and(|prior| conversation.is_on_the_way_back(answers, prior)) {
        return Ok(());
    }
    Err(archivist_messages_refusals_answer_elsewhere(answers, run_id).into())
}

impl Archivist {
    /// What `look` finds of the conversation `id`.
    pub fn look_at<T>(
        &self,
        id: &ConversationId,
        look: impl FnOnce(&Conversation) -> T,
    ) -> Result<T, Refusal> {
        tokio::task::block_in_place(|| {
            let mut record = self.record();
            Ok::<_, RecordError>(look(record.conversation(id)?))
        })
        .map_err(Refusal::from)
    }

    /// What the resource `id` was made as, and its display at the checksum it
    /// has. None for a resource that is not there or has no display.
    fn shown(
        &self,
        id: &ResourceId,
    ) -> Result<Option<(Option<MadeAs>, ResourceAtChecksum)>, Refusal> {
        let view = tokio::task::block_in_place(|| self.record().view(id))?;
        let Some(view) = view else {
            return Ok(None);
        };
        let checksum = display(&view).and_then(|display| text(display, "checksum"));
        let Some(checksum) = checksum else {
            return Ok(None);
        };
        let at_checksum = ResourceAtChecksum {
            resource_id: id.clone(),
            content_checksum: checksum.to_owned(),
        };
        Ok(Some((made_as(&view)?, at_checksum)))
    }
}

/// What the resource of `view` was made as, when it was made for a
/// conversation.
pub fn made_as(view: &Object) -> Result<Option<MadeAs>, Refusal> {
    view["resource"]
        .get("madeAs")
        .map(|made_as| read_as(made_as.clone(), "what a resource was made as"))
        .transpose()
}

/// `yield:add-turn`: add a turn whose message is a resource that is there.
pub async fn add_turn(archivist: &Archivist, command: &Object) -> Result<Empty, Refusal> {
    let user = sender(YieldAddTurn::NAME, command)?;
    let YieldAddTurnCommand {
        conversation_id,
        turn_id,
        prior_turn_id,
        resource_id,
        run_id,
        instrument,
        _user_id: _,
    } = sent_on::<YieldAddTurn>(command)?;
    let _alone = archivist.conversations.hold(&conversation_id).await;
    let is_recorded = archivist.look_at(&conversation_id, |conversation| {
        let (prior, run_id) = (prior_turn_id.as_ref(), run_id.as_ref());
        match conversation.turn(&turn_id) {
            None => Ok(false),
            Some(turn) if is_the_turn(turn, user, prior, &resource_id, run_id) => Ok(true),
            Some(_) => Err(id_taken("turn", &turn_id)),
        }
    })??;
    if is_recorded {
        return Ok(Empty {});
    }
    let Some((_, message)) = archivist.shown(&resource_id)? else {
        return Err(Refusal::message_not_found());
    };
    archivist.look_at(&conversation_id, |conversation| {
        refuse_misplaced(conversation, prior_turn_id.as_ref(), run_id.as_ref())
    })??;
    let payload = TurnAddedPayload {
        conversation_id,
        turn_id,
        prior_turn_id,
        message,
        run_id,
    };
    archivist.append(vec![recorded::<YieldTurnAdded>(
        None,
        user,
        instrument.as_deref(),
        &payload,
    )])?;
    Ok(Empty {})
}

/// `mark:name-conversation`: record what a conversation is called, unless it
/// is called that.
pub async fn name(archivist: &Archivist, command: &Object) -> Result<Empty, Refusal> {
    let user = sender(MarkNameConversation::NAME, command)?;
    let MarkNameConversationCommand {
        conversation_id,
        name,
        instrument,
        _user_id: _,
    } = sent_on::<MarkNameConversation>(command)?;
    let _alone = archivist.conversations.hold(&conversation_id).await;
    let is_called_that = archivist.look_at(&conversation_id, |conversation| {
        begun(conversation)?;
        Ok::<_, Refusal>(conversation.name.as_ref() == Some(&name))
    })??;
    if !is_called_that {
        let payload = ConversationNamedPayload {
            conversation_id,
            name,
        };
        archivist.append(vec![recorded::<MarkConversationNamed>(
            None,
            user,
            instrument.as_deref(),
            &payload,
        )])?;
    }
    Ok(Empty {})
}

/// `conversation:start-run`: record that a model is given the conversation to
/// answer one of its turns.
pub async fn start_run(archivist: &Archivist, command: &Object) -> Result<Empty, Refusal> {
    let user = sender(ConversationStartRun::NAME, command)?;
    let ConversationStartRunCommand {
        conversation_id,
        run_id,
        answers_turn_id,
        given_resource_ids,
        shown_from_turn_id,
        calls_shown_from_turn_id,
        instrument,
        _user_id: _,
    } = sent_on::<ConversationStartRun>(command)?;
    let _alone = archivist.conversations.hold(&conversation_id).await;
    let is_recorded = archivist.look_at(&conversation_id, |conversation| {
        begun(conversation)?;
        if let Some(run) = conversation.run(&run_id) {
            let started = &run.started.what;
            let given = started.given.iter().map(|given| &given.resource_id);
            let is_the_same = run.started.by.as_str() == user
                && started.answers_turn_id == answers_turn_id
                && given.eq(&given_resource_ids)
                && started.shown_from_turn_id == shown_from_turn_id
                && started.calls_shown_from_turn_id == calls_shown_from_turn_id;
            return is_the_same
                .then_some(true)
                .ok_or_else(|| id_taken("run", &run_id));
        }
        let shown_from = || {
            [&shown_from_turn_id]
                .into_iter()
                .chain(&calls_shown_from_turn_id)
        };
        has_turn(conversation, &answers_turn_id)?;
        for turn_id in shown_from() {
            has_turn(conversation, turn_id)?;
        }
        for turn_id in shown_from() {
            if !conversation.is_on_the_way_back(turn_id, &answers_turn_id) {
                let refusal =
                    archivist_messages_refusals_shown_elsewhere(turn_id, &answers_turn_id);
                return Err(refusal.into());
            }
        }
        Ok(false)
    })??;
    if is_recorded {
        return Ok(Empty {});
    }
    let mut given = Vec::with_capacity(given_resource_ids.len());
    for resource_id in &given_resource_ids {
        match archivist.shown(resource_id)? {
            Some((Some(MadeAs::Instructions | MadeAs::ToolDefinitions), text)) => given.push(text),
            Some((Some(MadeAs::Message) | None, _)) | None => {
                return Err(archivist_messages_refusals_not_a_given_text(resource_id).into());
            }
        }
    }
    let payload = RunStartedPayload {
        conversation_id,
        run_id,
        answers_turn_id,
        given,
        shown_from_turn_id,
        calls_shown_from_turn_id,
    };
    archivist.append(vec![recorded::<ConversationRunStarted>(
        None,
        user,
        instrument.as_deref(),
        &payload,
    )])?;
    Ok(Empty {})
}

/// `conversation:call-tools`: record the calls a model made at once.
pub async fn call_tools(archivist: &Archivist, command: &Object) -> Result<Empty, Refusal> {
    let user = sender(ConversationCallTools::NAME, command)?;
    let ConversationCallToolsCommand {
        conversation_id,
        run_id,
        said,
        calls,
        instrument,
        _user_id: _,
    } = sent_on::<ConversationCallTools>(command)?;
    let payload = ToolsCalledPayload {
        conversation_id,
        run_id,
        said,
        calls,
    };
    let (conversation_id, run_id) = (&payload.conversation_id, &payload.run_id);
    let _alone = archivist.conversations.hold(conversation_id).await;
    let (taken, is_over) = archivist.look_at(conversation_id, |conversation| {
        let run = run(conversation, run_id)?;
        let mut named = HashSet::new();
        let ids = payload.calls.iter().map(|call| &call.call_id);
        let taken = ids
            .into_iter()
            .find(|id| run.calls.contains_key(*id) || !named.insert(*id));
        Ok::<_, Refusal>((taken, run.end.is_some()))
    })??;
    if let Some(taken) = taken {
        // A number within a call's arguments is its value, however it is written.
        let sent = canonical(json!(payload));
        let steps =
            tokio::task::block_in_place(|| archivist.record().steps(conversation_id, run_id))?;
        let is_recorded = steps.into_iter().any(|step| {
            step.called.by.as_str() == user && canonical(json!(step.called.what)) == sent
        });
        return is_recorded
            .then_some(Empty {})
            .ok_or_else(|| id_taken("call", taken));
    }
    if is_over {
        return Err(run_over(run_id));
    }
    archivist.append(vec![recorded::<ConversationToolsCalled>(
        None,
        user,
        instrument.as_deref(),
        &payload,
    )])?;
    Ok(Empty {})
}

/// `conversation:return-tool`: record what became of a call.
pub async fn return_tool(archivist: &Archivist, command: &Object) -> Result<Empty, Refusal> {
    let user = sender(ConversationReturnTool::NAME, command)?;
    let ConversationReturnToolCommand {
        conversation_id,
        run_id,
        call_id,
        outcome,
        told,
        instrument,
        _user_id: _,
    } = sent_on::<ConversationReturnTool>(command)?;
    let payload = ToolReturnedPayload {
        conversation_id,
        run_id,
        call_id,
        outcome,
        told,
    };
    let (conversation_id, run_id) = (&payload.conversation_id, &payload.run_id);
    let _alone = archivist.conversations.hold(conversation_id).await;
    let has_result = archivist.look_at(conversation_id, |conversation| {
        let run = run(conversation, run_id)?;
        match (run.calls.get(&payload.call_id), &run.end) {
            (Some(true), _) => Ok(true),
            (_, Some(_)) => Err(run_over(run_id)),
            (None, None) => Err(Refusal::call_not_found(run_id, &payload.call_id)),
            (Some(false), None) => Ok(false),
        }
    })??;
    if has_result {
        let steps =
            tokio::task::block_in_place(|| archivist.record().steps(conversation_id, run_id))?;
        let is_recorded = steps
            .iter()
            .filter_map(|step| step.results.get(&payload.call_id))
            .any(|result| result.by.as_str() == user && result.what == payload);
        return is_recorded
            .then_some(Empty {})
            .ok_or_else(|| id_taken("call", &payload.call_id));
    }
    archivist.append(vec![recorded::<ConversationToolReturned>(
        None,
        user,
        instrument.as_deref(),
        &payload,
    )])?;
    Ok(Empty {})
}

/// `conversation:end-run`: record that a run ended without an answer.
pub async fn end_run(archivist: &Archivist, command: &Object) -> Result<Empty, Refusal> {
    let user = sender(ConversationEndRun::NAME, command)?;
    let ConversationEndRunCommand {
        conversation_id,
        run_id,
        outcome,
        reason,
        instrument,
        _user_id: _,
    } = sent_on::<ConversationEndRun>(command)?;
    let payload = RunEndedPayload {
        conversation_id,
        run_id,
        outcome,
        reason,
    };
    let _alone = archivist.conversations.hold(&payload.conversation_id).await;
    let is_recorded =
        archivist.look_at(&payload.conversation_id, |conversation| {
            match &run(conversation, &payload.run_id)?.end {
                None => Ok(false),
                Some(End::Unanswered(end)) if end.by.as_str() == user && end.what == payload => {
                    Ok(true)
                }
                Some(_) => Err(run_over(&payload.run_id)),
            }
        })??;
    if !is_recorded {
        archivist.append(vec![recorded::<ConversationRunEnded>(
            None,
            user,
            instrument.as_deref(),
            &payload,
        )])?;
    }
    Ok(Empty {})
}

/// A message somebody sent, and the turn it is.
pub struct Message {
    pub conversation_id: ConversationId,
    pub turn_id: TurnId,
    pub prior_turn_id: Option<TurnId>,
    pub run_id: Option<RunId>,
    pub name: String,
    pub format: ContentFormat,
    pub bytes: Bytes,
    pub instrument: Option<Vec<Instrument>>,
}

/// Why a message is not added.
#[derive(Debug)]
pub enum NotAdded {
    /// The conversation has another turn under its id.
    Another,
    /// The conversation cannot take the turn.
    Misplaced(Refusal),
    Failed(Refusal),
}

impl<E: Into<Refusal>> From<E> for NotAdded {
    fn from(error: E) -> NotAdded {
        NotAdded::Failed(error.into())
    }
}

/// Why a text is not kept.
#[derive(Debug)]
pub enum NotKept {
    MadeOtherwise(MadeAs),
    Failed(Refusal),
}

impl<E: Into<Refusal>> From<E> for NotKept {
    fn from(error: E) -> NotKept {
        NotKept::Failed(error.into())
    }
}

/// A file the Archivist makes a resource of for a conversation.
struct Made<'a> {
    resource_id: &'a ResourceId,
    /// Its place, under the root.
    path: String,
    name: String,
    format: ContentFormat,
    made_as: MadeAs,
    checksum: &'a str,
    bytes: &'a [u8],
}

impl Made<'_> {
    /// Store it at its place, and record the resource it is, made by `user`.
    /// The caller holds what its id is named by, and shares the working tree's
    /// files.
    async fn record(
        self,
        archivist: &Archivist,
        user: &str,
        instrument: Option<&[Instrument]>,
    ) -> Result<(), Refusal> {
        let uri = format!("file://{}", self.path);
        archivist
            .content
            .keep(&uri, self.bytes, self.checksum)
            .await?;
        let Attribution {
            creator,
            generator,
            was_attributed_to,
        } = attribution(user, user);
        let payload = ResourceCreatedPayload {
            name: self.name,
            format: self.format,
            content_checksum: self.checksum.to_owned(),
            content_byte_size: Some(self.bytes.len() as u64),
            entity_types: Some(Vec::new()),
            storage_uri: Some(uri),
            language: None,
            is_draft: Some(false),
            job_id: None,
            generated_from: None,
            generation_prompt: None,
            originated_from: None,
            made_as: Some(self.made_as),
            generator,
            creator,
            was_attributed_to: OneOrMoreAgents::List(was_attributed_to),
        };
        archivist.append(vec![recorded::<YieldCreated>(
            Some(self.resource_id),
            user,
            instrument,
            &payload,
        )])
    }
}

/// Have the file of the resource `view` is of be `bytes`, at the place the
/// record has it.
async fn put_right(
    archivist: &Archivist,
    view: &Object,
    bytes: &[u8],
    checksum: &str,
) -> Result<(), Refusal> {
    let shown = display(view).and_then(|display| text(display, "storageUri"));
    let uri = shown.ok_or("a resource made for a conversation is at no place")?;
    Ok(archivist.content.keep(uri, bytes, checksum).await?)
}

/// Store the message `user` sent, and add it to its conversation as the turn it
/// is. Sent again, it is stored where it is not there as it was, and nothing is
/// recorded twice.
pub async fn put_message(
    archivist: &Archivist,
    user: &str,
    message: Message,
) -> Result<ResourceId, NotAdded> {
    let Message {
        conversation_id,
        turn_id,
        prior_turn_id,
        run_id,
        name,
        format,
        bytes,
        instrument,
    } = message;
    let checksum = tokio::task::block_in_place(|| checksum(&bytes));
    let resource_id = named_by([conversation_id.as_str(), turn_id.as_str()]);
    let _alone = archivist.conversations.hold(&conversation_id).await;
    let _files = archivist.files.read().await;

    // The turn, as it was recorded, and its message, which a crash may have
    // left without its turn: this upload is to be the one that made each.
    let is_added = archivist.look_at(&conversation_id, |conversation| {
        let (prior, run_id) = (prior_turn_id.as_ref(), run_id.as_ref());
        match conversation.turn(&turn_id) {
            None => Ok(false),
            Some(turn)
                if is_the_turn(turn, user, prior, &resource_id, run_id)
                    && turn.what.message.content_checksum == checksum =>
            {
                Ok(true)
            }
            Some(_) => Err(NotAdded::Another),
        }
    })??;
    let view = tokio::task::block_in_place(|| archivist.record().view(&resource_id))?;
    if let Some(view) = &view {
        let (resource, shown) = (&view["resource"], display(view));
        let of_the_display = |member| shown.and_then(|display| text(display, member));
        let is_the_same = made_as(view)? == Some(MadeAs::Message)
            && resource["generator"] == json!(did_to_agent(user))
            && resource["name"] == json!(name)
            && of_the_display("mediaType") == Some(&format.0)
            && of_the_display("checksum") == Some(&checksum);
        if !is_the_same {
            return Err(NotAdded::Another);
        }
    }
    if !is_added {
        archivist
            .look_at(&conversation_id, |conversation| {
                refuse_misplaced(conversation, prior_turn_id.as_ref(), run_id.as_ref())
            })?
            .map_err(NotAdded::Misplaced)?;
    }

    match &view {
        Some(view) => put_right(archivist, view, &bytes, &checksum).await?,
        None => {
            let shard = shard_path(&conversation_id);
            let made = Made {
                path: archivist_layout_chosen_files_message_path(
                    &shard,
                    &conversation_id,
                    &resource_id,
                ),
                resource_id: &resource_id,
                name,
                format,
                made_as: MadeAs::Message,
                checksum: &checksum,
                bytes: &bytes,
            };
            made.record(archivist, user, instrument.as_deref()).await?;
        }
    }
    if !is_added {
        let payload = TurnAddedPayload {
            conversation_id,
            turn_id,
            prior_turn_id,
            message: ResourceAtChecksum {
                resource_id: resource_id.clone(),
                content_checksum: checksum,
            },
            run_id,
        };
        archivist.append(vec![recorded::<YieldTurnAdded>(
            None,
            user,
            instrument.as_deref(),
            &payload,
        )])?;
    }
    Ok(resource_id)
}

/// A text a model is given, as it is kept.
pub struct GivenText {
    kind: GivenTextKind,
    kept: Bytes,
}

/// Why what was sent is no text a model can be given as.
#[derive(Debug, PartialEq)]
pub enum NoText {
    /// It is empty, or is not UTF-8.
    Unread,
    /// Tool definitions that are not JSON.
    NotJson,
}

impl GivenText {
    /// `sent`, as a text of this `kind` is kept: instructions as they are, and
    /// tool definitions as canonical JSON, however they were spelled.
    pub fn of(kind: GivenTextKind, sent: Bytes) -> Result<GivenText, NoText> {
        let text = str::from_utf8(&sent).map_err(|_| NoText::Unread)?;
        if text.is_empty() {
            return Err(NoText::Unread);
        }
        let kept = match kind {
            GivenTextKind::Instructions => sent,
            GivenTextKind::ToolDefinitions => {
                let tools = serde_json::from_str(text).map_err(|_| NoText::NotJson)?;
                Bytes::from(canonical(tools))
            }
        };
        Ok(GivenText { kind, kept })
    }
}

/// Keep a text `user` sent, once, whoever sends it and however often.
pub async fn keep_given_text(
    archivist: &Archivist,
    user: &str,
    text: GivenText,
) -> Result<ResourceId, NotKept> {
    let GivenText { kind, kept } = text;
    let checksum = tokio::task::block_in_place(|| checksum(&kept));
    let resource_id = ResourceId::new(&checksum[..32])?;
    let (made_as_kind, name, format) = match kind {
        GivenTextKind::Instructions => (MadeAs::Instructions, "Instructions", "text/plain"),
        GivenTextKind::ToolDefinitions => (
            MadeAs::ToolDefinitions,
            "Tool definitions",
            "application/json",
        ),
    };
    let _resource = archivist.resources.hold(&resource_id).await;
    let _files = archivist.files.read().await;
    let view = tokio::task::block_in_place(|| archivist.record().view(&resource_id))?;
    let Some(view) = view else {
        let made = Made {
            path: archivist_layout_chosen_files_given_text_path(&checksum),
            resource_id: &resource_id,
            name: name.to_owned(),
            format: ContentFormat(format.to_owned()),
            made_as: made_as_kind,
            checksum: &checksum,
            bytes: &kept,
        };
        made.record(archivist, user, None).await?;
        return Ok(resource_id);
    };
    match made_as(&view)? {
        Some(held_as) if held_as == made_as_kind => {
            put_right(archivist, &view, &kept, &checksum).await?;
            Ok(resource_id)
        }
        Some(held_as) => Err(NotKept::MadeOtherwise(held_as)),
        None => Err(format!("the resource {resource_id} was not made as a given text").into()),
    }
}
