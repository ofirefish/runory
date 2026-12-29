use tauri::State;

use crate::domain::AppResult;
use crate::mcp::{
    ServerMcpConfigureRequest, ServerMcpEndpointStatus, ServerMcpPortRequest,
    ServerMcpRotateTokenRequest, ServerMcpService, ServerMcpStatusRequest, ServerMcpTokenReveal,
};

#[tauri::command]
pub async fn server_mcp_list(
    server_mcp: State<'_, ServerMcpService>,
) -> AppResult<Vec<ServerMcpEndpointStatus>> {
    server_mcp.list_statuses().await
}

#[tauri::command]
pub async fn server_mcp_status(
    request: ServerMcpStatusRequest,
    server_mcp: State<'_, ServerMcpService>,
) -> AppResult<ServerMcpEndpointStatus> {
    server_mcp.status_for_profile(request.profile_id).await
}

#[tauri::command]
pub async fn server_mcp_configure(
    request: ServerMcpConfigureRequest,
    server_mcp: State<'_, ServerMcpService>,
) -> AppResult<ServerMcpEndpointStatus> {
    server_mcp.configure_server(request).await
}

#[tauri::command]
pub async fn server_mcp_rotate_token(
    request: ServerMcpRotateTokenRequest,
    server_mcp: State<'_, ServerMcpService>,
) -> AppResult<ServerMcpEndpointStatus> {
    server_mcp.rotate_token(request.profile_id).await
}

#[tauri::command]
pub async fn server_mcp_reveal_token(
    request: ServerMcpStatusRequest,
    server_mcp: State<'_, ServerMcpService>,
) -> AppResult<ServerMcpTokenReveal> {
    server_mcp.reveal_token(request.profile_id).await
}

#[tauri::command]
pub async fn server_mcp_update_port(
    request: ServerMcpPortRequest,
    server_mcp: State<'_, ServerMcpService>,
) -> AppResult<u16> {
    server_mcp.update_port(request.port).await
}
