//! Blocking-free Unix socket client shared by CLI, TUI, and desktop shell.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use relaydeck_protocol::{
    ApiError, ApiResult, DaemonStatus, PingResult, RpcRequest, RpcResponse, method,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

#[derive(Debug, Error)]
pub enum ClientError {
    #[error("daemon is unavailable: {0}")]
    Unavailable(String),
    #[error("daemon request failed: {0}")]
    Api(#[from] ApiError),
    #[error("daemon I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid daemon response: {0}")]
    Protocol(String),
    #[error("request timed out")]
    Timeout,
}

pub type ClientResult<T> = std::result::Result<T, ClientError>;

#[derive(Debug, Clone)]
pub struct Client {
    socket_path: PathBuf,
    next_id: Arc<AtomicU64>,
    timeout: Duration,
}

impl Client {
    pub fn new(socket_path: impl Into<PathBuf>) -> Self {
        Self {
            socket_path: socket_path.into(),
            next_id: Arc::new(AtomicU64::new(1)),
            timeout: Duration::from_secs(15),
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub async fn ping(&self) -> ClientResult<PingResult> {
        self.call(method::PING, &serde_json::json!({})).await
    }

    pub async fn status(&self) -> ClientResult<DaemonStatus> {
        self.call(method::STATUS, &serde_json::json!({})).await
    }

    pub async fn shutdown(&self) -> ClientResult<()> {
        self.call::<serde_json::Value, _>(method::SHUTDOWN, &serde_json::json!({}))
            .await?;
        Ok(())
    }

    pub async fn call<T, P>(&self, method: &str, params: &P) -> ClientResult<T>
    where
        T: DeserializeOwned,
        P: Serialize + ?Sized,
    {
        let response = self.call_value(method, params).await?;
        response.into_result().map_err(ClientError::from)
    }

    pub async fn call_value<P>(&self, method: &str, params: &P) -> ClientResult<RpcResponse>
    where
        P: Serialize + ?Sized,
    {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let request = RpcRequest {
            id,
            method: method.to_string(),
            params: serde_json::to_value(params)
                .map_err(|error| ClientError::Protocol(format!("serialize request: {error}")))?,
        };
        let mut payload = serde_json::to_vec(&request)
            .map_err(|error| ClientError::Protocol(format!("serialize envelope: {error}")))?;
        payload.push(b'\n');

        let stream = tokio::time::timeout(self.timeout, UnixStream::connect(&self.socket_path))
            .await
            .map_err(|_| ClientError::Timeout)?
            .map_err(|error| {
                ClientError::Unavailable(format!(
                    "cannot connect to {}: {error}",
                    self.socket_path.display()
                ))
            })?;
        let (read_half, mut write_half) = stream.into_split();
        tokio::time::timeout(self.timeout, write_half.write_all(&payload))
            .await
            .map_err(|_| ClientError::Timeout)??;
        tokio::time::timeout(self.timeout, write_half.flush())
            .await
            .map_err(|_| ClientError::Timeout)??;

        let mut reader = BufReader::new(read_half);
        let mut line = String::new();
        let bytes = tokio::time::timeout(self.timeout, reader.read_line(&mut line))
            .await
            .map_err(|_| ClientError::Timeout)??;
        if bytes == 0 {
            return Err(ClientError::Protocol(
                "daemon closed the connection without a response".into(),
            ));
        }
        let response: RpcResponse = serde_json::from_str(&line)
            .map_err(|error| ClientError::Protocol(format!("decode response: {error}")))?;
        if response.id != id {
            return Err(ClientError::Protocol(format!(
                "response id {} does not match request id {id}",
                response.id
            )));
        }
        Ok(response)
    }

    pub async fn wait_until_ready(&self, timeout: Duration) -> ClientResult<PingResult> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            match self.ping().await {
                Ok(ping) => return Ok(ping),
                Err(error) => {
                    if tokio::time::Instant::now() >= deadline {
                        return Err(error);
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
    }
}

pub fn value_or_default<T: DeserializeOwned + Default>(response: RpcResponse) -> ApiResult<T> {
    if response
        .result
        .as_ref()
        .is_some_and(|value| value.is_null())
    {
        return Ok(T::default());
    }
    response.into_result()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn response_error_is_preserved() {
        let response = RpcResponse::failure(7, ApiError::unauthorized());
        let error = response
            .into_result::<serde_json::Value>()
            .expect_err("unauthorized response should fail");
        assert_eq!(error.code, relaydeck_protocol::ErrorCode::Unauthorized);
    }
}
