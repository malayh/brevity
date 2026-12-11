use std::collections::BTreeSet;
use std::pin::Pin;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sqlx::Row;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tokio_stream::{Stream, StreamExt};
use tonic::{Request, Response, Status, Streaming};
use uuid::Uuid;

use brevity_core::ids::MachineTag;
use brevity_core::machine_config::{AdvertisedFsRoot, AdvertisedService};
use brevity_proto::machine::machine_service_server::MachineService;
use brevity_proto::machine::{
    machine_frame, server_frame, FsRootInfo, MachineFrame, Ping, ServerFrame, ServiceInfo, Welcome,
};

use crate::control::audit::OwnedAuditEntry;
use crate::control::crypto::sha256_bytes;
use crate::control::AppState;
use crate::machines::registry::MachineStreamEvent;

const HEARTBEAT_INTERVAL_SECS: u32 = 20;

pub struct MachineGrpcService {
    state: AppState,
}

impl MachineGrpcService {
    pub fn new(state: AppState) -> Self {
        Self { state }
    }
}

#[tonic::async_trait]
impl MachineService for MachineGrpcService {
    type SessionStream = Pin<Box<dyn Stream<Item = Result<ServerFrame, Status>> + Send + 'static>>;

    async fn session(
        &self,
        request: Request<Streaming<MachineFrame>>,
    ) -> Result<Response<Self::SessionStream>, Status> {
        let raw_auth = request
            .metadata()
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| Status::unauthenticated("missing authorization metadata"))?;
        let bearer = raw_auth
            .strip_prefix("Bearer ")
            .ok_or_else(|| Status::unauthenticated("expected Bearer machine credential"))?
            .trim();
        if !bearer.starts_with("brv_mach_") {
            return Err(Status::unauthenticated(
                "machine credential brv_mach_ required",
            ));
        }

        let cred_hash = sha256_bytes(bearer.as_bytes());
        let row = sqlx::query(
            "SELECT m.id, m.tenant_id, m.slug, m.ephemeral, m.tags \
             FROM machines m \
             JOIN tenants t ON t.id = m.tenant_id \
             WHERE m.credential_hash = $1 \
               AND t.status = 'active' \
               AND m.revoked_at IS NULL \
               AND m.status != 'revoked'",
        )
        .bind(cred_hash.as_slice())
        .fetch_optional(&self.state.control_pool)
        .await
        .map_err(|e| Status::internal(format!("machine auth lookup failed: {e}")))?
        .ok_or_else(|| Status::unauthenticated("invalid or revoked machine credential"))?;

        let machine_id: Uuid = row.get("id");
        let tenant_id: Uuid = row.get("tenant_id");
        let slug: String = row.get("slug");
        let ephemeral: bool = row.get("ephemeral");
        let existing_tags: Vec<String> = row.get("tags");

        let (tx, rx) = mpsc::channel::<Result<ServerFrame, Status>>(128);
        let session = self.state.machines.register(machine_id, tx.clone());
        let session_id = session.session_id;
        let state = self.state.clone();
        let mut inbound = request.into_inner();

