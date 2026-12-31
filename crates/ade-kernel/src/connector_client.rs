use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Stdio};

const MAX_RPC_FRAME_BYTES: usize = 1024 * 1024;

use ade_proto::{
    ConnectorCapabilities, ExternalTicketSnapshot, JsonRpcRequest, JsonRpcResponse,
    LogicalOperation, WritebackOutcome,
};
use serde_json::json;

use crate::error::KernelError;

/// Out-of-process JSON-RPC 2.0 ticket connector client.
/// Passes auth tokens EXCLUSIVELY over stdin `initialize` (ZERO secret env vars!).
pub struct JsonRpcTicketClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
    capabilities: ConnectorCapabilities,
}

impl JsonRpcTicketClient {
    pub fn spawn_and_initialize(
        binary: &Path,
        args: &[&str],
        auth_token_over_stdin: Option<&str>,
    ) -> Result<Self, KernelError> {
        Self::spawn_and_initialize_with_params(
            binary,
            args,
            json!({
                "protocol_version": "2.0",
                "auth_token": auth_token_over_stdin,
            }),
        )
    }

    pub fn spawn_and_initialize_with_params(
        binary: &Path,
        args: &[&str],
        init_params: serde_json::Value,
    ) -> Result<Self, KernelError> {
        let mut cmd = ade_proto::os::command(binary);
        cmd.args(args)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        for k in ["PATH", "HOME", "TMPDIR", "SystemRoot", "PATHEXT", "TEMP"] {
            if let Ok(v) = std::env::var(k) {
                cmd.env(k, v);
            }
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| KernelError::Connector(format!("spawn connector failed: {e}")))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| KernelError::Connector("missing child stdin".to_string()))?;
        let stdout = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| KernelError::Connector("missing child stdout".to_string()))?,
        );

        let mut client = Self {
            child,
            stdin,
            stdout,
            next_id: 1,
            capabilities: ConnectorCapabilities {
                protocol_version: "2.0".to_string(),
                provider: "unknown".to_string(),
                supports_idempotency_key: false,
                supports_query_result: false,
                supports_conditional_update: false,
            },
        };

        let init_res = client.call("initialize", init_params)?;
        client.capabilities = serde_json::from_value(init_res)
            .map_err(|e| KernelError::Connector(format!("invalid capabilities: {e}")))?;
        Ok(client)
    }

    pub fn capabilities(&self) -> &ConnectorCapabilities {
        &self.capabilities
    }

    pub fn call(&mut self, method: &str, params: serde_json::Value) -> Result<serde_json::Value, KernelError> {
        let id = self.next_id;
        self.next_id += 1;
        let req = JsonRpcRequest::new(id, method, params);
        let line = serde_json::to_string(&req)?;
        writeln!(self.stdin, "{line}")
            .map_err(|e| KernelError::Connector(format!("write stdin failed: {e}")))?;
        self.stdin
            .flush()
            .map_err(|e| KernelError::Connector(format!("flush stdin failed: {e}")))?;

        let mut resp_bytes = Vec::new();
        let mut limited = (&mut self.stdout).take((MAX_RPC_FRAME_BYTES + 1) as u64);
        let n = limited
            .read_until(b'\n', &mut resp_bytes)
            .map_err(|e| KernelError::Connector(format!("read stdout failed: {e}")))?;
        if n == 0 {
            return Err(KernelError::Connector(
                "connector closed stdout unexpectedly".to_string(),
            ));
        }
        if resp_bytes.len() > MAX_RPC_FRAME_BYTES {
            return Err(KernelError::Connector(
                "connector response frame exceeded 1 MiB limit".to_string(),
            ));
        }
        let resp_line = String::from_utf8_lossy(&resp_bytes);
        let resp: JsonRpcResponse = serde_json::from_str(resp_line.trim())?;
        if resp.id != id {
            return Err(KernelError::Connector(format!(
                "JSON-RPC id mismatch: expected {id}, got {}",
                resp.id
            )));
        }
        if let Some(err) = resp.error {
            let safe_msg: String = err.message.chars().take(240).collect();
            return Err(KernelError::Connector(format!(
                "JSON-RPC error {}: {safe_msg}",
                err.code
            )));
        }
        resp.result
            .ok_or_else(|| KernelError::Connector("empty JSON-RPC result".to_string()))
    }

    pub fn list_tickets(&mut self) -> Result<Vec<ExternalTicketSnapshot>, KernelError> {
        let val = self.call("list_tickets", json!({}))?;
        Ok(serde_json::from_value(val)?)
    }

    pub fn writeback(&mut self, op: &LogicalOperation) -> Result<WritebackOutcome, KernelError> {
        let val = self.call("writeback", serde_json::to_value(op)?)?;
        Ok(serde_json::from_value(val)?)
    }

    pub fn query_operation(&mut self, operation_id: &str) -> Result<Option<WritebackOutcome>, KernelError> {
        let val = self.call("query_operation", json!({ "operation_id": operation_id }))?;
        Ok(serde_json::from_value(val)?)
    }
}

impl Drop for JsonRpcTicketClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
