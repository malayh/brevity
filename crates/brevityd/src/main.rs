use std::net::SocketAddr;
use std::time::Duration;

use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

use brevity_proto::fs::fs_service_server::FsServiceServer;
use brevity_proto::machine::machine_service_server::MachineServiceServer;
use brevityd::{
    build_router, build_s3_router, pgproxy, AppState, Config, FsGrpcService, MachineGrpcService,
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _ = dotenvy::dotenv();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let config = Config::from_env()?;
    let bind_addr = config.bind_addr.clone();
    let pgproxy_addr = config.pgproxy_bind_addr.clone();
    let s3_addr = config.s3_gateway_bind_addr.clone();
    let fs_grpc_addr: SocketAddr = config.fs_grpc_bind_addr.parse()?;
    let state = AppState::init(config).await?;
    let tls_acceptor = pgproxy::build_tls_acceptor(&state.config)?;
    let app = build_router(state.clone());
    let s3_app = build_s3_router(state.clone());
    let fs_svc = FsGrpcService::new(state.clone());
    let machine_svc = MachineGrpcService::new(state.clone());

    let http_listener = TcpListener::bind(&bind_addr).await?;
    let pg_listener = TcpListener::bind(&pgproxy_addr).await?;
    let s3_listener = TcpListener::bind(&s3_addr).await?;
    tracing::info!("brevityd HTTP listening on {bind_addr}");
    tracing::info!("brevityd PG wire proxy (TLS) listening on {pgproxy_addr}");
    tracing::info!("brevityd S3 SigV4 gateway listening on {s3_addr}");
    tracing::info!("brevityd FS gRPC listening on {fs_grpc_addr}");

    let pg_state = state.clone();
    tokio::spawn(async move {
        if let Err(err) = pgproxy::serve(pg_listener, pg_state, tls_acceptor).await {
            tracing::error!("pgproxy stopped: {err}");
        }
    });

    tokio::spawn(async move {
        if let Err(err) = axum::serve(s3_listener, s3_app).await {
            tracing::error!("s3 gateway stopped: {err}");
        }
    });

    tokio::spawn(async move {
        if let Err(err) = tonic::transport::Server::builder()
            .http2_keepalive_interval(Some(Duration::from_secs(20)))
            .http2_keepalive_timeout(Some(Duration::from_secs(10)))
            .add_service(FsServiceServer::new(fs_svc))
            .add_service(
                MachineServiceServer::new(machine_svc).max_decoding_message_size(16 * 1024 * 1024),
            )
            .serve(fs_grpc_addr)
            .await
        {
            tracing::error!("grpc server stopped: {err}");
        }
    });

    axum::serve(http_listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}