        tokio::spawn(async move {
            let mut remove_now = false;
            let mut ping_seq: u64 = 1;
            let mut ping_tick =
                tokio::time::interval(Duration::from_secs(HEARTBEAT_INTERVAL_SECS as u64));
            ping_tick.tick().await;

            loop {
                tokio::select! {
                    _ = ping_tick.tick() => {
                        if session.is_closed() {
                            break;
                        }
                        let frame = ServerFrame {
                            body: Some(server_frame::Body::Ping(Ping { seq: ping_seq })),
                        };
                        ping_seq = ping_seq.wrapping_add(1);
                        if tx.send(Ok(frame)).await.is_err() {
                            break;
                        }
                    }
                    maybe_msg = inbound.next() => {
                        let Some(msg_res) = maybe_msg else {
                            break;
                        };
                        let Ok(frame) = msg_res else {
                            break;
                        };
                        let Some(body) = frame.body else {
                            continue;
                        };
                        match body {
                            machine_frame::Body::Hello(hello) => {
                                let start = Instant::now();
                                let merged_tags = merge_tags(&existing_tags, &hello.tags);
                                let fs_roots = roots_to_json(&hello.fs_roots);
                                let services = services_to_json(&hello.services);
                                let sys_info = parse_json_object(&hello.system_info_json);
                                let _ = sqlx::query(
                                    "UPDATE machines \
                                     SET status = 'online', \
                                         os = $2, \
                                         arch = $3, \
                                         hostname = $4, \
                                         agent_version = $5, \
                                         tags = $6, \
                                         offered_capabilities = $7, \
                                         fs_roots = $8, \
                                         services = $9, \
                                         system_info = $10, \
                                         last_seen_at = now(), \
                                         disconnected_at = NULL \
                                     WHERE id = $1 AND status != 'revoked'",
                                )
                                .bind(machine_id)
                                .bind(&hello.os)
                                .bind(&hello.arch)
                                .bind(&hello.hostname)
                                .bind(&hello.agent_version)
                                .bind(&merged_tags)
                                .bind(&hello.offered_capabilities)
                                .bind(&fs_roots)
                                .bind(&services)
                                .bind(&sys_info)
                                .execute(&state.control_pool)
                                .await;

                                let _ = tx.send(Ok(ServerFrame {
                                    body: Some(server_frame::Body::Welcome(Welcome {
                                        machine_id: machine_id.to_string(),
                                        slug: slug.clone(),
                                        heartbeat_interval_secs: HEARTBEAT_INTERVAL_SECS,
                                    })),
                                })).await;

                                state.audit_batcher.enqueue(OwnedAuditEntry {
                                    tenant_id: Some(tenant_id),
                                    user_id: None,
                                    agent_id: Some(slug.clone()),
                                    token_id: None,
                                    app_slug: None,
                                    surface: "machine_control",
                                    action: "machine_online".to_owned(),
                                    resource: slug.clone(),
                                    status_code: 200,
                                    latency_ms: start.elapsed().as_millis() as i32,
                                    meta: json!({
                                        "os": hello.os,
                                        "arch": hello.arch,
                                        "offered_capabilities": hello.offered_capabilities,
                                    }),
                                });
                            }
                            machine_frame::Body::CapabilitiesUpdate(upd) => {
                                let valid_tags = filter_valid_tags(&upd.tags);
                                let fs_roots = roots_to_json(&upd.fs_roots);
                                let services = services_to_json(&upd.services);
                                let sys_info = parse_json_object(&upd.system_info_json);
                                let _ = sqlx::query(
                                    "UPDATE machines \
                                     SET tags = $2, \
                                         offered_capabilities = $3, \
                                         fs_roots = $4, \
                                         services = $5, \
                                         system_info = CASE WHEN $6 = '{}'::jsonb THEN system_info ELSE $6 END, \
                                         last_seen_at = now() \
                                     WHERE id = $1 AND status != 'revoked'",
                                )
                                .bind(machine_id)
                                .bind(&valid_tags)
                                .bind(&upd.offered_capabilities)
                                .bind(&fs_roots)
                                .bind(&services)
                                .bind(&sys_info)
                                .execute(&state.control_pool)
                                .await;
                            }
                            machine_frame::Body::Heartbeat(hb) => {
                                let sys_info = parse_json_object(&hb.system_info_json);
                                let _ = sqlx::query(
                                    "UPDATE machines \
                                     SET last_seen_at = now(), \
                                         system_info = CASE WHEN $2 = '{}'::jsonb THEN system_info ELSE $2 END \
                                     WHERE id = $1 AND status = 'online'",
                                )
                                .bind(machine_id)
                                .bind(&sys_info)
                                .execute(&state.control_pool)
                                .await;
                            }
                            machine_frame::Body::GracefulShutdown(gs) => {
                                if gs.remove_if_ephemeral && ephemeral {
                                    remove_now = true;
                                }
                                break;
                            }
                            machine_frame::Body::UnaryResponse(resp) => {
                                session.complete_unary(resp);
                            }
                            machine_frame::Body::StreamOpened(ev) => {
                                session.deliver_stream(ev.stream_id, MachineStreamEvent::Opened(ev)).await;
                            }
                            machine_frame::Body::StreamData(ev) => {
                                session.deliver_stream(ev.stream_id, MachineStreamEvent::Data(ev)).await;
                            }
                            machine_frame::Body::StreamExit(ev) => {
                                session.deliver_stream(ev.stream_id, MachineStreamEvent::Exit(ev)).await;
                            }
                            machine_frame::Body::StreamClose(ev) => {
                                session.deliver_stream(ev.stream_id, MachineStreamEvent::Closed(ev)).await;
                            }
                        }
                    }
                }
            }

            let was_current = state.machines.unregister_if_current(machine_id, session_id);
            session.close_all("machine stream closed");
            if was_current {
                if remove_now {
                    let _ = sqlx::query("DELETE FROM machines WHERE id = $1 AND ephemeral = true")
                        .bind(machine_id)
                        .execute(&state.control_pool)
                        .await;
                    state.audit_batcher.enqueue(OwnedAuditEntry {
                        tenant_id: Some(tenant_id),
                        user_id: None,
                        agent_id: Some(slug.clone()),
                        token_id: None,
                        app_slug: None,
                        surface: "machine_control",
                        action: "machine_ephemeral_removed".to_owned(),
                        resource: slug,
                        status_code: 200,
                        latency_ms: 0,
                        meta: json!({ "machine_id": machine_id }),
                    });
                } else {
                    let _ = sqlx::query(
                        "UPDATE machines \
                         SET status = 'offline', disconnected_at = now() \
                         WHERE id = $1 AND status != 'revoked'",
                    )
                    .bind(machine_id)
                    .execute(&state.control_pool)
                    .await;
                    state.audit_batcher.enqueue(OwnedAuditEntry {
                        tenant_id: Some(tenant_id),
                        user_id: None,
                        agent_id: Some(slug.clone()),
                        token_id: None,
                        app_slug: None,
                        surface: "machine_control",
                        action: "machine_offline".to_owned(),
                        resource: slug,
                        status_code: 200,
                        latency_ms: 0,
                        meta: json!({ "machine_id": machine_id }),
                    });
                }
            }
        });

