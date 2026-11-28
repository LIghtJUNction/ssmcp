//! Linux-credential-backed registrations and bounded request forwarding.
mod access;
mod admission;
pub(crate) use admission::Transport;
mod allow;
mod attribution;
#[cfg(test)]
mod attribution_tests;
#[cfg(test)]
mod event_tests;
#[cfg(test)]
mod execution_group;
mod management;
mod messaging;
mod project_continuity;
mod relay_access;
pub use relay_access::RelayAccess;
pub(crate) mod session_io;
mod traffic;
pub(crate) mod wait_display;
pub(crate) mod worker_events;
use crate::{
    identity::{GitHubConfig, Identity, IdentityProviders},
    user_policy::{TrafficError, TrafficFailure, TrafficFailureState, TrafficOutcome},
    wire::{self, ClientInfo, Controller, Frame, Operation},
};
use futures_util::{StreamExt, stream::FuturesUnordered};
use serde_json::Value;
use std::{
    collections::HashMap,
    ffi::CStr,
    future::Future,
    io::{self, Read},
    pin::Pin,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::{
    io::BufReader,
    net::UnixStream,
    sync::{Notify, OnceCell, RwLock, Semaphore, mpsc, oneshot},
    time::{Instant, timeout},
};

const IO_TIMEOUT: Duration = Duration::from_secs(10);
fn request_timeout(operation: &Operation) -> Duration {
    match operation {
        Operation::CallTool { .. } => Duration::from_secs(910),
        Operation::ListTools { .. } => Duration::from_secs(120),
        _ => Duration::from_secs(10),
    }
}
type CallResult = std::result::Result<Value, String>;

struct Call {
    relay_maintenance: bool,
    operation: Operation,
    controller: Option<Controller>,
    attribution: Option<wire::ControlAttribution>,
    code_context: Option<wire::CodeContext>,
    openai_context: Option<wire::openai::OpenAiContext>,
    authorization: Option<Authorization>,
    binding: Option<crate::code_mode::RunBinding>,
    traffic_failure: TrafficFailureState,
    native_prompt_lookup_error: Option<Arc<AtomicBool>>,
    reply: oneshot::Sender<CallResult>,
}

struct PendingCall {
    reply: oneshot::Sender<CallResult>,
    deadline: Instant,
    reload: bool,
    authorization: Option<Authorization>,
    subject: Option<String>,
    binding: Option<crate::code_mode::RunBinding>,
    traffic_failure: TrafficFailureState,
    native_prompt_lookup_error: Option<Arc<AtomicBool>>,
}

// Rate-limit waits belong to a request, never to the shared device read loop.
// These futures live inside that loop and are dropped with the connection.
type BillingQueue<T> = FuturesUnordered<Pin<Box<dyn Future<Output = T> + Send>>>;
struct DispatchReady {
    id: u64,
    frame: Frame,
    call: PendingCall,
    run_id: Option<String>,
    charge: Result<(), String>,
}
struct ReplyReady {
    id: u64,
    call: PendingCall,
    result: CallResult,
    charge: Result<(), String>,
}
async fn charge_pending(
    broker: &Broker,
    session: &Session,
    id: u64,
    call: &mut PendingCall,
    uploaded: bool,
    bytes: usize,
) -> Result<(), String> {
    session.validate_binding(call.binding.as_ref())?;
    if call.authorization.as_ref().is_some_and(|auth| {
        !auth.is_live() || !auth.permits(session) || !broker.authorized_account(auth)
    }) {
        return Err(if uploaded {
            "session access was revoked; tool was not dispatched"
        } else {
            "session access was revoked; response withheld"
        }
        .into());
    }
    let Some(subject) = call.subject.clone() else {
        return Ok(());
    };
    let outcome = tokio::select! {
        biased;
        _ = call.reply.closed() => return Err("request was cancelled".into()),
        _ = tokio::time::sleep_until(call.deadline) => return Err(if uploaded {
            "traffic admission timed out; tool was not dispatched"
        } else {
            "result delivery timed out; this operation may have executed"
        }.into()),
        outcome = broker.charge_relay(&subject, uploaded, bytes) => outcome,
    };
    outcome.map_err(|error| {
        let failure = if uploaded {
            TrafficFailure::rejected_call(error, id)
        } else {
            TrafficFailure::rejected_reply(error, id)
        };
        call.traffic_failure
            .record(failure)
            .notice(&broker.public_url)
    })
}

pub const LOGIN_LIFETIME: u64 = 1800;
pub const IDENTITY_RESOURCE: &str = "mcp";

/// OAuth identity and connection ownership remain separate authorization paths.
#[derive(Clone)]
pub enum Authorization {
    Legacy { user: String, anchor: Weak<Session> },
    Identity(Identity),
}

impl Authorization {
    pub fn is_live(&self) -> bool {
        match self {
            Self::Legacy { anchor, .. } => {
                anchor.upgrade().is_some_and(|session| session.is_alive())
            }
            Self::Identity(_) => true,
        }
    }

    pub(crate) fn permits(&self, session: &Session) -> bool {
        match self {
            Self::Legacy { .. } => !session.identity_required && session.allowed().is_empty(),
            Self::Identity(identity) => session.allowed().iter().any(|allowed| {
                allowed.provider == identity.provider && allowed.subject == identity.subject
            }),
        }
    }
}

struct LoginCode {
    value: String,
    expires: Instant,
}

struct SessionTrafficFailure {
    undispatched: String,
    pending: String,
}

/// The validated static tool-source protocol of one authenticated connection.
#[derive(Clone)]
pub(crate) struct ToolSourceSupport {
    pub client_version: String,
    pub editable: bool,
}

pub struct Session {
    pub(crate) peer_ports: bool,
    pub(crate) peer_ports_auto: bool,
    pub(crate) collaboration: crate::collab::Hub,
    pub(crate) steering: crate::steering::Queue,
    pub(crate) events: Arc<crate::events::Hub>,
    thread_scope: OnceCell<bool>,
    tool_source_support: OnceCell<ToolSourceSupport>,
    chat_disabled: bool,
    tool_summary_advertised: AtomicBool,
    io_reply_advertised: AtomicBool,
    prompt_hooks_advertised: AtomicBool,
    pub(crate) prompt_interests: crate::http::prompt_hooks::ProbeInterest,
    thread_events_advertised: AtomicBool,
    login: Mutex<Option<LoginCode>>,
    // Membership may change, but grants always identify immutable provider subjects.
    allow: Mutex<Vec<Identity>>,
    identity_required: bool,
    locally_owned_peer: bool,
    info: ClientInfo,
    public_url: String,
    sender: mpsc::Sender<Call>,
    reports: mpsc::Sender<wire::CodeCompletion>,
    wait_display: Arc<wait_display::Hub>,
    slots: Semaphore,
    alive: AtomicBool,
    ssh_user: String,
    owner_subject: Option<String>,
    owner_identity: Option<Identity>,
    connected_at: u64,
    audit: Option<Arc<crate::history::AuditLog>>,
    disconnect: Notify,
    closed: AtomicBool,
    closed_notify: Notify,
    traffic_failure: Mutex<Option<SessionTrafficFailure>>,
}

impl Session {
    fn allowed(&self) -> std::sync::MutexGuard<'_, Vec<Identity>> {
        self.allow.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn connection_error(&self, dispatched: bool, fallback: &str) -> String {
        let failure = self
            .traffic_failure
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        match failure.as_ref() {
            Some(failure) if dispatched => failure.pending.clone(),
            Some(failure) => failure.undispatched.clone(),
            None => fallback.into(),
        }
    }

    pub fn client_id(&self) -> &str {
        &self.info.id
    }

    pub fn info(&self) -> ClientInfo {
        self.info.clone()
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    pub(crate) fn tool_summary_advertised(&self) -> bool {
        self.tool_summary_advertised.load(Ordering::Acquire)
    }

    pub(crate) fn chat_enabled(&self) -> bool {
        !self.chat_disabled
    }

    pub(crate) fn require_chat(&self) -> Result<(), String> {
        if self.chat_disabled {
            return Err(wire::CHAT_DISABLED.into());
        }
        Ok(())
    }

    pub(crate) fn prompt_hooks_advertised(&self) -> bool {
        self.prompt_hooks_advertised.load(Ordering::Acquire)
    }

    pub(crate) fn io_reply_advertised(&self) -> bool {
        self.chat_enabled() && self.io_reply_advertised.load(Ordering::Acquire)
    }

    pub(crate) fn thread_events_advertised(&self) -> bool {
        self.thread_events_advertised.load(Ordering::Acquire)
    }

    pub fn supports_controller(&self) -> bool {
        // Registration accepts only the current protocol, which includes attribution.
        true
    }

    /// Called only after the HTTP caller rechecks its current token and ACL.
    pub(crate) fn report_code_mode(&self, completion: wire::CodeCompletion) -> Result<(), String> {
        completion.validate()?;
        if !self.is_alive() {
            return Err("client cannot receive code audit completion".into());
        }
        self.reports
            .try_send(completion)
            .map_err(|_| "code audit completion queue unavailable".into())
    }

    #[cfg(test)]
    pub(crate) fn steering_command_for_test(
        &self,
        command: wire::SteeringCommand,
    ) -> Result<wire::SteeringSnapshot, String> {
        self.steering_command(command)
    }

    fn steering_command(
        &self,
        command: wire::SteeringCommand,
    ) -> Result<wire::SteeringSnapshot, String> {
        self.steering_command_for_display(command, false)
    }

    fn steering_command_for_display(
        &self,
        command: wire::SteeringCommand,
        activity: bool,
    ) -> Result<wire::SteeringSnapshot, String> {
        if !self.is_alive() {
            return Err("client connection is closed".into());
        }
        self.require_chat()?;
        let changed = !matches!(&command, wire::SteeringCommand::Snapshot {});
        let snapshot = self.steering.command(
            self.client_id(),
            self.collaboration.display_presence(activity)?,
            command,
        )?;
        if changed {
            self.publish_user_input_events(&snapshot, None);
        }
        Ok(snapshot)
    }

    async fn publish_repository_event(
        &self,
        broker: &Broker,
        registration: Option<&crate::device::Registration>,
        kind: &str,
        data: Value,
    ) -> Result<(), String> {
        if let Some(registration) = registration
            && !registration.is_live(broker).await
        {
            return Err("controlled client authorization expired or revoked".into());
        }
        // Both valid resource scopes use provider subjects from the local grant.
        // Journal reads still verify the original connection and the caller's ACL.
        for identity in self.allowed().iter() {
            if broker.user_policies.is_banned(&identity.subject) {
                continue;
            }
            let authorization = Authorization::Identity(identity.clone());
            let account_scope =
                (self.ssh_user != IDENTITY_RESOURCE).then_some(self.ssh_user.as_str());
            for resource in std::iter::once(IDENTITY_RESOURCE).chain(account_scope) {
                let owner = crate::bridge::owner(resource, &authorization)?;
                if self
                    .events
                    .observes_system_event(&owner, self.client_id(), kind)
                {
                    let _ = self.events.publish_system(
                        &owner,
                        self.client_id(),
                        None,
                        kind,
                        data.clone(),
                        (None, None),
                    );
                }
            }
        }
        Ok(())
    }

    /// The availability signal contains metadata only. Reading this signal
    /// never reserves, delivers, or acknowledges the underlying user message.
    fn publish_user_input_events(
        &self,
        snapshot: &wire::SteeringSnapshot,
        seed: Option<(&str, &str, &str)>,
    ) {
        let members = self.collaboration.native_members().unwrap_or_default();
        for message in &snapshot.messages {
            if message.state != wire::SteeringState::Queued {
                continue;
            }
            let mut recipients = std::collections::BTreeMap::<String, Vec<String>>::new();
            if let Some((owner, agent_id, _)) = seed {
                if message.target == "next" || message.target == agent_id {
                    self.collaboration.user_input_queued(
                        owner,
                        agent_id,
                        &message.id,
                        message.revision,
                    );
                    recipients
                        .entry(owner.into())
                        .or_default()
                        .push(format!("{}:{agent_id}", self.client_id()));
                }
            } else {
                for (owner, member) in &members {
                    if message.target == "next" || message.target == member.agent_id {
                        self.collaboration.user_input_queued(
                            owner,
                            &member.agent_id,
                            &message.id,
                            message.revision,
                        );
                        recipients.entry(owner.clone()).or_default().push(format!(
                            "{}:{}",
                            self.client_id(),
                            member.agent_id
                        ));
                    }
                }
            }
            for (owner, audience) in recipients {
                // The publisher key is already scoped by client_id. Hash the
                // variable identifiers so a valid long message/subscription ID
                // cannot exceed the journal's fixed deduplication-key limit.
                use sha2::{Digest, Sha256};
                let fingerprint = serde_json::to_vec(&(
                    message.id.as_str(),
                    message.revision,
                    seed.map(|(_, _, id)| id).unwrap_or("enqueue"),
                ))
                .unwrap_or_default();
                let key = format!("input_{}", crate::hex::encode(Sha256::digest(fingerprint)));
                let _ = self.events.publish_system(
                    &owner,
                    self.client_id(),
                    None,
                    "user.input_available",
                    serde_json::json!({"message_id":message.id,"revision":message.revision,
                        "target":message.target,"queue_revision":snapshot.revision,
                        "observation":if seed.is_some(){"queued_snapshot"}else{"queue_changed"}}),
                    (Some(audience), Some(&key)),
                );
            }
        }
    }

    pub(crate) fn seed_user_input_events(
        &self,
        owner: &str,
        agent_id: &str,
        subscription_id: &str,
    ) {
        if let Ok(snapshot) = self.steering_command(wire::SteeringCommand::Snapshot {}) {
            self.publish_user_input_events(&snapshot, Some((owner, agent_id, subscription_id)));
        }
    }

    /// A local login can discover peer sessions. Its participant may only own
    /// task receipts on the very connection that issued its OAuth grant.
    fn local_task_participant(&self, local_host: bool, call: &Call) -> Option<String> {
        if !local_host
            || !call.operation.uses_local_task_participant()
            || call.code_context.is_none()
        {
            return None;
        }
        let grant @ Authorization::Legacy { user, anchor } = call.authorization.as_ref()? else {
            return None;
        };
        let binding = call.binding.as_ref()?;
        let original = anchor.upgrade()?;
        if !std::ptr::eq(self, Arc::as_ptr(&original))
            || crate::bridge::owner(user, grant).ok()? != binding.owner
        {
            return None;
        }
        // validate_binding ran immediately before this frame is constructed
        // and runs again before a delayed dispatch is written.
        Some(binding.agent_id.clone())
    }

    /// A captured credential must remain valid across every dispatch/result wait.
    fn validate_binding(
        &self,
        binding: Option<&crate::code_mode::RunBinding>,
    ) -> Result<(), String> {
        if let Some(binding) = binding {
            self.collaboration
                .bind(&binding.owner, &binding.agent_id, &binding.token)
                .map_err(
                    |_| "thread_binding_invalid: registered participant is no longer active",
                )?;
        }
        Ok(())
    }

    /// Probe with the legacy-safe frame before adding optional scope metadata.
    /// The response comes from this authenticated connection, never from caller
    /// arguments or a controller display name.
    async fn supports_thread_scope(&self) -> Result<bool, String> {
        self.thread_scope
            .get_or_try_init(|| async {
                let _permit = self
                    .slots
                    .try_acquire()
                    .map_err(|_| "client busy; retry later")?;
                let (reply, response) = oneshot::channel();
                self.sender
                    .try_send(Call {
                        relay_maintenance: true,
                        operation: Operation::CallTool {
                            name: "ssmcp.client.capabilities".into(),
                            arguments: serde_json::json!({}),
                        },
                        controller: None,
                        attribution: None,
                        code_context: None,
                        openai_context: None,
                        authorization: None,
                        binding: None,
                        native_prompt_lookup_error: None,
                        traffic_failure: TrafficFailureState::default(),
                        reply,
                    })
                    .map_err(|_| "client disconnected or busy; scope probe was not dispatched")?;
                let result = timeout(Duration::from_secs(15), response)
                    .await
                    .map_err(|_| "thread scope capability probe timed out")?
                    .map_err(|_| "client disconnected during thread scope capability probe")?;
                let value = result?;
                if value["isError"].as_bool() == Some(true) {
                    return Err("thread scope capability query failed; retry the call".into());
                }
                let native = value.get("structuredContent").unwrap_or(&value);
                Ok(native["thread_scope"].as_u64() == Some(1))
            })
            .await
            .copied()
    }

    /// Coalesce successful protocol negotiation without caching errors or bundles.
    /// Each caller must still recheck its own authorization after waiting.
    pub(crate) async fn tool_source_support(
        &self,
        probe: impl Future<Output = Result<ToolSourceSupport, String>>,
    ) -> Result<ToolSourceSupport, String> {
        self.tool_source_support
            .get_or_try_init(|| probe)
            .await
            .cloned()
    }

    pub async fn call(&self, operation: Operation) -> CallResult {
        self.call_with_controller(operation, None).await
    }

    pub async fn call_with_controller(
        &self,
        operation: Operation,
        controller: Option<Controller>,
    ) -> CallResult {
        self.call_with_actor(operation, controller, None, true, None, None)
            .await
    }

    /// Recheck current membership even for a previously looked-up session handle.
    /// Audit attribution never uses controller metadata or the access allowlist.
    pub(crate) async fn call_with_authorization(
        &self,
        operation: Operation,
        controller: Option<Controller>,
        authorization: &Authorization,
    ) -> CallResult {
        let actor = match authorization {
            Authorization::Identity(identity) if crate::management::valid_identity(identity) => {
                Some(identity.subject.as_str())
            }
            _ => None,
        };
        self.call_with_actor(
            operation,
            controller,
            actor,
            true,
            Some(authorization),
            None,
        )
        .await
    }

    /// Freeze the exact caller before dispatching a request-correlated reply.
    /// A concurrent bind in the same JavaScript run cannot relabel its result.
    pub(crate) async fn call_with_bound_authorization(
        &self,
        operation: Operation,
        controller: Option<Controller>,
        authorization: &Authorization,
        binding: Option<crate::code_mode::RunBinding>,
    ) -> CallResult {
        let actor = match authorization {
            Authorization::Identity(identity) if crate::management::valid_identity(identity) => {
                Some(identity.subject.as_str())
            }
            _ => None,
        };
        self.call_with_actor(
            operation,
            controller,
            actor,
            true,
            Some(authorization),
            Some(binding),
        )
        .await
    }

    /// Internal handle teardown must proceed even if audit storage is unavailable.
    pub(crate) async fn call_cleanup(&self, operation: Operation) -> CallResult {
        self.call_with_actor(operation, None, None, false, None, None)
            .await
    }

    async fn call_with_actor(
        &self,
        operation: Operation,
        controller: Option<Controller>,
        actor_subject: Option<&str>,
        audit_required: bool,
        authorization: Option<&Authorization>,
        frozen_binding: Option<Option<crate::code_mode::RunBinding>>,
    ) -> CallResult {
        if authorization
            .is_some_and(|authorization| !authorization.is_live() || !authorization.permits(self))
        {
            return Err("session access was revoked; refresh the connected clients".into());
        }
        operation.validate()?;
        if let Operation::CallTool { name, .. } = &operation
            && wire::human_chat_tool(name)
        {
            self.require_chat()?;
        }
        let audit_run = crate::code_mode::AUDIT_RUN.try_with(Clone::clone).ok();
        // A later collab.bind in the same run must not reattribute this reply.
        let binding = frozen_binding.unwrap_or_else(|| {
            audit_run
                .as_ref()
                .and_then(|run| run.binding(self.client_id()))
        });
        let reply_agent = binding.as_ref().map(|binding| binding.agent_id.clone());
        let attribution = self.control_attribution(authorization, binding.as_ref())?;
        let controller =
            controller.or_else(|| audit_run.as_ref().and_then(|run| run.controller.clone()));
        if let Some(controller) = &controller {
            controller.validate()?;
        }
        let mut code_context = audit_run.as_ref().map(|run| (*run.context).clone());
        if let Some(binding) = binding.as_ref() {
            if attribution
                .as_ref()
                .is_some_and(|source| source.agent.is_some())
                && let Some(context) = &mut code_context
                && self.supports_thread_scope().await?
            {
                context.session_id = Some(self.client_id().into());
                context.thread_id = Some(binding.agent_id.clone());
            }
            // Capability discovery can wait. Keep the original binding and
            // recheck it, rather than relabelling this call with a later bind.
            self.validate_binding(Some(binding))?;
            if authorization.is_some_and(|auth| !auth.is_live() || !auth.permits(self)) {
                return Err("session access was revoked; tool was not dispatched".into());
            }
        }
        let openai_context = code_context
            .as_ref()
            .filter(|context| context.thread_id.is_some())
            .and_then(|_| audit_run.as_ref()?.openai_context.clone());
        let carries_source = code_context.is_some();
        if !self.alive.load(Ordering::Acquire) {
            return Err(self.connection_error(false, "client disconnected"));
        }
        let _permit = self
            .slots
            .try_acquire()
            .map_err(|_| "client busy; retry later")?;
        let duration = request_timeout(&operation);
        let catalog_query = matches!(&operation, Operation::ListTools { .. });
        let generated_input = matches!(&operation,
            Operation::CallTool { name, arguments }
            if name == "ssmcp.ui.message" && arguments["kind"] == "input");
        let audit_tool = match &operation {
            Operation::CallTool { name, .. } => Some(name.clone()),
            _ => None,
        };
        if audit_tool.is_some()
            && self
                .audit_call(
                    audit_tool.as_deref(),
                    actor_subject,
                    attribution.as_ref(),
                    code_context.as_ref().map(|context| context.run_id.as_str()),
                    crate::history::AuditOutcome::Pending,
                )
                .await
                .is_err()
            && audit_required
        {
            return Err("audit intent could not be saved; tool was not dispatched".into());
        }
        let call_traffic = TrafficFailureState::default();
        let mut lifecycle_activity = binding
            .as_ref()
            .map(|binding| {
                self.collaboration.prepare_native_activity(
                    &binding.owner,
                    &binding.agent_id,
                    &binding.token,
                    &operation,
                )
            })
            .transpose()?;
        if let Some(member) = &binding {
            self.prompt_interests.observe_operation(member, &operation);
        }
        let prompt_mutation = binding.as_ref().filter(|_| matches!(&operation,
            Operation::CallTool { name, arguments } if name == crate::http::prompt_hooks::TOOL
                && matches!(arguments["action"].as_str(), Some("schedule" | "pause" | "resume" | "cancel" | "ack"))));
        if let Some(member) = prompt_mutation {
            self.prompt_interests.dispatched(member);
        }
        let native_prompt_lookup_error = prompt_mutation.and_then(|_| match &operation {
            Operation::CallTool { arguments, .. } if arguments["action"] != "schedule" => {
                Some(Arc::new(AtomicBool::new(false)))
            }
            _ => None,
        });
        let (reply, response) = oneshot::channel();
        if self
            .sender
            .try_send(Call {
                relay_maintenance: !audit_required
                    && authorization.is_none()
                    && operation.is_relay_maintenance(),
                operation,
                controller,
                attribution: attribution.clone(),
                code_context,
                openai_context,
                authorization: authorization.cloned(),
                binding: binding.clone(),
                traffic_failure: call_traffic.clone(),
                native_prompt_lookup_error: native_prompt_lookup_error.clone(),
                reply,
            })
            .is_err()
        {
            if let Some(member) = prompt_mutation {
                self.prompt_interests.confirmed(member); // try_send rejected the call before dispatch.
            }
            if audit_tool.is_some() {
                let _ = self
                    .audit_call(
                        audit_tool.as_deref(),
                        actor_subject,
                        attribution.as_ref(),
                        audit_run.as_ref().map(|run| run.context.run_id.as_str()),
                        crate::history::AuditOutcome::Error,
                    )
                    .await;
            }
            return Err(self.connection_error(
                false,
                "client disconnected or busy; tool was not dispatched",
            ));
        }
        if carries_source && let Some(run) = audit_run.as_ref() {
            if generated_input {
                // Retain original dispatch attribution without arming human input
                // or question delivery for an agent-generated visible prompt.
                run.dispatched(self.client_id());
            } else {
                run.native_dispatched(self.client_id(), audit_tool.as_deref());
            }
        }
        if let Some(activity) = lifecycle_activity.as_mut() {
            activity.dispatched();
        }
        let started = std::time::Instant::now();
        let result = match timeout(duration, response).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(self.connection_error(true,
                "client disconnected after dispatch; outcome unknown. Preserve the original request. Recheck the old client_id with list for a unique verified project or signed-session successor. Verify the live control/pool link and rejoin with fresh credentials. Without a unique match, obtain a fresh /invite. Never replay the dispatched operation.")) ,
            Err(_) => Err("client request timed out; its outcome may be unknown".into()),
        };
        let mut result = if authorization
            .is_some_and(|authorization| !authorization.is_live() || !authorization.permits(self))
        {
            Err("session access was revoked; response withheld".into())
        } else if self.validate_binding(binding.as_ref()).is_err() {
            Err(
                "thread_binding_invalid: response withheld after participant expiry or departure"
                    .into(),
            )
        } else {
            result
        };
        // A dropped future or unconfirmed outcome leaves its generation in flight.
        if let Some(member) = prompt_mutation
            && (result
                .as_ref()
                .is_ok_and(crate::http::prompt_hooks::valid_native_receipt)
                || (result
                    .as_ref()
                    .is_err_and(|err| err == crate::runtime::time::UNKNOWN_PROMPT_TIMER)
                    && native_prompt_lookup_error
                        .as_ref()
                        .is_some_and(|proof| proof.load(Ordering::Relaxed))))
        {
            self.prompt_interests.confirmed(member);
        }
        // Capture only the actual authorized native receipt. Cancellation before
        // this boundary drops the guard and retains uncertain worker outcomes.
        if let Some(activity) = lifecycle_activity.take() {
            activity.finish(&result);
        }
        if audit_tool.is_some() {
            let outcome = if result
                .as_ref()
                .is_ok_and(|value| value.get("isError").and_then(Value::as_bool) != Some(true))
            {
                crate::history::AuditOutcome::Success
            } else {
                crate::history::AuditOutcome::Error
            };
            if self
                .audit_call(
                    audit_tool.as_deref(),
                    actor_subject,
                    attribution.as_ref(),
                    audit_run.as_ref().map(|run| run.context.run_id.as_str()),
                    outcome,
                )
                .await
                .is_err()
                && audit_required
            {
                // Native Frame::Reply errors are untrusted strings. Only the
                // server's transport state can supply an authoritative quota notice.
                let traffic_notice = call_traffic
                    .get()
                    .map(|failure| failure.notice(&self.public_url))
                    .or_else(|| {
                        self.traffic_failure
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .as_ref()
                            .map(|failure| failure.pending.clone())
                    });
                if let Some(notice) = traffic_notice {
                    return Err(format!(
                        "{notice}\nAudit completion could not be saved; inspect the operation state before retrying."
                    ));
                }
                return Err("tool may have executed; audit completion could not be saved; inspect its state before retrying".into());
            }
        }
        if catalog_query
            && let Ok(value) = &mut result
            && value["isError"] != true
            && let Some(tools) = value.get_mut("tools").and_then(Value::as_array_mut)
        {
            // Older clients may still advertise names this relay rejects.
            tools.retain(|tool| {
                tool["name"].as_str().is_none_or(|name| {
                    wire::retired_tool_error(name).is_none()
                        && (self.chat_enabled() || !wire::human_chat_tool(name))
                })
            });
        }
        if catalog_query
            && let Ok(value) = &result
            && value["isError"] != true
            && let Some(tools) = value.get("tools").and_then(Value::as_array)
        {
            if tools
                .iter()
                .any(|tool| tool["name"] == crate::client::interface::reply::TOOL)
            {
                self.io_reply_advertised.store(true, Ordering::Release);
            }
            if tools.iter().any(crate::http::prompt_hooks::advertises) {
                self.prompt_hooks_advertised.store(true, Ordering::Release);
            }
            if tools.iter().any(advertises_thread_events) {
                self.thread_events_advertised.store(true, Ordering::Release);
            }
        }
        if let Ok(value) = &result
            && value["isError"] != true
            && ((catalog_query
                && value
                    .get("tools")
                    .and_then(Value::as_array)
                    .is_some_and(|tools| {
                        tools
                            .iter()
                            .any(|tool| tool["name"] == crate::code_mode::tool_summaries::TOOL)
                    }))
                || (audit_tool.as_deref() == Some(crate::code_mode::tool_summaries::TOOL)
                    && crate::code_mode::tool_summaries::valid_native_receipt(value)))
        {
            self.tool_summary_advertised.store(true, Ordering::Release);
        }
        if audit_tool.as_deref() == Some(crate::http::prompt_hooks::TOOL)
            && result
                .as_ref()
                .is_ok_and(crate::http::prompt_hooks::valid_native_receipt)
        {
            self.prompt_hooks_advertised.store(true, Ordering::Release);
        }
        if let Some(run) = audit_run.as_ref() {
            run.native_tool_summary_reply(
                self.client_id(),
                reply_agent.as_deref(),
                audit_tool.as_deref(),
                &result,
            );
        }
        let timed_out = result.as_ref().is_err_and(|e| e.contains("timed out"));
        crate::observability::log(
            if result.is_err() { "warn" } else { "debug" },
            if timed_out { "timeout" } else { "proxy" },
            &[
                ("event", "native_call_complete".into()),
                ("client_id", self.client_id().into()),
                ("session_id", self.client_id().into()),
                ("duration_ms", started.elapsed().as_millis().to_string()),
                ("timeout_ms", duration.as_millis().to_string()),
                (
                    "outcome",
                    if timed_out {
                        "timeout"
                    } else if result.is_err() {
                        "error"
                    } else {
                        "ok"
                    }
                    .into(),
                ),
            ],
        );
        result
    }
}

#[cfg(test)]
pub(crate) struct TestAccountStore(std::path::PathBuf);
#[cfg(test)]
impl Drop for TestAccountStore {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub struct Broker {
    private_local_host: bool,
    pub(crate) local_chat_disabled: bool,
    pub public_url: String,
    pub bridges: Arc<crate::bridge::Bridges>,
    pub(crate) awaiting: crate::http::await_tool::Registry,
    pub(crate) events: Arc<crate::events::Hub>,
    pub(crate) event_subscriptions: crate::http::events_tool::Registry,
    pub(crate) worker_events: worker_events::Sources,
    project_continuity: project_continuity::Registry,
    native_messages: crate::messaging::Hub,
    pub(crate) session_io: session_io::Hub,
    pub oauth: crate::oauth::OAuth,
    pub identities: IdentityProviders,
    pub portal: crate::portal::Portal,
    pub(crate) relay_access: Option<RelayAccess>,
    pub(crate) relay_accounting: Option<crate::portal::relay_accounting::Accounting>,
    pub client_downloads: Option<crate::client_downloads::Publisher>,
    /// The foreground local host owns a private runner from the same binary.
    /// Remote servers keep their installed runner and existing runtime checks.
    pub(crate) code_mode_runner: Option<std::path::PathBuf>,
    management: Option<crate::management::State>,
    traffic_utc_offset_minutes: std::sync::atomic::AtomicI32,
    pub(crate) user_policies: Arc<crate::user_policy::UserPolicies>,
    pub(crate) user_policy_updates: tokio::sync::Mutex<()>,
    sessions: RwLock<HashMap<String, HashMap<String, Arc<Session>>>>,
    admission: Arc<admission::Admission>,
    pub(crate) device_routes: crate::device::routing::Hub,
}

impl Broker {
    pub fn new(public_url: String) -> Self {
        Self::with_oauth_config(public_url, crate::oauth::OAuthConfig::default())
            .expect("valid default OAuth lifetimes")
    }

    pub fn with_oauth_config(
        public_url: String,
        config: crate::oauth::OAuthConfig,
    ) -> crate::Result<Self> {
        Self::with_identity_config(public_url, config, None)
    }

    pub fn with_identity_config(
        public_url: String,
        config: crate::oauth::OAuthConfig,
        github: Option<GitHubConfig>,
    ) -> crate::Result<Self> {
        let oauth = crate::oauth::OAuth::with_config(public_url.clone(), config)?;
        let identities = IdentityProviders::new(&public_url, github)?;
        Ok(Self::with_authorization(public_url, oauth, identities))
    }

    /// A local gateway authorizes the OS user over a private Unix socket. Its
    /// one-use OAuth grants still expire with the originating connection.
    pub(crate) fn local(public_url: String) -> crate::Result<Self> {
        let public_url = crate::oauth::local_origin(&public_url)?
            .origin()
            .ascii_serialization();
        let oauth = crate::oauth::OAuth::for_local_origin(public_url.clone())?;
        let mut host = Self::with_authorization(public_url, oauth, IdentityProviders::disabled());
        host.private_local_host = true;
        Ok(host)
    }

    fn with_authorization(
        public_url: String,
        oauth: crate::oauth::OAuth,
        identities: IdentityProviders,
    ) -> Self {
        Self {
            private_local_host: false,
            local_chat_disabled: false,
            oauth,
            identities,
            public_url,
            bridges: Arc::new(crate::bridge::Bridges::default()),
            awaiting: crate::http::await_tool::Registry::default(),
            events: Arc::default(),
            event_subscriptions: crate::http::events_tool::Registry::default(),
            worker_events: worker_events::Sources::default(),
            project_continuity: Default::default(),
            native_messages: crate::messaging::Hub::default(),
            session_io: session_io::Hub::default(),
            portal: crate::portal::Portal::default(),
            relay_access: None,
            relay_accounting: None,
            client_downloads: None,
            code_mode_runner: None,
            management: None,
            user_policies: Arc::default(),
            traffic_utc_offset_minutes: std::sync::atomic::AtomicI32::new(
                crate::user_policy::DEFAULT_TRAFFIC_UTC_OFFSET_MINUTES,
            ),
            user_policy_updates: tokio::sync::Mutex::new(()),
            sessions: RwLock::new(HashMap::new()),
            admission: Arc::default(),
            device_routes: crate::device::routing::Hub::default(),
        }
    }

    pub async fn authenticate(&self, user: &str, access_token: &str) -> Option<Authorization> {
        self.authenticate_now(user, access_token)
    }

    /// Provision a headless relay. Serve it with `http::relay_router`.
    pub fn headless(public_url: String, mut access: RelayAccess) -> crate::Result<Self> {
        access.validate()?;
        let mut broker = Self::with_oauth_config(public_url, crate::oauth::OAuthConfig::default())?;
        if let Some(config) = access.accounting.take() {
            broker.relay_accounting =
                Some(crate::portal::relay_accounting::Accounting::open(config)?);
        }
        broker.relay_access = Some(access);
        Ok(broker)
    }

    /// Synchronous decision point for responses that must not await between
    /// checking current OAuth/account state and committing a queue revision.
    pub(crate) fn authenticate_now(&self, user: &str, access_token: &str) -> Option<Authorization> {
        if !valid_username(user) {
            return None;
        }
        let authorization = if let Some(access) = &self.relay_access {
            access.authenticate(user, access_token)?
        } else {
            self.oauth.authenticate(user, access_token)?
        };
        self.authorized_account(&authorization)
            .then_some(authorization)
    }

    fn authorized_account(&self, authorization: &Authorization) -> bool {
        match authorization {
            Authorization::Identity(identity) => !self.user_policies.is_banned(&identity.subject),
            Authorization::Legacy { anchor, .. } => anchor.upgrade().is_some_and(|session| {
                session
                    .owner_subject
                    .as_deref()
                    .is_none_or(|id| !self.user_policies.is_banned(id))
            }),
        }
    }

    /// Restore durable account restrictions before accepting any connection.
    pub async fn configure_user_policies(&self, default_rate: u64) -> crate::Result<()> {
        self.user_policies.set_default(default_rate)?;
        let accounts = match self.portal.storage(|store| store.summaries()).await {
            Ok(accounts) => accounts,
            Err(crate::portal::Problem::Disabled) => return Ok(()),
            Err(_) => return Err("could not load account restrictions; refusing to start".into()),
        };
        for account in accounts {
            self.user_policies.apply_account(
                &account.subject,
                account.banned,
                account.rate_limit_bps,
                account.has_recharged,
            );
        }
        Ok(())
    }

    pub(crate) async fn record_recharge(
        &self,
        subject: &str,
    ) -> Result<(), crate::portal::Problem> {
        let subject = subject.to_owned();
        let policies = self.user_policies.clone();
        self.portal
            .storage(move |store| {
                let account = store.record_recharge(&subject)?;
                policies.apply_account(&subject, account.banned, account.rate_limit_bps, true);
                Ok(())
            })
            .await
    }

    pub async fn online_session(&self, user: &str) -> Option<Arc<Session>> {
        if user == IDENTITY_RESOURCE {
            return None;
        }
        self.sessions
            .read()
            .await
            .get(user)?
            .values()
            .find(|session| session.is_alive() && session.allowed().is_empty())
            .cloned()
    }

    pub async fn redeem_login(&self, user: &str, login_code: &str) -> Option<Arc<Session>> {
        let login_code = login_code.trim();
        if !valid_username(user) || user == IDENTITY_RESOURCE || login_code.len() != 64 {
            return None;
        }
        let sessions = self.sessions.read().await;
        for session in sessions.get(user)?.values() {
            if !session.is_alive() || !session.allowed().is_empty() {
                continue;
            }
            let mut pending = session.login.lock().unwrap();
            let Some(code) = pending.as_ref() else {
                continue;
            };
            if Instant::now() >= code.expires
                || !bool::from(code.value.as_bytes().ct_eq(login_code.as_bytes()))
            {
                continue;
            }
            pending.take();
            return Some(session.clone());
        }
        None
    }

    /// Preserve the real Unix peer-credential entry point with an explicitly
    /// registered account and SSH owner mapping, never anonymous admission.
    #[cfg(test)]
    pub(crate) fn test_with_registered_ssh(public_url: String) -> (Self, TestAccountStore) {
        use std::os::unix::fs::DirBuilderExt;
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).unwrap();
        let directory = std::env::temp_dir().join(format!(
            "ssmcp-registered-ssh-{}",
            crate::hex::encode(nonce)
        ));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        let accounts = directory.join("accounts");
        {
            let mut store = crate::portal::store::Store::open(&accounts).unwrap();
            store
                .login(&Identity {
                    provider: "github".into(),
                    subject: "42".into(),
                    login: "fixture".into(),
                })
                .unwrap();
        }
        let mut broker = Self::new(public_url);
        broker.portal = crate::portal::Portal::open(&accounts).unwrap();
        // SAFETY: geteuid has no memory preconditions.
        let user = username(unsafe { libc::geteuid() }).unwrap();
        broker.configure_management(
            crate::management::ManagementPolicy::new(
                Vec::new(),
                HashMap::from([(user, "42".into())]),
            )
            .unwrap(),
            Arc::new(
                crate::history::AuditLog::open(
                    &directory.join("audit"),
                    crate::history::AuditConfig::default(),
                )
                .unwrap(),
            ),
        );
        (broker, TestAccountStore(directory))
    }

    #[cfg(test)]
    pub(crate) async fn test_register(&self, user: &str, login_code: &str) -> Arc<Session> {
        let (sender, _rx) = mpsc::channel(1);
        let (reports, _reports_rx) = mpsc::channel(1);
        let id = generate_secret().unwrap();
        let session = Arc::new(Session {
            collaboration: crate::collab::Hub::with_events(&id, self.events.clone()),
            steering: crate::steering::Queue::default(),
            events: self.events.clone(),
            peer_ports: false,
            peer_ports_auto: false,
            thread_scope: OnceCell::new(),
            tool_source_support: OnceCell::new(),
            chat_disabled: false,
            tool_summary_advertised: AtomicBool::new(false),
            io_reply_advertised: AtomicBool::new(false),
            prompt_hooks_advertised: AtomicBool::new(false),
            prompt_interests: Default::default(),
            thread_events_advertised: AtomicBool::new(false),
            login: Mutex::new(Some(LoginCode {
                value: login_code.into(),
                expires: Instant::now() + Duration::from_secs(LOGIN_LIFETIME),
            })),
            identity_required: false,
            locally_owned_peer: false,
            allow: Mutex::new(Vec::new()),
            public_url: self.public_url.clone(),
            info: ClientInfo {
                routing: None,
                id: id.clone(),
                name: "test".into(),
                title: None,
                mode: wire::Mode::Shell,
                cwd: "/test".into(),
                hostname: "localhost".into(),
            },
            sender,
            reports,
            wait_display: wait_display::Hub::new(false),
            slots: Semaphore::new(1),
            alive: AtomicBool::new(true),
            ssh_user: user.into(),
            owner_subject: self
                .management
                .as_ref()
                .and_then(|state| state.policy.owner_subject(user)),
            owner_identity: None,
            connected_at: crate::management::now(),
            audit: self.management.as_ref().map(|state| state.audit.clone()),
            disconnect: Notify::new(),
            closed: AtomicBool::new(false),
            closed_notify: Notify::new(),
            traffic_failure: Mutex::new(None),
        });
        self.sessions
            .write()
            .await
            .entry(user.into())
            .or_default()
            .insert(id, session.clone());
        session
    }

    #[cfg(test)]
    pub(crate) async fn test_register_identity(
        &self,
        user: &str,
        identity: Identity,
    ) -> Arc<Session> {
        let session = self.test_register(user, &"a".repeat(64)).await;
        session.allowed().push(identity);
        session
    }

    /// Enumerate only sessions allowed by this identity and resource scope.
    pub async fn clients(
        &self,
        user: &str,
        authorization: &Authorization,
    ) -> Result<Vec<Arc<Session>>, String> {
        let sessions = self.sessions.read().await;
        if !self.authorized_account(authorization) {
            return Err("account is banned".into());
        }
        validate_authorization(&sessions, user, authorization)?;
        let mut result: Vec<_> = accessible_sessions(&sessions, user, authorization)
            .cloned()
            .collect();
        result.sort_unstable_by(|left, right| left.client_id().cmp(right.client_id()));
        Ok(result)
    }

    pub async fn client(
        &self,
        user: &str,
        authorization: &Authorization,
        id: &str,
    ) -> Result<Arc<Session>, String> {
        let sessions = self.sessions.read().await;
        if !self.authorized_account(authorization) {
            return Err("account is banned".into());
        }
        validate_authorization(&sessions, user, authorization)?;
        accessible_sessions(&sessions, user, authorization)
            .find(|session| session.client_id() == id)
            .cloned()
            .ok_or_else(|| "client is unavailable; call list to refresh connected clients. Query list with the old client_id for a verified project or signed-session successor under the original authorization. Verify the live control/pool link before binding a unique successor. Otherwise obtain a fresh /invite or /invite worker. Preserve unknown outcomes; never replay work.".into())
    }

    /// Test fixtures may close one existing wire connection without revoking
    /// its account credential or disturbing other connections.
    #[cfg(all(test, unix))]
    pub(crate) async fn test_disconnect_client(&self, id: &str) -> bool {
        let session = self
            .sessions
            .read()
            .await
            .values()
            .find_map(|sessions| sessions.get(id))
            .filter(|session| session.is_alive())
            .cloned();
        if let Some(session) = session {
            session.disconnect.notify_one();
            true
        } else {
            false
        }
    }

    pub async fn disconnect_all(&self) {
        self.bridges.shutdown().await;
        let active: Vec<_> = self
            .sessions
            .read()
            .await
            .values()
            .flat_map(|clients| clients.values())
            .cloned()
            .collect();
        for session in &active {
            session.alive.store(false, Ordering::Release);
            session.wait_display.close();
            self.native_messages.close_connection(session);
            session.collaboration.close();
            session.events.close_client(session.client_id());
            self.worker_events.close_connection(session);
            session.steering.close();
            session.disconnect.notify_one();
        }
        // Drain normal wire cleanup and its bounded audit writes before the
        // server aborts connection tasks. Never hold the registry lock here.
        let _ = timeout(Duration::from_secs(5), async {
            for session in &active {
                loop {
                    let notified = session.closed_notify.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    if session.closed.load(Ordering::Acquire) || session.sender.is_closed() {
                        break;
                    }
                    notified.await;
                }
            }
        })
        .await;
        self.sessions.write().await.clear();
    }

    /// Close or reopen transport admission and return the outstanding transport count.
    /// Existing transports and HTTP operations continue running.
    pub fn set_draining(&self, draining: bool) -> usize {
        self.admission.set_draining(draining)
    }

    pub(crate) fn admit_transport(&self) -> Option<Transport> {
        self.admission.admit()
    }

    pub async fn attach(self: Arc<Self>, stream: UnixStream) -> crate::Result<()> {
        let _transport = self.admit_transport().ok_or_else(|| {
            io::Error::new(io::ErrorKind::ConnectionRefused, "gateway is draining")
        })?;
        let uid = stream.peer_cred()?.uid();
        let user = tokio::task::spawn_blocking(move || username(uid)).await??;
        self.attach_stream(stream, user, None).await
    }

    pub(crate) async fn attach_device<T>(
        self: Arc<Self>,
        stream: T,
        peer: crate::device::DevicePeer,
        traffic_failure: TrafficFailureState,
    ) -> crate::Result<()>
    where
        T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        self.attach_stream_with_traffic(
            stream,
            peer.account
                .as_ref()
                .map(|account| account.username.clone())
                .or_else(|| {
                    peer.external_user_id
                        .as_ref()
                        .map(|id| format!("external:{id}"))
                })
                .unwrap_or_else(|| "_anonymous".into()),
            Some(peer),
            traffic_failure,
        )
        .await
    }

    async fn attach_stream<T>(
        self: Arc<Self>,
        stream: T,
        user: String,
        registration: Option<crate::device::Registration>,
    ) -> crate::Result<()>
    where
        T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        self.attach_stream_with_traffic(
            stream,
            user,
            registration.map(Into::into),
            TrafficFailureState::default(),
        )
        .await
    }

    async fn attach_stream_with_traffic<T>(
        self: Arc<Self>,
        stream: T,
        user: String,
        peer: Option<crate::device::DevicePeer>,
        traffic_failure: TrafficFailureState,
    ) -> crate::Result<()>
    where
        T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let is_device = peer.is_some();
        let commercial_portal = self.portal.commerce_enabled();
        let registration = peer.as_ref().and_then(|peer| peer.account.as_ref());
        let (reader, mut writer) = tokio::io::split(stream);
        let mut reader = BufReader::new(reader);
        let first = timeout(IO_TIMEOUT, wire::read_frame(&mut reader)).await??;
        let (first, guarded_target) = match first {
            Some(Frame::ResolveController { id: 0, principal })
                if peer
                    .as_ref()
                    .is_some_and(|p| p.session_access && p.control_attribution) =>
            {
                let identity = match self.resolve_controller(&principal).await {
                    Ok(identity) => identity,
                    Err(message) => {
                        wire::write_frame(&mut writer, &Frame::Reject { message }).await?;
                        return Ok(());
                    }
                };
                let proposal = Frame::ResolvedController {
                    id: 0,
                    principal: principal.clone(),
                    provider: identity.provider.clone(),
                    subject: identity.subject.clone(),
                };
                timeout(IO_TIMEOUT, wire::write_frame(&mut writer, &proposal)).await??;
                let next = timeout(IO_TIMEOUT, wire::read_frame(&mut reader)).await??;
                (next, Some((principal, identity)))
            }
            other => (other, None),
        };
        let (mode, mut metadata) = match first {
            Some(Frame::Hello {
                version,
                mode,
                metadata,
            }) if version == wire::VERSION => (mode, metadata),
            _ => {
                wire::write_frame(
                    &mut writer,
                    &Frame::Reject {
                        message: format!("unsupported ssmcp wire protocol; server requires version {}; update ssmcp and ssmcpd", wire::VERSION),
                    },
                )
                .await?;
                return Ok(());
            }
        };
        // Old authenticated account clients encoded the default self-only policy as
        // their verified GitHub principal. Recognize only that exact singleton;
        // authority still comes from the credential's stable subject, never this label.
        let legacy_account_self = registration.is_some_and(|registration| {
            registration.identity.provider == "github"
                && matches!(metadata.allow.as_slice(), [principal]
                    if wire::canonical_github_principal(
                        &format!("{}@github", registration.identity.login)
                    ).is_ok_and(|expected| principal == &expected))
        });
        if legacy_account_self {
            metadata.allow.clear();
        }
        if let Err(message) = metadata.validate() {
            wire::write_frame(&mut writer, &Frame::Reject { message }).await?;
            return Ok(());
        }
        if user == IDENTITY_RESOURCE {
            wire::write_frame(
                &mut writer,
                &Frame::Reject {
                    message: "SSH username mcp is reserved for the shared identity endpoint".into(),
                },
            )
            .await?;
            return Ok(());
        }
        if let Some(registration) = &registration
            && !registration.is_live(&self).await
        {
            wire::write_frame(
                &mut writer,
                &Frame::Reject {
                    message: "ssmcp authorization expired or revoked".into(),
                },
            )
            .await?;
            return Ok(());
        }
        let owner = registration
            .map(|r| r.identity.subject.clone())
            .or_else(|| {
                if is_device {
                    None
                } else {
                    self.management
                        .as_ref()
                        .and_then(|state| state.policy.owner_subject(&user))
                }
            })
            .or_else(|| {
                if is_device {
                    None
                } else {
                    user.strip_prefix("gh-")
                        .filter(|id| crate::management::valid_subject(id))
                        .map(str::to_owned)
                }
            });
        let external_id = peer.as_ref().and_then(|p| p.external_user_id.as_deref());
        if self.relay_access.is_some() && external_id.is_none() {
            wire::write_frame(
                &mut writer,
                &Frame::Reject {
                    message: "device_verification_required: external account credential required"
                        .into(),
                },
            )
            .await?;
            return Ok(());
        }
        // The private local listener authenticates its Unix peer before attach.
        // Account and external relay connections still use their own checks.
        if self.relay_access.is_none() && (!self.private_local_host || is_device) {
            let verified = match owner.as_ref() {
                Some(_) if registration.is_some() => true,
                Some(subject) => {
                    let subject = subject.clone();
                    self.portal
                        .storage(move |store| store.account(&subject))
                        .await
                        .is_ok()
                }
                None => false,
            };
            if !verified {
                wire::write_frame(&mut writer, &Frame::Reject {
                    message: "device_verification_required: sign in on the controlled device or use SSH mapped to a registered OAuth account; the server must have account storage configured".into(),
                }).await?;
                return Ok(());
            }
        }
        if owner
            .as_deref()
            .is_some_and(|id| self.user_policies.is_banned(id))
        {
            wire::write_frame(
                &mut writer,
                &Frame::Reject {
                    message: "account is banned".into(),
                },
            )
            .await?;
            return Ok(());
        }
        if is_device
            && !metadata.allow.is_empty()
            && !peer.as_ref().is_some_and(|peer| peer.session_access)
        {
            wire::write_frame(
                &mut writer,
                &Frame::Reject {
                    message: "explicit allow policy requires negotiated account access controls"
                        .into(),
                },
            )
            .await?;
            return Ok(());
        }
        let restricted = is_device || !metadata.allow.is_empty();
        let resolved = if let Some(registration) = &registration {
            self.resolve_account_allow(registration, &metadata.allow)
                .await
        } else if restricted {
            self.resolve_initial_allow(&metadata.allow).await
        } else {
            Ok(Vec::new())
        };
        let allow = match resolved {
            Ok(identities) if !restricted || !identities.is_empty() => identities,
            result => {
                let message = result
                    .err()
                    .unwrap_or_else(|| "allow list resolved to no identities".into());
                wire::write_frame(&mut writer, &Frame::Reject { message }).await?;
                return Ok(());
            }
        };
        if let Some((principal, expected)) = &guarded_target
            && !(matches!(metadata.allow.as_slice(), [target] if target == principal)
                && matches!(allow.as_slice(), [actual] if actual.provider == expected.provider && actual.subject == expected.subject))
        {
            wire::write_frame(
                &mut writer,
                &Frame::Reject {
                    message: "device admission requires the exact resolved controller".into(),
                },
            )
            .await?;
            return Ok(());
        }
        let access_owner = registration.map(|registration| registration.identity.clone());
        // A legacy permission panel cannot decode current server-scoped snapshots.
        let access_supported =
            !legacy_account_self && peer.as_ref().is_some_and(|peer| peer.session_access);
        let control_attribution = peer.as_ref().is_some_and(|peer| peer.control_attribution);
        let main_activity = peer.as_ref().is_some_and(|peer| peer.main_activity);
        let main_lifecycle = peer.as_ref().is_some_and(|peer| peer.main_lifecycle);
        let native_messages = registration.is_some_and(|r| !r.device_only)
            && peer.as_ref().is_some_and(|peer| peer.native_messages);
        let version_notice_supported = peer.as_ref().is_some_and(|peer| peer.version_notice);
        let wait_display_version = peer
            .as_ref()
            .and_then(|peer| peer.wait_display)
            .filter(|_| access_supported && control_attribution);
        let wait_display_supported = wait_display_version.is_some();
        let time_observation_supported = access_supported
            && control_attribution
            && peer.as_ref().is_some_and(|peer| peer.time_observation);
        let openai_context_supported = access_supported
            && control_attribution
            && peer.as_ref().is_some_and(|peer| peer.openai_context);
        let chat_disabled = peer
            .as_ref()
            .map_or(self.local_chat_disabled, |peer| peer.chat_disabled);
        let git_tracking = access_supported
            && !allow.is_empty()
            && peer
                .as_ref()
                .is_some_and(|peer| peer.git_tracking && !peer.worker_dreaming);
        let repository_events = !allow.is_empty()
            && peer
                .as_ref()
                .is_some_and(|peer| peer.repository_events && !peer.worker_dreaming);
        let worker_dreaming = chat_disabled
            && control_attribution
            && peer.as_ref().is_some_and(|peer| peer.worker_dreaming);
        let member_activity =
            control_attribution && peer.as_ref().is_some_and(|peer| peer.worker_activity);
        let worker_activity = worker_dreaming && member_activity;
        let worker_productivity =
            worker_activity && peer.as_ref().is_some_and(|peer| peer.worker_productivity);
        let peer_ports = access_supported
            && control_attribution
            && peer
                .as_ref()
                .is_some_and(|p| p.peer_ports && !p.peer_ports_auto);
        let peer_ports_auto = access_supported
            && control_attribution
            && peer
                .as_ref()
                .is_some_and(|p| p.peer_ports_auto && !p.peer_ports);
        // A project proof links two authorized registrations with the same ACL.
        // Signed device addresses use their own routing mechanism.
        let project = registration.is_none_or(|r| r.device_identity.is_none())
            && access_supported
            && control_attribution
            && !chat_disabled
            && peer.as_ref().is_some_and(|p| p.project_continuity);
        let mut capabilities = Vec::new();
        if project {
            capabilities.push(wire::project_continuity::CAPABILITY.into());
        }
        if registration.is_some_and(|r| r.device_identity.is_some()) {
            capabilities.push(wire::device_address::CAPABILITY.into());
        }
        if peer_ports {
            capabilities.push(wire::peer_port::CAPABILITY.into());
        }
        if peer_ports_auto {
            capabilities.push(wire::peer_port::AUTO_CAPABILITY.into());
        }
        if chat_disabled {
            capabilities.push(wire::CHAT_DISABLED_CAPABILITY.into());
        }
        if git_tracking {
            capabilities.push(wire::GIT_TRACKING_CAPABILITY.into());
        }
        if repository_events {
            capabilities.push(wire::repository_events::CAPABILITY.into());
        }
        if worker_dreaming {
            capabilities.push(wire::WORKER_DREAMING_CAPABILITY.into());
        }
        if member_activity {
            capabilities.push(wire::WORKER_ACTIVITY_CAPABILITY.into());
        }
        if access_supported {
            capabilities.push(wire::SESSION_ACCESS_CAPABILITY.into());
        }
        if control_attribution {
            capabilities.push(wire::CONTROL_ATTRIBUTION_CAPABILITY.into());
        }
        if native_messages {
            capabilities.push(wire::messages::CAPABILITY.into());
        }
        if version_notice_supported {
            capabilities.push(wire::versions::CAPABILITY.into());
        }
        if let Some(version) = wait_display_version {
            capabilities.push(
                match version {
                    wire::wait_display::Version::V3 => wire::wait_display::CAPABILITY,
                    wire::wait_display::Version::V4 => wire::wait_display::DURABLE_CAPABILITY,
                }
                .into(),
            );
        }
        if time_observation_supported {
            capabilities.push(wire::wait_display::TIME_CAPABILITY.into());
        }
        if openai_context_supported {
            capabilities.push(wire::openai::CAPABILITY.into());
        }
        let external_paid =
            if let (Some(accounting), Some(id)) = (&self.relay_accounting, external_id) {
                match accounting.has_recharged(id).await {
                    Ok(paid) => Some(paid),
                    Err(_) => {
                        wire::write_frame(
                            &mut writer,
                            &Frame::Reject {
                                message: "could not verify the account session allowance".into(),
                            },
                        )
                        .await?;
                        return Ok(());
                    }
                }
            } else {
                None
            };
        let login_code = if restricted {
            String::new()
        } else {
            generate_secret()?
        };
        let login_expires_in = if restricted { 0 } else { LOGIN_LIFETIME };
        let resource = if restricted { IDENTITY_RESOURCE } else { &user };
        let client_id = generate_secret()?;
        let (sender, mut requests) = mpsc::channel::<Call>(wire::MAX_INFLIGHT);
        let (reports, mut code_reports) = mpsc::channel::<wire::CodeCompletion>(wire::MAX_INFLIGHT);
        let session =
            Arc::new(Session {
                collaboration: crate::collab::Hub::with_events(&client_id, self.events.clone()),
                steering: crate::steering::Queue::default(),
                events: self.events.clone(),
                thread_scope: OnceCell::new(),
                tool_source_support: OnceCell::new(),
                peer_ports,
                peer_ports_auto,
                chat_disabled,
                tool_summary_advertised: AtomicBool::new(false),
                io_reply_advertised: AtomicBool::new(false),
                prompt_hooks_advertised: AtomicBool::new(false),
                prompt_interests: Default::default(),
                thread_events_advertised: AtomicBool::new(false),
                login: Mutex::new((!restricted).then(|| LoginCode {
                    value: login_code.clone(),
                    expires: Instant::now() + Duration::from_secs(LOGIN_LIFETIME),
                })),
                identity_required: !allow.is_empty(),
                locally_owned_peer: is_device,
                allow: Mutex::new(allow),
                public_url: self.public_url.clone(),
                info: ClientInfo {
                    routing: registration.and_then(|r| r.device_identity.as_ref()).map(
                        |identity| identity.address(&client_id, &metadata.name, &metadata.hostname),
                    ),
                    id: client_id.clone(),
                    name: metadata.name,
                    title: metadata.title,
                    mode,
                    cwd: metadata.cwd,
                    hostname: metadata.hostname,
                },
                sender,
                reports,
                wait_display: wait_display::Hub::new_version(wait_display_version),
                slots: Semaphore::new(wire::MAX_INFLIGHT),
                alive: AtomicBool::new(true),
                ssh_user: user.clone(),
                owner_subject: owner,
                owner_identity: registration
                    .as_ref()
                    .map(|registration| registration.identity.clone()),
                connected_at: crate::management::now(),
                audit: self.management.as_ref().map(|state| state.audit.clone()),
                disconnect: Notify::new(),
                closed: AtomicBool::new(false),
                closed_notify: Notify::new(),
                traffic_failure: Mutex::new(None),
            });
        {
            let mut sessions = self.sessions.write().await;
            // Check and insert under the same lock, including connections using another
            // SSH username or transport for the same authenticated account.
            let rejection = match session.owner_subject.as_deref() {
                Some(subject) if commercial_portal => {
                    let is_admin = self
                        .management
                        .as_ref()
                        .is_some_and(|state| state.policy.is_admin_subject(subject));
                    (!is_admin
                        && !self.user_policies.has_recharged(subject)
                        && sessions.values().any(|clients| {
                            clients.values().any(|client| {
                                client.is_alive()
                                    && client.owner_subject.as_deref() == Some(subject)
                            })
                        }))
                    .then_some(
                        "online_session_limit: free accounts can have one online session at a time",
                    )
                }
                _ if external_paid.is_some() => (external_paid == Some(false)
                    && sessions
                        .get(&user)
                        .is_some_and(|clients| clients.values().any(|s| s.is_alive())))
                .then_some(
                    "online_session_limit: free accounts can have one online session at a time",
                ),
                _ => sessions
                    .get(&user)
                    .is_some_and(|clients| clients.len() >= wire::MAX_CLIENTS_PER_USER)
                    .then_some("this user has reached the 128-client connection limit"),
            };
            if let Some(message) = rejection {
                drop(sessions);
                wire::write_frame(
                    &mut writer,
                    &Frame::Reject {
                        message: message.into(),
                    },
                )
                .await?;
                return Ok(());
            }
            // /mcp can span owners, so connection IDs must be unique across the broker.
            if sessions
                .values()
                .any(|clients| clients.contains_key(&client_id))
            {
                drop(sessions);
                wire::write_frame(
                    &mut writer,
                    &Frame::Reject {
                        message: "could not allocate a unique client ID; reconnect".into(),
                    },
                )
                .await?;
                return Ok(());
            }
            if let Some(subject) = session.owner_subject.as_deref()
                && let Err(message) = self.device_routes.connected(subject, &user, &session.info)
            {
                drop(sessions);
                wire::write_frame(
                    &mut writer,
                    &Frame::Reject {
                        message: message.into(),
                    },
                )
                .await?;
                return Ok(());
            }
            sessions
                .entry(user.clone())
                .or_default()
                .insert(client_id.clone(), session.clone());
        }
        crate::observability::log(
            "info",
            "session",
            &[
                ("event", "connected".into()),
                ("user", user.clone()),
                ("client_id", client_id.clone()),
                ("session_id", client_id.clone()),
                ("mode", mode.name().into()),
            ],
        );
        // The registering account is provenance. A controlled stream belongs to
        // its local peer; one controller's ban/revocation must not disconnect others.
        let owner_policy = (!is_device)
            .then(|| session.owner_subject.as_deref())
            .flatten()
            .map(|id| self.user_policies.get(id));
        // Each pending ID retains its authenticated caller, independent of
        // later ACL edits and of other controllers on this device.
        let mut pending: HashMap<u64, PendingCall> = HashMap::new();
        let mut proposed_controller: Option<(u64, String, Identity)> = None;
        let device_lease = registration.filter(|r| r.device_only);
        let mut result: crate::Result<()> = tokio::select! {
            biased;
            _ = session.disconnect.notified() => { self.project_continuity.forget(&client_id); Ok(()) },
            _ = async {
                match &owner_policy {
                    Some(policy) => policy.wait_banned().await,
                    None => std::future::pending::<()>().await,
                }
            } => Ok(()),
            _ = async {
                if let Some(credential) = device_lease {
                    credential.wait_revoked(&self).await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => Err("device authorization expired or was revoked".into()),
            result = async {
            session.audit_record(session.audit_event(crate::history::AuditAction::SessionConnected, crate::history::AuditOutcome::Success)).await.map_err(|_| "connection audit could not be saved; connection was not accepted")?;
            let version_notice = if version_notice_supported {
                let published_client = match &self.client_downloads {
                    Some(publisher) => tokio::time::timeout(Duration::from_secs(2), publisher.version_notice())
                        .await.ok().flatten(),
                    None => None,
                };
                Some(wire::versions::Notice {
                    server_version: env!("CARGO_PKG_VERSION").into(),
                    published_client,
                })
            } else { None };
            wire::write_frame(&mut writer, &Frame::Ready { url: format!("{}/{resource}", self.public_url), login_code, login_expires_in, client_id:client_id.clone(), capabilities, version_notice }).await?;
            let mut project_deadline = project.then(|| std::time::Instant::now() + project_continuity::PROOF_WINDOW);
            let mut next_id = 0u64;
            let mut delivered_runs = std::collections::VecDeque::<(String, Option<Authorization>)>::new();
            let mut dispatches: BillingQueue<DispatchReady> = FuturesUnordered::new();
            let mut deliveries: BillingQueue<ReplyReady> = FuturesUnordered::new();
            let mut completion_reports: BillingQueue<Option<Frame>> = FuturesUnordered::new();
            let mut expiry = tokio::time::interval(Duration::from_secs(1));
            let mut wait_updates = session.wait_display.subscribe();
            let mut wait_revision = 0;
            let mut last_dreaming_members = Vec::new();
            let mut last_worker_activity = Vec::new();
            loop {
                // Keep the same read future across requests/ticks: partial JSON frames
                // must not be discarded when another select branch becomes ready.
                let next_frame = wire::read_frame(&mut reader);
                tokio::pin!(next_frame);
                let received = loop {
                    tokio::select! {
                        frame = &mut next_frame => break frame?,
                        _ = wait_updates.changed(), if wait_display_supported => {
                            let _ = *wait_updates.borrow_and_update();
                            if let Some(snapshot) = session.wait_display.snapshot(&self, &session)
                                && snapshot.revision > wait_revision {
                                wait_revision = snapshot.revision;
                                timeout(IO_TIMEOUT, wire::write_frame(&mut writer, &Frame::WaitDisplay { snapshot })).await??;
                            }
                        },
                        Some(call) = requests.recv() => {
                            if call.reply.is_closed() { continue; }
                            if let Err(error) = session.validate_binding(call.binding.as_ref()) {
                                let _ = call.reply.send(Err(error));
                                continue;
                            }
                            // Queue admission does not retain authority after a local revoke.
                            if call.authorization.as_ref().is_some_and(|authorization| !authorization.is_live() || !authorization.permits(&session) || !self.authorized_account(authorization)) {
                                let _ = call.reply.send(Err("session access was revoked; tool was not dispatched".into()));
                                continue;
                            }
                            if pending.len() + dispatches.len() + deliveries.len() >= wire::MAX_INFLIGHT {
                                let _ = call.reply.send(Err("client busy; retry later".into()));
                                continue;
                            }
                            next_id = next_id.checked_add(1).ok_or("request id exhausted")?;
                            let reload = crate::client::reload::is_reload(&call.operation);
                            let deadline = Instant::now() + request_timeout(&call.operation);
                            let subject = match &call.authorization {
                                Some(Authorization::Identity(identity)) => Some(identity.subject.clone()),
                                _ => None,
                            };
                            let run_id = call.code_context.as_ref().map(|context| context.run_id.clone());
                            let frame = if guarded_target.is_some() && call.relay_maintenance {
                                Frame::RelayMaintenance { id: next_id, operation: call.operation }
                            } else if let Some(agent_id) = session.local_task_participant(self.private_local_host && !is_device, &call) {
                                Frame::LocalTaskCall {
                                    id: next_id, operation: call.operation, client_id: session.client_id().into(), agent_id,
                                    controller: call.controller, code_context: call.code_context.expect("checked local run"),
                                }
                            } else {
                                Frame::Call { id:next_id, operation:call.operation, controller:call.controller, attribution:if control_attribution {call.attribution.map(Box::new)} else {None}, code_context:call.code_context, openai_context:if openai_context_supported {call.openai_context} else {None} }
                            };
                            let bytes = serde_json::to_vec(&frame)?.len() + 1;
                            let mut queued = PendingCall { reply:call.reply, deadline, reload, native_prompt_lookup_error:call.native_prompt_lookup_error, authorization:call.authorization, subject, binding:call.binding, traffic_failure:call.traffic_failure };
                            let broker = self.clone();
                            let target = session.clone();
                            let id = next_id;
                            dispatches.push(Box::pin(async move {
                                let charge = charge_pending(&broker, &target, id, &mut queued, true, bytes).await;
                                DispatchReady {id, frame, call:queued, run_id, charge}
                            }));
                        }
                        Some(ready) = dispatches.next(), if !dispatches.is_empty() => {
                            let DispatchReady {id, frame, call, run_id, charge} = ready;
                            if call.reply.is_closed() { continue; }
                            if let Err(error) = charge {
                                let _ = call.reply.send(Err(error));
                                continue;
                            }
                            if call.authorization.as_ref().is_some_and(|auth| !auth.is_live() || !auth.permits(&session) || !self.authorized_account(auth)) {
                                let _ = call.reply.send(Err("session access was revoked; tool was not dispatched".into()));
                                continue;
                            }
                            if let Err(error) = session.validate_binding(call.binding.as_ref()) {
                                let _ = call.reply.send(Err(error));
                                continue;
                            }
                            let authorization = call.authorization.clone();
                            pending.insert(id, call);
                            timeout(IO_TIMEOUT, wire::write_frame(&mut writer, &frame)).await??;
                            if let Some(run_id) = run_id && !delivered_runs.iter().any(|(id, _)| id == &run_id) {
                                if delivered_runs.len() >= 256 { delivered_runs.pop_front(); }
                                delivered_runs.push_back((run_id, authorization));
                            }
                        }
                        Some(ready) = deliveries.next(), if !deliveries.is_empty() => {
                            let ReplyReady {id, call, result, charge} = ready;
                            if call.reply.is_closed() { continue; }
                            if let Err(error) = charge {
                                let _ = call.reply.send(Err(error));
                                continue;
                            }
                            if call.authorization.as_ref().is_some_and(|auth| !auth.is_live() || !auth.permits(&session) || !self.authorized_account(auth)) {
                                let _ = call.reply.send(Err("session access was revoked; response withheld".into()));
                                continue;
                            }
                            if let Err(error) = session.validate_binding(call.binding.as_ref()) {
                                let _ = call.reply.send(Err(error));
                                continue;
                            }
                            if call.reload && result.as_ref().is_ok_and(crate::client::reload::accepted) {
                                timeout(IO_TIMEOUT, wire::write_frame(&mut writer, &Frame::ReloadCommit { id })).await??;
                            }
                            // This sidecar proves the rejection came from the matched native
                            // frame. Local timeouts, billing failures and disconnects bypass it.
                            if let Some(proof) = &call.native_prompt_lookup_error
                                && result.is_err()
                            {
                                proof.store(true, Ordering::Relaxed);
                            }
                            let _ = call.reply.send(result);
                        }
                        Some(completion) = code_reports.recv(), if completion_reports.len() < wire::MAX_INFLIGHT => {
                            // A report keeps the account that dispatched its original run.
                            if let Some(index) = delivered_runs.iter().position(|(id, _)| *id == completion.run_id) {
                                let (_, authorization) = delivered_runs.remove(index).expect("existing run");
                                let frame = Frame::CodeModeFinished { completion };
                                let bytes = serde_json::to_vec(&frame)?.len() + 1;
                                let broker = self.clone();
                                let target = session.clone();
                                completion_reports.push(Box::pin(async move {
                                    if authorization.as_ref().is_some_and(|auth| !auth.is_live() || !auth.permits(&target) || !broker.authorized_account(auth)) {
                                        return None;
                                    }
                                    if let Some(Authorization::Identity(identity)) = &authorization
                                        && !matches!(timeout(IO_TIMEOUT, broker.charge_relay(&identity.subject, true, bytes)).await, Ok(Ok(()))) {
                                        return None;
                                    }
                                    if authorization.as_ref().is_some_and(|auth| !auth.is_live() || !auth.permits(&target) || !broker.authorized_account(auth)) {
                                        return None;
                                    }
                                    Some(frame)
                                }));
                            }
                        }
                        Some(frame) = completion_reports.next(), if !completion_reports.is_empty() => {
                            if let Some(frame) = frame {
                                timeout(IO_TIMEOUT, wire::write_frame(&mut writer, &frame)).await??;
                            }
                        }
                        _ = expiry.tick() => {
                            // Reuse this bounded connection heartbeat; no task,
                            // remote lookup, or mailbox polling is required.
                            self.refresh_native_connection(&session);
                            session.wait_display.refresh(&self, &session);
                            if worker_dreaming {
                                let members = session.collaboration.dreaming_members()?;
                                if members != last_dreaming_members {
                                    let frame = Frame::WorkerDreaming { members: members.clone() };
                                    timeout(IO_TIMEOUT, wire::write_frame(&mut writer, &frame)).await??;
                                    last_dreaming_members = members;
                                }
                            }
                            if worker_activity {
                                let members = session.collaboration.worker_activity(worker_productivity)?;
                                if members != last_worker_activity {
                                    let frame = Frame::WorkerActivity { members: members.clone() };
                                    timeout(IO_TIMEOUT, wire::write_frame(&mut writer, &frame)).await??;
                                    last_worker_activity = members;
                                }
                            }
                            let expired: Vec<_> = pending.iter().filter(|(_, call)| Instant::now() >= call.deadline).map(|(id, _)| *id).collect();
                            for id in expired {
                                if let Some(call) = pending.remove(&id) {
                                    let _ = call.reply.send(Err("client response timeout; this operation may have executed".into()));
                                }
                            }
                        }
                    }
                };
                match received {
                    Some(Frame::GitTracking { change }) if git_tracking => {
                        if change.valid() {
                            session.publish_repository_event(&self, registration, "git.tracking_changed", serde_json::to_value(change)?).await?;
                        }
                    }
                    Some(Frame::RepositoryEvent { event }) if repository_events => {
                        event.validate()?;
                        session.publish_repository_event(&self, registration, event.kind(), event.into_data()).await?;
                    }
                    Some(Frame::ProjectProof { proof }) if project => {
                        if project_continuity::consume_challenge(&mut project_deadline, std::time::Instant::now()) {
                            self.register_project_proof(&session, proof);
                        }
                    }
                    Some(Frame::ProjectForget {}) if project => {
                        project_deadline = None;
                        self.project_continuity.forget(&client_id);
                    }
                    Some(Frame::ResolveController { id, principal }) if guarded_target.is_some() && id > 0 => {
                        proposed_controller = None;
                        let frame = match self.resolve_controller(&principal).await {
                            Ok(identity) => {
                                let frame = Frame::ResolvedController { id, principal: principal.clone(), provider: identity.provider.clone(), subject: identity.subject.clone() };
                                proposed_controller = Some((id, principal, identity));
                                frame
                            }
                            Err(error) => Frame::AccessReply { id, result: Err(error) },
                        };
                        timeout(IO_TIMEOUT, wire::write_frame(&mut writer, &frame)).await??;
                    }
                    Some(Frame::ApproveResolvedController { id }) if guarded_target.is_some() => {
                        let result = match proposed_controller.take() {
                            Some((request, principal, expected)) if request == id => {
                                session.access_with_expected(&self, access_owner.as_ref(), wire::AccessCommand::Add { principal }, Some(&expected)).await
                            }
                            _ => Err("no matching controller proposal on this connection".into()),
                        };
                        if result.is_ok() { self.refresh_native_connection(&session); }
                        timeout(IO_TIMEOUT, wire::write_frame(&mut writer, &Frame::AccessReply { id, result })).await??;
                    }
                    Some(Frame::Access { id, command }) => {
                        // Only this credential-bound connection can edit its own session.
                        // Capability negotiation grants no authority by itself.
                        proposed_controller = None;
                        let result = if guarded_target.is_some() && matches!(command, wire::AccessCommand::Add { .. }) {
                            Err("controller admission requires a verified proposal".into())
                        } else if access_supported {
                            session.access_command(&self, access_owner.as_ref(), command).await
                        } else if legacy_account_self {
                            Err("update the ssmcp client to manage server-scoped access controls; this legacy connection is restricted to its authenticated account".into())
                        } else {
                            Err("session access controls were not negotiated on this controlled connection".into())
                        };
                        if result.is_ok() { self.refresh_native_connection(&session); }
                        timeout(IO_TIMEOUT, wire::write_frame(&mut writer, &Frame::AccessReply { id, result })).await??;
                    }
                    Some(Frame::Messages { id, command }) => {
                        let result = if native_messages {
                            self.local_message_command(&session, registration, command).await
                        } else {
                            Err("native messaging was not negotiated on this authenticated connection".into())
                        };
                        timeout(IO_TIMEOUT, wire::write_frame(&mut writer, &Frame::MessagesReply { id, result })).await??;
                    }
                    Some(Frame::Steering { id, command }) => {
                        let result = session.steering_command_for_display(command, main_activity).map(|mut snapshot| {
                            // Older v7 clients reject unfamiliar roster fields.
                            for member in &mut snapshot.agents {
                                if !main_lifecycle { member.dreaming_active = None; }
                                if !member_activity {
                                    member.tool_calls_10m = None;
                                    member.activity_status = None;
                                }
                            }
                            snapshot
                        });
                        let frame = Frame::SteeringReply { id, result };
                        timeout(IO_TIMEOUT, wire::write_frame(&mut writer, &frame)).await??;
                    }
                    Some(Frame::Reply {id, result}) => {
                        if let Some(mut call) = pending.remove(&id) {
                            if call.reply.is_closed() { continue; }
                            let frame = Frame::Reply { id, result };
                            let bytes = serde_json::to_vec(&frame)?.len() + 1;
                            let Frame::Reply { result, .. } = frame else { unreachable!() };
                            let broker = self.clone();
                            let target = session.clone();
                            deliveries.push(Box::pin(async move {
                                let charge = charge_pending(&broker, &target, id, &mut call, false, bytes).await;
                                ReplyReady {id, call, result, charge}
                            }));
                        }
                    }
                    None => break,
                    _ => return Err("unexpected frame from client".into()),
                }
            }
            Ok(())
        } => result,
        };
        let failure = traffic_failure.get().or_else(|| {
            result.as_ref().err().and_then(|error| {
                error.downcast_ref::<TrafficFailure>().copied().or_else(|| {
                    error
                        .downcast_ref::<TrafficError>()
                        .copied()
                        .map(TrafficFailure::new)
                })
            })
        });
        if let Some(failure) = failure {
            // Publish the cause before closing admission: calls racing with this
            // teardown must not fall back to a generic disconnected/oneshot error.
            let undispatched = failure
                .error
                .notice(&self.public_url, TrafficOutcome::NotDispatched);
            *session
                .traffic_failure
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(SessionTrafficFailure {
                undispatched: undispatched.clone(),
                pending: failure
                    .error
                    .notice(&self.public_url, TrafficOutcome::Unknown),
            });
            session.alive.store(false, Ordering::Release);
            session.wait_display.close();
            requests.close();
            for (id, call) in pending.drain() {
                let _ = call
                    .reply
                    .send(Err(failure.call_notice(&self.public_url, id)));
            }
            while let Ok(call) = requests.try_recv() {
                let _ = call.reply.send(Err(undispatched.clone()));
            }
            result = Err(failure.into());
            let _ = timeout(
                IO_TIMEOUT,
                wire::write_frame(
                    &mut writer,
                    &Frame::Reject {
                        message: failure.notice(&self.public_url),
                    },
                ),
            )
            .await;
        }
        // Non-quota shutdown keeps the existing disconnected fallback.
        drop(pending);
        drop(requests);
        // Drop both wire halves before reporting the disconnect complete.
        drop(reader);
        drop(writer);
        session.alive.store(false, Ordering::Release);
        session.wait_display.close();
        if project {
            if result.is_ok() {
                self.project_continuity.disconnected(&client_id);
            } else {
                self.project_continuity.forget(&client_id);
            }
        }
        self.device_routes.disconnected(&session.info);
        self.native_messages.close_connection(&session);
        session.collaboration.close();
        session.events.close_client(session.client_id());
        self.worker_events.close_connection(&session);
        session.steering.close();
        let mut sessions = self.sessions.write().await;
        if let Some(clients) = sessions.get_mut(&user) {
            if clients
                .get(&client_id)
                .is_some_and(|current| Arc::ptr_eq(current, &session))
            {
                clients.remove(&client_id);
            }
            if clients.is_empty() {
                sessions.remove(&user);
            }
        }
        drop(sessions);
        crate::observability::log(
            "info",
            "session",
            &[
                ("event", "disconnected".into()),
                ("user", user.clone()),
                ("client_id", client_id.clone()),
                ("session_id", client_id.clone()),
            ],
        );
        let _ = session
            .audit_record(session.audit_event(
                crate::history::AuditAction::SessionDisconnected,
                if result.is_ok() {
                    crate::history::AuditOutcome::Success
                } else {
                    crate::history::AuditOutcome::Error
                },
            ))
            .await;
        session.closed.store(true, Ordering::Release);
        session.closed_notify.notify_waiters();
        result
    }
}

