//! A live filesystem shell over the existing MCP HTTP session transport.

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use tokio::sync::RwLock;

use crate::mcp;

/// A remote namespace exposes one shell, rather than one MCP endpoint per mount.
pub struct ShellSession {
    session: RwLock<Option<mcp::Session>>,
}

impl ShellSession {
    pub async fn connect(endpoint: &str, bearer_token: &str) -> Result<Self> {
        ensure!(
            !bearer_token.is_empty() && bearer_token.bytes().all(|byte| byte.is_ascii_graphic()),
            "invalid MCP authorization token"
        );
        // Remote requests never opt into the private bridge's automatic retry.
        let session = mcp::connect_filesystem(endpoint, bearer_token).await?;
        Ok(Self {
            session: RwLock::new(Some(session)),
        })
    }

    /// Return the original CallToolResult, including isError and structuredContent.
    pub async fn command(&self, command: &str) -> Result<Value> {
        let session = self.session.read().await;
        let session = session
            .as_ref()
            .context("remote filesystem session is closed")?;
        mcp::shell(session.peer(), command).await
    }

    pub async fn shutdown(&self) -> Result<()> {
        if let Some(session) = self.session.write().await.take() {
            session
                .cancel()
                .await
                .context("closing filesystem session")?;
        }
        Ok(())
    }
}