        Ok(Response::new(Box::pin(ReceiverStream::new(rx))))
    }
}

fn filter_valid_tags(raw: &[String]) -> Vec<String> {
    let mut set = BTreeSet::new();
    for t in raw {
        if let Ok(parsed) = MachineTag::parse(t.trim()) {
            set.insert(parsed.as_str().to_owned());
        }
    }
    set.into_iter().take(16).collect()
}

fn merge_tags(existing: &[String], incoming: &[String]) -> Vec<String> {
    let mut set = BTreeSet::new();
    for t in existing.iter().chain(incoming.iter()) {
        if let Ok(parsed) = MachineTag::parse(t.trim()) {
            set.insert(parsed.as_str().to_owned());
        }
    }
    set.into_iter().take(16).collect()
}

fn roots_to_json(roots: &[FsRootInfo]) -> Value {
    let items: Vec<AdvertisedFsRoot> = roots
        .iter()
        .map(|r| AdvertisedFsRoot {
            name: r.name.clone(),
            read_only: r.read_only,
        })
        .collect();
    serde_json::to_value(items).unwrap_or_else(|_| json!([]))
}

fn services_to_json(services: &[ServiceInfo]) -> Value {
    let items: Vec<AdvertisedService> = services
        .iter()
        .map(|s| AdvertisedService {
            name: s.name.clone(),
            protocol: s.protocol.clone(),
            builtin: s.builtin,
        })
        .collect();
    serde_json::to_value(items).unwrap_or_else(|_| json!([]))
}

fn parse_json_object(raw: &str) -> Value {
    if raw.trim().is_empty() {
        return json!({});
    }
    match serde_json::from_str::<Value>(raw) {
        Ok(Value::Object(map)) => Value::Object(map),
        _ => json!({}),
    }
}