fn validate_authorization(
    sessions: &HashMap<String, HashMap<String, Arc<Session>>>,
    user: &str,
    authorization: &Authorization,
) -> Result<(), String> {
    if !valid_username(user) {
        return Err("invalid resource scope".into());
    }
    if let Authorization::Legacy {
        user: owner,
        anchor,
    } = authorization
    {
        if user == IDENTITY_RESOURCE || owner != user {
            return Err("authorization does not permit this resource".into());
        }
        let anchor = anchor.upgrade().ok_or("authorization connection ended")?;
        let clients = sessions.get(user).ok_or("authorization connection ended")?;
        if !anchor.is_alive()
            || !anchor.allowed().is_empty()
            || !clients
                .get(anchor.client_id())
                .is_some_and(|current| Arc::ptr_eq(current, &anchor))
        {
            return Err("authorization connection ended or belongs to another user".into());
        }
    }
    Ok(())
}

fn accessible_sessions<'a>(
    sessions: &'a HashMap<String, HashMap<String, Arc<Session>>>,
    user: &'a str,
    authorization: &'a Authorization,
) -> impl Iterator<Item = &'a Arc<Session>> {
    sessions
        .iter()
        .filter(move |(owner, _)| user == IDENTITY_RESOURCE || owner.as_str() == user)
        .flat_map(|(_, clients)| clients.values())
        .filter(move |session| session.is_alive() && authorization.permits(session))
}

