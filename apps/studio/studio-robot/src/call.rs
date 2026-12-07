//! Typed calls over the robot's JSON-RPC contract.
//!
//! A caller builds one of `duck-ipc-proto`'s [`Call`] values and never a JSON
//! envelope. The method name and its parameters are paired by the protocol
//! crate, and this module is the only place a call becomes the
//! `(method, params)` pair [`RpcClient::call`] takes.

use std::time::Duration;

use duck_ipc_proto::{
    Call, DoParams, Id, IntentResult, LoadPolicyParams, PoliciesResult, PolicyFetchParams,
    PolicyFetchResult, Request, SkillNameParams, SkillParams, SkillsResult,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use studio_core::{Error, ErrorCode, Result};
use tracing::debug;

use crate::rpc::RpcClient;
use crate::transport::{ControlTransport, SessionInfo};

/// How long a typed call waits for its answer unless the caller overrides it.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// One robot connection, addressed by `duck-ipc-proto`'s typed [`Call`] values.
///
/// This is a thin layer over [`RpcClient`]: it owns the reply table and the
/// transport, and exposes the methods the app asks for by name. A call that
/// `duck-ipc-proto` does not model can still go through [`Self::call`], but it
/// takes a [`Call`] too — no public method here builds a JSON string.
pub struct RobotClient {
    rpc: RpcClient,
    timeout: Duration,
}

impl RobotClient {
    pub fn new(rpc: RpcClient) -> Self {
        Self {
            rpc,
            timeout: DEFAULT_TIMEOUT,
        }
    }

    /// A client whose calls give up after `timeout`. The transport's pump keeps
    /// running; only the waiting reply is abandoned.
    pub fn with_timeout(rpc: RpcClient, timeout: Duration) -> Self {
        Self { rpc, timeout }
    }

    /// Open a transport and return the client and the facts the session learned.
    pub async fn start(transport: Box<dyn ControlTransport>) -> Result<(Self, SessionInfo)> {
        let (rpc, session) = RpcClient::start(transport).await?;
        Ok((Self::new(rpc), session))
    }

    /// The underlying JSON-RPC client, for notifications and transport state.
    pub fn rpc(&self) -> &RpcClient {
        &self.rpc
    }

    /// Send any typed call and return its raw result.
    ///
    /// `duck-ipc-proto` keeps `Call::params` private; [`Request::call`] is its
    /// public typed encoder, so the method and its parameters come from the same
    /// value rather than from a caller that could pair the wrong ones.
    pub async fn call(&self, call: &Call) -> Result<Value> {
        let method = call.method();
        // The id here is not the wire id: `RpcClient` assigns that. Only the
        // method and serialized parameters are read back from the envelope.
        let request = Request::call(Id::Number(0), call);
        let params = request.params.unwrap_or(Value::Null);
        debug!(method, "typed rpc call");
        self.rpc.call(method, params, self.timeout).await
    }

    /// Send a typed call and decode its result as `T`.
    ///
    /// A result that does not fit the expected type is
    /// [`ErrorCode::ProtocolMalformed`]: the wire said something this build
    /// cannot read, which is a protocol failure rather than an internal one.
    pub async fn call_as<T: DeserializeOwned>(&self, call: &Call) -> Result<T> {
        let method = call.method();
        let value = self.call(call).await?;
        serde_json::from_value(value).map_err(|error| {
            Error::with_code(ErrorCode::ProtocolMalformed, format!("{method}: {error}"))
        })
    }

    /// What each policy slot is running, and why a load fell back. `robot.policies`.
    pub async fn policies(&self) -> Result<PoliciesResult> {
        self.call_as(&Call::RobotPolicies).await
    }

    /// Every skill `robot.do` answers to. `robot.skills`.
    pub async fn skills(&self) -> Result<SkillsResult> {
        self.call_as(&Call::RobotSkills).await
    }

    /// Add or replace a skill in the robot's table. `robot.setSkill`.
    pub async fn set_skill(&self, params: SkillParams) -> Result<IntentResult> {
        self.call_as(&Call::RobotSetSkill(params)).await
    }

    /// Take a configured skill out of the table, restoring a built-in. `robot.removeSkill`.
    pub async fn remove_skill(&self, name: impl Into<String>) -> Result<IntentResult> {
        self.call_as(&Call::RobotRemoveSkill(SkillNameParams {
            name: name.into(),
        }))
        .await
    }

    /// Run a one-shot skill, or toggle sit↔stand. `robot.do`.
    pub async fn run_skill(&self, skill: impl Into<String>) -> Result<IntentResult> {
        self.call_as(&Call::RobotDo(DoParams {
            skill: skill.into(),
        }))
        .await
    }

    /// Zero the commanded velocity. Not "go limp". `robot.stop`.
    pub async fn stop(&self) -> Result<IntentResult> {
        self.call_as(&Call::RobotStop).await
    }

    /// Cut power to the joints. `robot.relax`.
    pub async fn relax(&self) -> Result<IntentResult> {
        self.call_as(&Call::RobotRelax).await
    }

    /// Power the joints and ramp to the home pose. `robot.init`.
    pub async fn init(&self) -> Result<IntentResult> {
        self.call_as(&Call::RobotInit).await
    }

    /// Fetch one policy from the Hub into the robot's library. `policy.fetch`.
    pub async fn fetch_policy(&self, params: PolicyFetchParams) -> Result<PolicyFetchResult> {
        self.call_as(&Call::PolicyFetch(params)).await
    }

    /// Load one slot from an absolute path, or reset every slot. `robot.loadPolicy`.
    pub async fn load_policy(&self, params: LoadPolicyParams) -> Result<IntentResult> {
        self.call_as(&Call::RobotLoadPolicy(params)).await
    }
}
