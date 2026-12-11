use std::time::Duration;

use anyhow::Result;
use tonic::transport::{ClientTlsConfig, Endpoint};

pub fn build_grpc_endpoint(grpc_url: &str) -> Result<Endpoint> {
    let mut endpoint = Endpoint::from_shared(grpc_url.to_owned())?
        .http2_keep_alive_interval(Duration::from_secs(20))
        .keep_alive_timeout(Duration::from_secs(10))
        .keep_alive_while_idle(true);
    if grpc_url.starts_with("https://") {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let tls = ClientTlsConfig::new()
            .with_webpki_roots()
            .with_native_roots();
        endpoint = endpoint.tls_config(tls)?;
    }
    Ok(endpoint)
}

#[cfg(test)]
mod tests {
    use super::build_grpc_endpoint;

    #[test]
    fn builds_http_and_https_grpc_endpoints() {
        assert!(build_grpc_endpoint("http://127.0.0.1:50051").is_ok());
        assert!(build_grpc_endpoint("https://fs.example.com").is_ok());
        assert!(build_grpc_endpoint("https://fs.example.com:443").is_ok());
    }
}