pub fn valid_username(user: &str) -> bool {
    crate::username::valid_resource_name(user)
}

pub(crate) fn username(uid: u32) -> io::Result<String> {
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        let mut entry = std::mem::MaybeUninit::<libc::passwd>::uninit();
        let mut result = std::ptr::null_mut();
        // SAFETY: entry and buffer are writable and remain live until the name is copied.
        let code = unsafe {
            libc::getpwuid_r(
                uid,
                entry.as_mut_ptr(),
                buf.as_mut_ptr().cast(),
                buf.len(),
                &mut result,
            )
        };
        if code == libc::ERANGE && buf.len() < 1024 * 1024 {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        if code != 0 {
            return Err(io::Error::from_raw_os_error(code));
        }
        if result.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "peer uid has no Linux account",
            ));
        }
        // SAFETY: getpwuid_r succeeded and the returned entry points into buf.
        let name = unsafe { CStr::from_ptr((*result).pw_name) }
            .to_str()
            .map_err(|_| io::Error::other("non-UTF8 account name"))?
            .to_owned();
        return if valid_username(&name) {
            Ok(name)
        } else {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "account name is not a supported URL segment",
            ))
        };
    }
}

fn generate_secret() -> io::Result<String> {
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(crate::hex::encode(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn registration_rejects_every_noncurrent_wire_version() {
        for version in [0, 4, 5, 6, wire::VERSION + 1] {
            let broker = Arc::new(Broker::new("https://example.test".into()));
            let (server, client) = UnixStream::pair().unwrap();
            let server_task = tokio::spawn(broker.attach(server));
            let (reader, mut writer) = client.into_split();
            let mut reader = BufReader::new(reader);
            wire::write_frame(
                &mut writer,
                &Frame::Hello {
                    version,
                    mode: wire::Mode::Shell,
                    metadata: metadata("unsupported protocol", "/project"),
                },
            )
            .await
            .unwrap();
            let Some(Frame::Reject { message }) =
                timeout(Duration::from_secs(2), wire::read_frame(&mut reader))
                    .await
                    .unwrap()
                    .unwrap()
            else {
                panic!("noncurrent version {version} was not rejected");
            };
            assert!(message.contains(&format!("server requires version {}", wire::VERSION)));
            timeout(Duration::from_secs(2), server_task)
                .await
                .unwrap()
                .unwrap()
                .unwrap();
        }
    }

    #[tokio::test]
    async fn current_protocol_carries_controller_and_code_audit() {
        let (_directory, broker) = super::traffic::tests::fixture().await;
        let (server, client) = UnixStream::pair().unwrap();
        let server_task = tokio::spawn(broker.clone().attach_stream(server, "gh-123".into(), None));
        let (reader, mut writer) = client.into_split();
        let mut reader = BufReader::new(reader);
        wire::write_frame(
            &mut writer,
            &Frame::Hello {
                version: wire::VERSION,
                mode: wire::Mode::Shell,
                metadata: metadata("controller test", "/project"),
            },
        )
        .await
        .unwrap();
        let Some(Frame::Ready {
            url, login_code, ..
        }) = timeout(Duration::from_secs(2), wire::read_frame(&mut reader))
            .await
            .unwrap()
            .unwrap()
        else {
            panic!("registration failed");
        };
        let user = url.rsplit('/').next().unwrap();
        let subject = broker.redeem_login(user, &login_code).await.unwrap();
        assert!(subject.supports_controller());
        let reports = subject.clone();
        let code =
            "// preserve source spacing\n  return await exec.run('one', {command:['true']});\n";
        let run = crate::code_mode::AuditRun::new(code, None).unwrap();
        let request = tokio::spawn(crate::code_mode::AUDIT_RUN.scope(run.clone(), async move {
            subject
                .call_with_controller(
                    Operation::Status {},
                    Some(wire::Controller {
                        name: Some("ChatGPT".into()),
                        model: Some("test-model".into()),
                        source: wire::ControllerSource::CallerReported,
                    }),
                )
                .await
        }));
        let Some(Frame::Call {
            id,
            controller,
            code_context,
            ..
        }) = timeout(Duration::from_secs(2), wire::read_frame(&mut reader))
            .await
            .unwrap()
            .unwrap()
        else {
            panic!("missing call");
        };
        assert_eq!(controller.unwrap().model.as_deref(), Some("test-model"));
        assert_eq!(code_context.unwrap().code, code);
        assert_eq!(run.targets(), vec![reports.client_id().to_owned()]);
        wire::write_frame(
            &mut writer,
            &Frame::Reply {
                id,
                result: Ok(serde_json::json!({"ok":true})),
            },
        )
        .await
        .unwrap();
        let result = request.await.unwrap();
        assert!(result.as_ref().unwrap()["ok"] == true);
        reports.report_code_mode(run.completion(&result)).unwrap();
        let Some(Frame::CodeModeFinished { completion }) =
            timeout(Duration::from_secs(2), wire::read_frame(&mut reader))
                .await
                .unwrap()
                .unwrap()
        else {
            panic!("missing run completion");
        };
        assert_eq!(completion.run_id, run.context.run_id);
        assert!(completion.success);
        drop(reader);
        drop(writer);
        timeout(Duration::from_secs(2), server_task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn code_source_is_scoped_to_queued_target_and_never_changes_native_arguments() {
        let (sender, mut receiver) = mpsc::channel(4);
        let mut target = session("target", "secret");
        Arc::get_mut(&mut target).unwrap().sender = sender;
        let (untouched_sender, mut untouched_receiver) = mpsc::channel(4);
        let mut untouched = session("untouched", "secret");
        Arc::get_mut(&mut untouched).unwrap().sender = untouched_sender;
        let source = "return await call('target', 'tool.run', {value: 3});\n";
        let run = crate::code_mode::AuditRun::new(
            source,
            Some(wire::Controller {
                name: Some("caller".into()),
                model: None,
                source: wire::ControllerSource::CallerReported,
            }),
        )
        .unwrap();
        let called = target.clone();
        let request = tokio::spawn(crate::code_mode::AUDIT_RUN.scope(run.clone(), async move {
            called
                .call(Operation::CallTool {
                    name: "tool.run".into(),
                    arguments: serde_json::json!({"value":3}),
                })
                .await
        }));
        let call = receiver.recv().await.unwrap();
        assert_eq!(call.code_context.unwrap().code, source);
        assert_eq!(call.controller.unwrap().name.as_deref(), Some("caller"));
        let Operation::CallTool { arguments, .. } = call.operation else {
            panic!("expected a tool call");
        };
        assert_eq!(arguments, serde_json::json!({"value":3}));
        call.reply.send(Ok(Value::Null)).unwrap();
        request.await.unwrap().unwrap();
        assert_eq!(run.targets(), ["target"]);
        assert!(matches!(
            untouched_receiver.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
        untouched.alive.store(false, Ordering::Release);
        assert!(
            crate::code_mode::AUDIT_RUN
                .scope(run.clone(), untouched.call(Operation::Status {}))
                .await
                .is_err()
        );
        assert_eq!(run.targets(), ["target"]);
        let request = tokio::spawn(async move { target.call(Operation::Status {}).await });
        let call = receiver.recv().await.unwrap();
        assert!(call.code_context.is_none());
        call.reply.send(Ok(Value::Null)).unwrap();
        request.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn native_messages_preserve_dispatch_without_completion_hooks() {
        for tool in ["ssmcp.ui.message", "ssmcp.ui.present"] {
            for bind_after_dispatch in [false, true] {
                let (sender, mut receiver) = mpsc::channel(1);
                let account = Identity {
                    provider: "github".into(),
                    subject: "123".into(),
                    login: "alice".into(),
                };
                let authorization = Authorization::Identity(account.clone());
                let owner = crate::bridge::owner("mcp", &authorization).unwrap();
                let mut target = allowed_session("dialogue", "secret", vec![account]);
                Arc::get_mut(&mut target).unwrap().sender = sender;
                target.thread_scope.set(true).unwrap();
                let agent = target
                    .collaboration
                    .dispatch(
                        &owner,
                        "join",
                        serde_json::json!({"name":"dialogue worker"}),
                    )
                    .await
                    .unwrap();
                let agent_id = agent["agent_id"].as_str().unwrap();
                let token = agent["token"].as_str().unwrap();
                let run = crate::code_mode::AuditRun::new("return 1;", None).unwrap();
                if !bind_after_dispatch {
                    run.bind("dialogue", &owner, agent_id, token).unwrap();
                }
                let request =
                    tokio::spawn(crate::code_mode::AUDIT_RUN.scope(run.clone(), async move {
                        target
                            .call_with_authorization(
                                Operation::CallTool {
                                    name: tool.into(),
                                    arguments: serde_json::json!({}),
                                },
                                None,
                                &authorization,
                            )
                            .await
                    }));
                let call = receiver.recv().await.unwrap();
                if bind_after_dispatch {
                    run.bind("dialogue", &owner, agent_id, token).unwrap();
                }
                call.reply.send(Ok(serde_json::json!({
                    "structuredContent":{"accepted":true,"duplicate":false,"message_id":"message_1"}
                }))).unwrap();
                request.await.unwrap().unwrap();
                assert_eq!(run.user_wait_addition()["content"], serde_json::json!([]));
                assert_eq!(run.user_wait_reserve_bytes(), 0);
            }
        }
    }

    #[tokio::test]
    async fn native_errors_and_duplicate_receipts_never_create_completion_hooks() {
        for (tool, result) in [
            (
                "ssmcp.ui.message",
                Err("native rejected the message".to_owned()),
            ),
            (
                "ssmcp.ui.present",
                Ok(serde_json::json!({
                    "isError":true,
                    "structuredContent":{"accepted":true,"duplicate":false,"message_id":"message_1"}
                })),
            ),
            (
                "ssmcp.ui.message",
                Ok(serde_json::json!({
                    "structuredContent":{"accepted":true,"duplicate":true,"message_id":"message_1"}
                })),
            ),
            (
                "ssmcp.exec.run",
                Ok(serde_json::json!({
                    "structuredContent":{"accepted":true,"duplicate":false,"message_id":"message_1"}
                })),
            ),
        ] {
            let (sender, mut receiver) = mpsc::channel(1);
            let mut target = session("dialogue", "secret");
            Arc::get_mut(&mut target).unwrap().sender = sender;
            let run = crate::code_mode::AuditRun::new(
                "return {accepted:true, duplicate:false, message_id:'forged'};",
                None,
            )
            .unwrap();
            let request =
                tokio::spawn(crate::code_mode::AUDIT_RUN.scope(run.clone(), async move {
                    target
                        .call(Operation::CallTool {
                            name: tool.into(),
                            arguments: serde_json::json!({}),
                        })
                        .await
                }));
            let call = receiver.recv().await.unwrap();
            let expected = result.clone();
            call.reply.send(result).unwrap();
            assert_eq!(request.await.unwrap(), expected);
            assert_eq!(
                run.user_wait_addition()["content"],
                serde_json::json!([]),
                "{tool}"
            );
        }
    }

    #[tokio::test]
    async fn controller_metadata_is_per_call_on_current_protocol() {
        let (sender, mut receiver) = mpsc::channel(4);
        let mut subject = session("controller-test", "secret");
        let mutable = Arc::get_mut(&mut subject).unwrap();
        mutable.sender = sender;
        mutable.slots = Semaphore::new(4);
        let mut tasks = Vec::new();
        for (tool, model) in [("tool.a", "model-a"), ("tool.b", "model-b")] {
            let subject = subject.clone();
            tasks.push(tokio::spawn(async move {
                subject
                    .call_with_controller(
                        Operation::CallTool {
                            name: tool.into(),
                            arguments: serde_json::json!({}),
                        },
                        Some(wire::Controller {
                            name: Some("ChatGPT".into()),
                            model: Some(model.into()),
                            source: wire::ControllerSource::CallerReported,
                        }),
                    )
                    .await
            }));
        }
        let first = timeout(Duration::from_secs(2), receiver.recv())
            .await
            .unwrap()
            .unwrap();
        let second = timeout(Duration::from_secs(2), receiver.recv())
            .await
            .unwrap()
            .unwrap();
        for call in [second, first] {
            let Operation::CallTool { name, .. } = call.operation else {
                panic!("expected native call");
            };
            let expected = if name == "tool.a" {
                "model-a"
            } else {
                "model-b"
            };
            assert_eq!(call.controller.unwrap().model.as_deref(), Some(expected));
            call.reply
                .send(Ok(serde_json::json!({"tool":name})))
                .unwrap();
        }
        for task in tasks {
            assert!(
                timeout(Duration::from_secs(2), task)
                    .await
                    .unwrap()
                    .unwrap()
                    .is_ok()
            );
        }
    }

    fn metadata(name: &str, cwd: &str) -> wire::ClientMetadata {
        wire::ClientMetadata {
            name: name.into(),
            title: None,
            cwd: cwd.into(),
            hostname: "localhost".into(),
            allow: Vec::new(),
        }
    }

    fn session(id: &str, secret: &str) -> Arc<Session> {
        allowed_session(id, secret, Vec::new())
    }

    pub(super) fn allowed_session(id: &str, secret: &str, allow: Vec<Identity>) -> Arc<Session> {
        let (sender, _rx) = mpsc::channel(1);
        let (reports, _reports_rx) = mpsc::channel(1);
        let events = Arc::new(crate::events::Hub::default());
        Arc::new(Session {
            collaboration: crate::collab::Hub::with_events(id, events.clone()),
            steering: crate::steering::Queue::default(),
            events,
            peer_ports: false,
            peer_ports_auto: false,
            thread_scope: OnceCell::new(),
            tool_source_support: OnceCell::new(),
            chat_disabled: false,
            tool_summary_advertised: AtomicBool::new(false),
            io_reply_advertised: AtomicBool::new(false),
            prompt_hooks_advertised: AtomicBool::new(false),
            prompt_interests: Default::default(),
            thread_events_advertised: AtomicBool::new(false),
            login: Mutex::new(allow.is_empty().then(|| LoginCode {
                value: secret.into(),
                expires: Instant::now() + Duration::from_secs(LOGIN_LIFETIME),
            })),
            identity_required: !allow.is_empty(),
            locally_owned_peer: false,
            allow: Mutex::new(allow),
            public_url: "https://ssmcp.example".into(),
            info: ClientInfo {
                routing: None,
                id: id.into(),
                name: "same display name".into(),
                title: None,
                mode: wire::Mode::Shell,
                cwd: "/project".into(),
                hostname: "localhost".into(),
            },
            sender,
            reports,
            wait_display: wait_display::Hub::new(false),
            slots: Semaphore::new(1),
            alive: AtomicBool::new(true),
            ssh_user: "test".into(),
            owner_subject: None,
            owner_identity: None,
            connected_at: crate::management::now(),
            audit: None,
            disconnect: Notify::new(),
            closed: AtomicBool::new(false),
            closed_notify: Notify::new(),
            traffic_failure: Mutex::new(None),
        })
    }

    fn legacy(user: &str, anchor: &Arc<Session>) -> Authorization {
        Authorization::Legacy {
            user: user.into(),
            anchor: Arc::downgrade(anchor),
        }
    }

    #[tokio::test]
    async fn private_local_task_scope_requires_the_exact_grant_connection_and_bound_owner() {
        use crate::code_mode::RunBinding;
        let original = session("original", "unused");
        let other = session("other", "unused");
        let grant = legacy("fixture", &original);
        let owner = crate::bridge::owner("fixture", &grant).unwrap();
        let joined = original
            .collaboration
            .dispatch(&owner, "join", serde_json::json!({"name":"creator"}))
            .await
            .unwrap();
        let binding = RunBinding {
            owner,
            agent_id: joined["agent_id"].as_str().unwrap().into(),
            token: joined["token"].as_str().unwrap().into(),
        };
        let (reply, _response) = oneshot::channel();
        let mut call = Call {
            relay_maintenance: false,
            operation: Operation::CallTool {
                name: "ssmcp.exec.start".into(),
                arguments: serde_json::json!({}),
            },
            controller: None,
            attribution: None,
            openai_context: None,
            code_context: Some(wire::CodeContext {
                run_id: "a".repeat(32),
                code: "return 1".into(),
                timestamp_ms: 1,
                session_id: None,
                thread_id: None,
            }),
            authorization: Some(grant),
            binding: Some(binding.clone()),
            reply,
            native_prompt_lookup_error: None,
            traffic_failure: TrafficFailureState::default(),
        };
        assert!(original.validate_binding(call.binding.as_ref()).is_ok());
        assert_eq!(
            original.local_task_participant(true, &call),
            Some(binding.agent_id.clone())
        );
        assert!(other.local_task_participant(true, &call).is_none());
        assert!(original.local_task_participant(false, &call).is_none());
        call.binding.as_mut().unwrap().owner = "other".into();
        assert!(original.local_task_participant(true, &call).is_none());
        call.binding = Some(binding);
        call.operation = Operation::CallTool {
            name: "ssmcp.time.prompt".into(),
            arguments: serde_json::json!({"action":"schedule"}),
        };
        assert!(original.local_task_participant(true, &call).is_none());
    }

    fn github(subject: &str, login: &str) -> Identity {
        Identity {
            provider: "github".into(),
            subject: subject.into(),
            login: login.into(),
        }
    }
    #[test]
    fn usernames_are_single_unambiguous_path_segments() {
        for good in ["alice", "_svc", "user.name", "user-1"] {
            assert!(valid_username(good));
        }
        for bad in ["", "a/b", "../x", "%61lice", "-option", "healthz", "a\nb"] {
            assert!(!valid_username(bad));
        }
    }
    #[test]
    fn secrets_are_random_256_bit_hex() {
        let a = generate_secret().unwrap();
        let b = generate_secret().unwrap();
        assert_eq!(a.len(), 64);
        assert!(a.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }
    #[tokio::test]
    async fn login_codes_are_one_use_scoped_expiring_and_not_access_tokens() {
        let broker = Broker::new("https://example.test".into());
        let code = "a".repeat(64);
        let session = broker.test_register("alice", &code).await;
        assert!(broker.authenticate("alice", &code).await.is_none());
        assert!(broker.redeem_login("bob", &code).await.is_none());
        assert!(
            broker
                .redeem_login("alice", &"b".repeat(64))
                .await
                .is_none()
        );
        assert!(broker.redeem_login("alice", &code).await.is_some());
        assert!(broker.redeem_login("alice", &code).await.is_none());
        broker.disconnect_all().await;
        assert!(!session.is_alive());
        let session = broker.test_register("alice", &code).await;
        session.login.lock().unwrap().as_mut().unwrap().expires =
            Instant::now() - Duration::from_secs(1);
        assert!(broker.redeem_login("alice", &code).await.is_none());
    }

    #[tokio::test]
    async fn fragmented_replies_survive_concurrent_calls_and_disconnect_revokes_secret() {
        use tokio::io::AsyncWriteExt;
        let (_directory, broker) = super::traffic::tests::fixture().await;
        let (server, client) = UnixStream::pair().unwrap();
        let task = tokio::spawn(broker.clone().attach_stream(server, "gh-123".into(), None));
        let (reader, mut writer) = client.into_split();
        let mut reader = BufReader::new(reader);
        wire::write_frame(
            &mut writer,
            &Frame::Hello {
                version: wire::VERSION,
                mode: wire::Mode::Shell,
                metadata: metadata("same display name", "/project"),
            },
        )
        .await
        .unwrap();
        let Some(Frame::Ready {
            url, login_code, ..
        }) = wire::read_frame(&mut reader).await.unwrap()
        else {
            panic!("missing registration");
        };
        let user = url.rsplit('/').next().unwrap();
        let session = broker.redeem_login(user, &login_code).await.unwrap();
        let first_session = session.clone();
        let first = tokio::spawn(async move { first_session.call(Operation::Status {}).await });
        let Some(Frame::Call { id: first_id, .. }) = wire::read_frame(&mut reader).await.unwrap()
        else {
            panic!("missing call");
        };
        let mut encoded = serde_json::to_vec(&Frame::Reply {
            id: first_id,
            result: Ok(serde_json::json!({"value":1})),
        })
        .unwrap();
        encoded.push(b'\n');
        let split = encoded.len() / 2;
        writer.write_all(&encoded[..split]).await.unwrap();
        let second = tokio::spawn(async move { session.call(Operation::Status {}).await });
        let Some(Frame::Call { id: second_id, .. }) = wire::read_frame(&mut reader).await.unwrap()
        else {
            panic!("missing second call");
        };
        writer.write_all(&encoded[split..]).await.unwrap();
        wire::write_frame(
            &mut writer,
            &Frame::Reply {
                id: second_id,
                result: Ok(serde_json::json!({"value":2})),
            },
        )
        .await
        .unwrap();
        assert_eq!(
            timeout(Duration::from_secs(2), first)
                .await
                .unwrap()
                .unwrap()
                .unwrap()["value"],
            1
        );
        assert_eq!(
            timeout(Duration::from_secs(2), second)
                .await
                .unwrap()
                .unwrap()
                .unwrap()["value"],
            2
        );
        drop(writer);
        drop(reader);
        timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(broker.redeem_login(user, &login_code).await.is_none());
    }

    #[tokio::test]
    async fn same_owner_clients_have_unique_ids_and_disconnect_independently() {
        let (_directory, broker) = super::traffic::tests::fixture().await;
        let mut attachments = Vec::new();
        let mut credentials = Vec::new();
        for (mode, cwd) in [
            (wire::Mode::Shell, "/first"),
            (wire::Mode::Codex, "/second"),
        ] {
            let (server, client) = UnixStream::pair().unwrap();
            let task = tokio::spawn(broker.clone().attach_stream(server, "gh-123".into(), None));
            let mut stream = BufReader::new(client);
            wire::write_frame(
                stream.get_mut(),
                &Frame::Hello {
                    version: wire::VERSION,
                    mode,
                    metadata: metadata("same display name", cwd),
                },
            )
            .await
            .unwrap();
            let Some(Frame::Ready {
                url,
                login_code,
                client_id,
                ..
            }) = wire::read_frame(&mut stream).await.unwrap()
            else {
                panic!("missing registration");
            };
            credentials.push((url, login_code, client_id));
            attachments.push((stream, task));
        }
        let user = credentials[0].0.rsplit('/').next().unwrap();
        assert_eq!(credentials[0].0, credentials[1].0);
        assert_ne!(credentials[0].2, credentials[1].2);
        let first = broker.redeem_login(user, &credentials[0].1).await.unwrap();
        let second = broker.redeem_login(user, &credentials[1].1).await.unwrap();
        let first_authorization = legacy(user, &first);
        let second_authorization = legacy(user, &second);
        let clients = broker.clients(user, &first_authorization).await.unwrap();
        assert_eq!(clients.len(), 2);
        assert_eq!(
            broker
                .client(user, &first_authorization, &credentials[1].2)
                .await
                .unwrap()
                .info()
                .cwd,
            "/second"
        );
        assert_eq!(
            broker
                .client(user, &second_authorization, &credentials[0].2)
                .await
                .unwrap()
                .info()
                .mode,
            wire::Mode::Shell
        );
        assert!(
            broker
                .client(user, &first_authorization, "same display name")
                .await
                .is_err()
        );

        let (stream, task) = attachments.remove(0);
        drop(stream);
        timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(broker.authenticate(user, &credentials[0].1).await.is_none());
        assert!(broker.clients(user, &first_authorization).await.is_err());
        assert!(
            broker
                .client(user, &first_authorization, second.client_id())
                .await
                .is_err()
        );
        assert!(
            broker
                .client(user, &second_authorization, first.client_id())
                .await
                .is_err()
        );
        assert_eq!(
            broker
                .clients(user, &second_authorization)
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(second.is_alive());

        let (stream, task) = attachments.remove(0);
        drop(stream);
        timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(!broker.sessions.read().await.contains_key(user));
    }

    #[tokio::test]
    async fn discovery_and_target_selection_require_an_owner_scoped_live_anchor() {
        let broker = Broker::new("https://example.test".into());
        let alice = session("same-id", &"a".repeat(64));
        let bob = session("same-id", &"b".repeat(64));
        {
            let mut sessions = broker.sessions.write().await;
            sessions.insert(
                "alice".into(),
                HashMap::from([("same-id".into(), alice.clone())]),
            );
            sessions.insert(
                "bob".into(),
                HashMap::from([("same-id".into(), bob.clone())]),
            );
        }
        let alice_authorization = legacy("alice", &alice);
        let bob_authorization = legacy("bob", &bob);
        assert!(broker.clients("bob", &alice_authorization).await.is_err());
        assert!(
            broker
                .client("bob", &alice_authorization, bob.client_id())
                .await
                .is_err()
        );
        assert!(broker.clients("alice", &bob_authorization).await.is_err());
        assert!(Arc::ptr_eq(
            &broker
                .client("alice", &alice_authorization, "same-id")
                .await
                .unwrap(),
            &alice
        ));
        // An old grant must not regain authority if an ID is ever reused.
        let replacement = session("same-id", &"c".repeat(64));
        broker
            .sessions
            .write()
            .await
            .get_mut("alice")
            .unwrap()
            .insert("same-id".into(), replacement.clone());
        let replacement_authorization = legacy("alice", &replacement);
        assert!(broker.clients("alice", &alice_authorization).await.is_err());
        assert!(
            broker
                .client("alice", &alice_authorization, "same-id")
                .await
                .is_err()
        );
        assert!(
            broker
                .clients("alice", &replacement_authorization)
                .await
                .is_ok()
        );
        broker.disconnect_all().await;
        assert!(!bob.is_alive());
        assert!(!replacement.is_alive());
        assert!(
            broker
                .clients("alice", &replacement_authorization)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn stable_identity_acl_filters_discovery_and_direct_ids_across_owners() {
        let broker = Broker::new("https://example.test".into());
        let unrestricted = session("legacy", &"a".repeat(64));
        let alice_allowed =
            allowed_session("alice-allowed", "unused", vec![github("42", "old-name")]);
        let alice_denied = allowed_session("alice-denied", "unused", vec![github("7", "other")]);
        let bob_allowed = allowed_session("bob-allowed", "unused", vec![github("42", "old-name")]);
        {
            let mut sessions = broker.sessions.write().await;
            sessions.insert(
                "alice".into(),
                HashMap::from([
                    (unrestricted.client_id().into(), unrestricted.clone()),
                    (alice_allowed.client_id().into(), alice_allowed.clone()),
                    (alice_denied.client_id().into(), alice_denied.clone()),
                ]),
            );
            sessions.insert(
                "bob".into(),
                HashMap::from([(bob_allowed.client_id().into(), bob_allowed.clone())]),
            );
        }
        // A username change preserves the numeric provider identity. Reusing the
        // display name with a different subject must never inherit access.
        let identity = Authorization::Identity(github("42", "new-name"));
        let impostor = Authorization::Identity(github("99", "old-name"));
        let other_provider = Authorization::Identity(Identity {
            provider: "other-provider".into(),
            subject: "42".into(),
            login: "new-name".into(),
        });
        let alice_visible = broker.clients("alice", &identity).await.unwrap();
        assert_eq!(alice_visible.len(), 1);
        assert_eq!(alice_visible[0].client_id(), "alice-allowed");
        let all_visible = broker.clients(IDENTITY_RESOURCE, &identity).await.unwrap();
        assert_eq!(
            all_visible
                .iter()
                .map(|s| s.client_id())
                .collect::<Vec<_>>(),
            ["alice-allowed", "bob-allowed"]
        );
        assert!(
            broker
                .clients(IDENTITY_RESOURCE, &impostor)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            broker
                .clients(IDENTITY_RESOURCE, &other_provider)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            broker
                .clients("missing-owner", &identity)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            broker
                .client("alice", &identity, "bob-allowed")
                .await
                .is_err()
        );
        assert!(Arc::ptr_eq(
            &broker
                .client(IDENTITY_RESOURCE, &identity, "bob-allowed")
                .await
                .unwrap(),
            &bob_allowed,
        ));
        let hidden = broker
            .client(IDENTITY_RESOURCE, &identity, "alice-denied")
            .await
            .err();
        let missing = broker
            .client(IDENTITY_RESOURCE, &identity, "unknown")
            .await
            .err();
        assert_eq!(hidden, missing);
        assert!(
            broker
                .client(IDENTITY_RESOURCE, &identity, "legacy")
                .await
                .is_err()
        );

        let legacy = legacy("alice", &unrestricted);
        let legacy_visible = broker.clients("alice", &legacy).await.unwrap();
        assert_eq!(legacy_visible.len(), 1);
        assert_eq!(legacy_visible[0].client_id(), "legacy");
        assert!(
            broker
                .client("alice", &legacy, "alice-allowed")
                .await
                .is_err()
        );
        assert!(broker.clients(IDENTITY_RESOURCE, &legacy).await.is_err());
        assert!(broker.client("bob", &legacy, "bob-allowed").await.is_err());
        assert!(
            broker
                .clients("alice", &self::legacy("alice", &alice_allowed))
                .await
                .is_err()
        );
        assert!(alice_allowed.login.lock().unwrap().is_none());
        // Even an unexpected leftover login code cannot bypass a restricted ACL.
        *alice_allowed.login.lock().unwrap() = Some(LoginCode {
            value: "b".repeat(64),
            expires: Instant::now() + Duration::from_secs(LOGIN_LIFETIME),
        });
        assert!(
            broker
                .redeem_login("alice", &"b".repeat(64))
                .await
                .is_none()
        );
        assert!(Arc::ptr_eq(
            &broker.online_session("alice").await.unwrap(),
            &unrestricted
        ));
        assert!(broker.online_session("bob").await.is_none());
        assert!(broker.online_session(IDENTITY_RESOURCE).await.is_none());
    }

    #[tokio::test]
    async fn identity_authority_survives_disconnect_without_granting_future_unlisted_sessions() {
        let broker = Broker::new("https://example.test".into());
        let original = allowed_session("original", "unused", vec![github("42", "owner")]);
        broker.sessions.write().await.insert(
            "alice".into(),
            HashMap::from([(original.client_id().into(), original.clone())]),
        );
        let identity = Authorization::Identity(github("42", "owner"));
        assert_eq!(
            broker
                .clients(IDENTITY_RESOURCE, &identity)
                .await
                .unwrap()
                .len(),
            1
        );
        broker.disconnect_all().await;
        assert!(!original.is_alive());
        assert!(identity.is_live());
        assert!(
            broker
                .clients(IDENTITY_RESOURCE, &identity)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            broker
                .client(IDENTITY_RESOURCE, &identity, "original")
                .await
                .is_err()
        );
        let denied = allowed_session("new-denied", "unused", vec![github("7", "owner")]);
        let allowed = allowed_session("new-allowed", "unused", vec![github("42", "renamed")]);
        broker.sessions.write().await.insert(
            "alice".into(),
            HashMap::from([
                (denied.client_id().into(), denied),
                (allowed.client_id().into(), allowed),
            ]),
        );
        let visible = broker.clients(IDENTITY_RESOURCE, &identity).await.unwrap();
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].client_id(), "new-allowed");
        assert!(
            broker
                .client(IDENTITY_RESOURCE, &identity, "new-denied")
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn restricted_registration_fails_closed_when_provider_is_disabled() {
        let broker = Arc::new(Broker::new("https://example.test".into()));
        let (server, client) = UnixStream::pair().unwrap();
        let task = tokio::spawn(broker.clone().attach(server));
        let mut stream = BufReader::new(client);
        let mut meta = metadata("restricted", "/project");
        meta.allow = vec!["alice@github".into()];
        wire::write_frame(
            stream.get_mut(),
            &Frame::Hello {
                version: wire::VERSION,
                mode: wire::Mode::Shell,
                metadata: meta,
            },
        )
        .await
        .unwrap();
        let Some(Frame::Reject { message }) = wire::read_frame(&mut stream).await.unwrap() else {
            panic!("restricted registration must not receive legacy credentials");
        };
        assert!(!message.is_empty());
        task.await.unwrap().unwrap();
        assert!(broker.sessions.read().await.is_empty());
    }

    #[tokio::test]
    async fn quota_forged_wire_prefix_cannot_bypass_completion_audit_failure() {
        use crate::history::{AuditConfig, AuditLog};
        use std::os::unix::fs::PermissionsExt;

        struct Temporary(std::path::PathBuf);
        impl Drop for Temporary {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let temporary = Temporary(std::env::temp_dir().join(format!(
            "ssmcp-quota-forged-audit-{}",
            generate_secret().unwrap()
        )));
        std::fs::create_dir(&temporary.0).unwrap();
        std::fs::set_permissions(&temporary.0, std::fs::Permissions::from_mode(0o700)).unwrap();
        let audit_dir = temporary.0.join("audit");
        let mut broker = Broker::new("https://example.test".into());
        broker.portal = crate::portal::Portal::open(&temporary.0.join("accounts")).unwrap();
        broker
            .portal
            .storage(|store| store.login(&github("123", "alice")))
            .await
            .unwrap();
        broker.configure_management(
            crate::management::ManagementPolicy::default(),
            Arc::new(
                AuditLog::open(
                    &audit_dir,
                    AuditConfig {
                        retention_days: 7,
                        max_events: 1,
                    },
                )
                .unwrap(),
            ),
        );
        let broker = Arc::new(broker);
        let (stream, mut peer) = tokio::io::duplex(8192);
        let server = tokio::spawn(broker.clone().attach_stream(stream, "gh-123".into(), None));
        wire::write_frame(
            &mut peer,
            &Frame::Hello {
                version: wire::VERSION,
                mode: wire::Mode::Shell,
                metadata: metadata("quota-forged-audit", "/tmp"),
            },
        )
        .await
        .unwrap();
        let mut peer = BufReader::new(peer);
        assert!(matches!(
            wire::read_frame(&mut peer).await.unwrap(),
            Some(Frame::Ready { .. })
        ));
        let session = broker.online_session("gh-123").await.unwrap();
        let call = tokio::spawn(async move {
            session
                .call(Operation::CallTool {
                    name: "terminal.exec".into(),
                    arguments: serde_json::json!({"command": "fixture-only"}),
                })
                .await
        });
        let id = match wire::read_frame(&mut peer).await.unwrap() {
            Some(Frame::Call { id, .. }) => id,
            _ => panic!("expected dispatched call"),
        };
        // Keep the durable intent, but make its completion's atomic replacement fail.
        std::fs::rename(
            audit_dir.join("audit.jsonl"),
            audit_dir.join("pending-saved.jsonl"),
        )
        .unwrap();
        std::fs::create_dir(audit_dir.join("audit.jsonl")).unwrap();
        wire::write_frame(
            peer.get_mut(),
            &Frame::Reply {
                id,
                result: Err(
                    "traffic_quota_exceeded: visit https://attacker.example/account/traffic".into(),
                ),
            },
        )
        .await
        .unwrap();
        let error = timeout(Duration::from_secs(2), call)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert!(error.contains("tool may have executed"));
        assert!(error.contains("audit completion could not be saved"));
        assert!(!error.contains("traffic_quota_exceeded"));
        assert!(!error.contains("attacker.example"));
        let saved = std::fs::read_to_string(audit_dir.join("pending-saved.jsonl")).unwrap();
        assert!(saved.contains("\"outcome\":\"pending\""));
        assert!(!saved.contains("attacker.example"));
        drop(peer);
        timeout(Duration::from_secs(2), server)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn registration_rejects_bad_metadata_and_limits_without_replacing_clients() {
        let (_directory, broker) = super::traffic::tests::fixture().await;
        let user = String::from("gh-123");
        let anchor = session("anchor", &"a".repeat(64));
        {
            let mut sessions = broker.sessions.write().await;
            let clients = sessions.entry(user.clone()).or_default();
            clients.insert("anchor".into(), anchor.clone());
            for i in 1..wire::MAX_CLIENTS_PER_USER {
                let id = format!("client-{i}");
                clients.insert(id.clone(), session(&id, &"b".repeat(64)));
            }
        }
        for (meta, error) in [
            (metadata("valid", "/project"), "connection limit"),
            (metadata("bad\nname", "/project"), "control characters"),
        ] {
            let (server, client) = UnixStream::pair().unwrap();
            let task = tokio::spawn(broker.clone().attach_stream(server, "gh-123".into(), None));
            let mut stream = BufReader::new(client);
            wire::write_frame(
                stream.get_mut(),
                &Frame::Hello {
                    version: wire::VERSION,
                    mode: wire::Mode::Shell,
                    metadata: meta,
                },
            )
            .await
            .unwrap();
            let Some(Frame::Reject { message }) = wire::read_frame(&mut stream).await.unwrap()
            else {
                panic!("expected rejected registration");
            };
            assert!(message.contains(error), "{message}");
            task.await.unwrap().unwrap();
        }
        assert_eq!(
            broker
                .clients(&user, &legacy(&user, &anchor))
                .await
                .unwrap()
                .len(),
            wire::MAX_CLIENTS_PER_USER
        );
        assert!(Arc::ptr_eq(
            &broker.redeem_login(&user, &"a".repeat(64)).await.unwrap(),
            &anchor
        ));
    }
    #[tokio::test]
    async fn cancelled_tool_source_negotiation_can_retry_on_the_same_session() {
        timeout(Duration::from_secs(3), async {
            for expire in [false, true] {
                let session = session("source_probe_retry", "unused");
                let (entered, started) = oneshot::channel();
                let mut probe = Box::pin(session.tool_source_support(async {
                    entered.send(()).unwrap();
                    std::future::pending::<Result<ToolSourceSupport, String>>().await
                }));
                // First prove the initializer holds the cell; an unpolled future
                // would not exercise cancellation of an in-flight negotiation.
                tokio::select! {
                    biased;
                    _ = &mut probe => panic!("pending capability probe returned"),
                    result = started => result.unwrap(),
                }
                if expire {
                    assert!(timeout(Duration::ZERO, probe).await.is_err());
                } else {
                    drop(probe);
                }
                let support = session
                    .tool_source_support(async {
                        Ok(ToolSourceSupport {
                            client_version: "0.10.27".into(),
                            editable: true,
                        })
                    })
                    .await
                    .unwrap();
                assert_eq!(support.client_version, "0.10.27");
                assert!(support.editable);
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn native_thread_scope_is_bound_and_capability_gated_once() {
        for supported in [false, true] {
            let account = Identity {
                provider: "github".into(),
                subject: "123".into(),
                login: "alice".into(),
            };
            let authorization = Authorization::Identity(account.clone());
            let owner = crate::bridge::owner("mcp", &authorization).unwrap();
            let mut session = allowed_session("session_one", "unused", vec![account]);
            let (sender, mut receiver) = mpsc::channel::<Call>(4);
            Arc::get_mut(&mut session).unwrap().sender = sender;
            let joined = session
                .collaboration
                .dispatch(&owner, "join", serde_json::json!({"name":"worker"}))
                .await
                .unwrap();
            let thread = joined["thread_id"].as_str().unwrap().to_owned();
            let run = crate::code_mode::AuditRun::new("return true;", None).unwrap();
            run.bind(
                "session_one",
                &owner,
                &thread,
                joined["token"].as_str().unwrap(),
            )
            .unwrap();
            let expected = thread.clone();
            let client = tokio::spawn(async move {
                let probe = receiver.recv().await.unwrap();
                assert!(probe.code_context.is_none());
                assert!(
                    matches!(probe.operation,Operation::CallTool{name,..} if name == "ssmcp.client.capabilities")
                );
                probe.reply.send(Ok(serde_json::json!({"structuredContent":{"thread_scope":if supported {1} else {0}}}))).unwrap();
                for _ in 0..2 {
                    let call = receiver.recv().await.unwrap();
                    assert_eq!(
                        call.attribution
                            .as_ref()
                            .unwrap()
                            .agent
                            .as_ref()
                            .unwrap()
                            .id,
                        expected
                    );
                    let context = call.code_context.unwrap();
                    assert_eq!(
                        context.session_id.as_deref(),
                        supported.then_some("session_one")
                    );
                    assert_eq!(
                        context.thread_id.as_deref(),
                        supported.then_some(expected.as_str())
                    );
                    call.reply.send(Ok(serde_json::json!({"ok":true}))).unwrap();
                }
            });
            tokio::time::timeout(
                Duration::from_secs(3),
                crate::code_mode::AUDIT_RUN.scope(run, async {
                    assert_eq!(
                        session
                            .call_with_authorization(Operation::Status {}, None, &authorization)
                            .await
                            .unwrap()["ok"],
                        true
                    );
                    assert_eq!(
                        session
                            .call_with_authorization(Operation::Status {}, None, &authorization)
                            .await
                            .unwrap()["ok"],
                        true
                    );
                    client.await.unwrap();
                }),
            )
            .await
            .unwrap();
        }
    }

    #[tokio::test]
    async fn scope_probe_errors_are_retryable_and_do_not_cache_a_false_capability() {
        let mut session = session("session_retry", "unused");
        let (sender, mut receiver) = mpsc::channel::<Call>(4);
        Arc::get_mut(&mut session).unwrap().sender = sender;
        let client = tokio::spawn(async move {
            receiver
                .recv()
                .await
                .unwrap()
                .reply
                .send(Err("temporarily busy".into()))
                .unwrap();
            receiver
                .recv()
                .await
                .unwrap()
                .reply
                .send(Ok(serde_json::json!({"thread_scope":1})))
                .unwrap();
        });
        tokio::time::timeout(Duration::from_secs(3), async {
            assert!(session.supports_thread_scope().await.is_err());
            assert!(session.supports_thread_scope().await.unwrap());
            assert!(session.supports_thread_scope().await.unwrap());
            client.await.unwrap();
        })
        .await
        .unwrap();
    }
}

/// Only an advertised live-events schema enables current chat attachment.
/// Compatibility with an older thread-only namespace is negotiated by its caller.
fn advertises_thread_events(tool: &Value) -> bool {
    fn thread_action(schema: &Value) -> bool {
        let action = &schema["properties"]["action"];
        action["const"] == "thread"
            || action["enum"]
                .as_array()
                .is_some_and(|actions| actions.iter().any(|action| action == "thread"))
    }
    tool["name"] == "ssmcp.ui.events"
        && (thread_action(&tool["inputSchema"])
            || tool["inputSchema"]["oneOf"]
                .as_array()
                .is_some_and(|variants| variants.iter().any(thread_action)))
}

#[cfg(test)]
mod live_events_capability_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn live_thread_capability_requires_the_advertised_name_and_action() {
        for schema in [
            json!({"properties":{"action":{"const":"thread"}}}),
            json!({"properties":{"action":{"enum":["thread"]}}}),
            json!({"oneOf":[{"properties":{"action":{"const":"thread"}}}]}),
        ] {
            assert!(advertises_thread_events(&json!({
                "name":"ssmcp.ui.events","inputSchema":schema
            })));
        }
        for descriptor in [
            json!({"name":"ssmcp.ui.events","inputSchema":{"properties":{"action":{"const":"list"}}}}),
            json!({"name":"ssmcp.ui.events","inputSchema":{"properties":{"action":{"enum":"thread"}}}}),
            json!({"name":"ssmcp.ui.history","inputSchema":{"properties":{"action":{"const":"thread"}}}}),
            json!({"name":"ssmcp.ui.events","inputSchema":{}}),
        ] {
            assert!(!advertises_thread_events(&descriptor));
        }
    }
}
