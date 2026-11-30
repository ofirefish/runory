//! Unified `SessionTransport` abstraction for Agent V3.
//!
//! Eliminates the Direct/JumpHost vs Bastion split by routing all Agent V3
//! primitives (`exec.run`, `fs.*`, host discovery, session validation) through
//! one capability-aware transport interface.

use std::sync::Arc;

use async_trait::async_trait;
use tokio::sync::watch;
use uuid::Uuid;

use crate::connection::BastionSessionBridge;
use crate::domain::{AppError, AppResult, SessionId};
use crate::ssh::{RemoteCommand, RemoteExecResult, ServerSessionManager, SftpChannel};

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TransportCapabilities {
    pub supports_exec_channel: bool,
    pub supports_sftp: bool,
    pub supports_pty_fallback: bool,
    pub max_concurrent_exec: usize,
}

#[async_trait]
pub(crate) trait SessionTransport: Send + Sync {
    async fn profile_id(&self, session_id: SessionId) -> AppResult<Uuid>;
    #[allow(dead_code)]
    async fn capabilities(&self, session_id: SessionId) -> AppResult<TransportCapabilities>;
    async fn exec_cancellable(
        &self,
        session_id: SessionId,
        command: RemoteCommand,
        cancellation: watch::Receiver<bool>,
    ) -> AppResult<RemoteExecResult>;
    async fn sftp(&self, session_id: SessionId) -> AppResult<Arc<SftpChannel>>;
}

/// Production transport unifying Direct SSH / Single-Hop JumpHost (`ServerSessionManager`)
/// and Enterprise Bastion sessions (`BastionSessionBridge`).
pub(crate) struct UnifiedSessionTransport<'a> {
    ssh: &'a ServerSessionManager,
    bastion: Option<&'a BastionSessionBridge>,
}

impl<'a> UnifiedSessionTransport<'a> {
    pub(crate) fn new(
        ssh: &'a ServerSessionManager,
        bastion: Option<&'a BastionSessionBridge>,
    ) -> Self {
        Self { ssh, bastion }
    }

    async fn is_bastion(&self, session_id: SessionId) -> bool {
        if self.ssh.has(session_id).await {
            return false;
        }
        match self.bastion {
            Some(bridge) => bridge.has(session_id).await,
            None => false,
        }
    }
}

#[async_trait]
impl<'a> SessionTransport for UnifiedSessionTransport<'a> {
    async fn profile_id(&self, session_id: SessionId) -> AppResult<Uuid> {
        if self.ssh.has(session_id).await {
            return self.ssh.profile_id(session_id).await;
        }
        if let Some(bridge) = self.bastion {
            if bridge.has(session_id).await {
                return bridge.profile_id(session_id).await;
            }
        }
        Err(AppError::SessionNotFound)
    }

    async fn capabilities(&self, session_id: SessionId) -> AppResult<TransportCapabilities> {
        if self.ssh.has(session_id).await {
            return Ok(TransportCapabilities {
                supports_exec_channel: true,
                supports_sftp: true,
                supports_pty_fallback: true,
                max_concurrent_exec: 4,
            });
        }
        if let Some(bridge) = self.bastion {
            if bridge.has(session_id).await {
                return Ok(TransportCapabilities {
                    supports_exec_channel: true,
                    supports_sftp: true,
                    supports_pty_fallback: false,
                    max_concurrent_exec: 2,
                });
            }
        }
        Err(AppError::SessionNotFound)
    }

    async fn exec_cancellable(
        &self,
        session_id: SessionId,
        command: RemoteCommand,
        cancellation: watch::Receiver<bool>,
    ) -> AppResult<RemoteExecResult> {
        if self.is_bastion(session_id).await {
            let bridge = self.bastion.ok_or(AppError::SessionNotFound)?;
            return bridge
                .exec_cancellable(session_id, command, cancellation)
                .await;
        }
        self.ssh
            .exec_cancellable(session_id, command, cancellation)
            .await
    }

    async fn sftp(&self, session_id: SessionId) -> AppResult<Arc<SftpChannel>> {
        if self.is_bastion(session_id).await {
            let bridge = self.bastion.ok_or(AppError::SessionNotFound)?;
            return bridge.sftp_channel_or_open(session_id).await;
        }
        self.ssh.sftp_channel_or_open(session_id).await
    }
}
