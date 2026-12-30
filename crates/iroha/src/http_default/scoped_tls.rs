//! HTTPS pools confined to one explicitly selected origin and one trust root.

use super::*;

/// Create a private HTTPS transport for [`crate::client::ClientBuilder::http_transport`].
///
/// The supplied DER certificate replaces all other trust roots for this transport.
/// Certificate validity and hostname checks remain enabled. Requests must use this
/// exact HTTPS origin, with no URL credentials or explicit Host header. The pools
/// never follow redirects or replay a request. Other clients remain independent.
///
/// # Errors
/// Returns a construction error for a non-origin URL or a malformed, empty or
/// oversized trust anchor (maximum 16 KiB).
pub fn https_transport_with_root(
    origin: &Url,
    root_der: &[u8],
) -> crate::Result<Arc<dyn HttpTransport>> {
    let invalid = |reason: &str| crate::Error::TransportConstruction {
        details: reason.to_owned(),
    };
    if origin.scheme() != "https"
        || origin.as_str() != format!("{}/", origin.origin().ascii_serialization())
    {
        return Err(invalid(
            "expected an HTTPS origin with no credentials, path, query or fragment",
        ));
    }
    if !(1..=16 * 1024).contains(&root_der.len()) {
        return Err(invalid("HTTPS root must contain 1 to 16384 DER bytes"));
    }
    // reqwest may defer DER parsing to the first request. Reject an invalid
    // public input before the caller loads signing credentials.
    rustls::RootCertStore::empty()
        .add(root_der.into())
        .map_err(|_| invalid("invalid HTTPS trust anchor"))?;
    let root = reqwest::Certificate::from_der(root_der)
        .map_err(|_| invalid("invalid HTTPS certificate"))?;
    Ok(Arc::new(ScopedHttps {
        origin: origin.origin(),
        root,
        blocking: OnceLock::new(),
        pools: ReqwestHttpTransport::default(),
    }))
}

#[derive(Debug)]
struct ScopedHttps {
    origin: url::Origin,
    root: reqwest::Certificate,
    blocking: OnceLock<std::result::Result<BlockingClient, reqwest::Error>>,
    pools: ReqwestHttpTransport,
}

impl ScopedHttps {
    fn check_origin(&self, request: &TransportRequest) -> Result<()> {
        if request.direct_loopback
            || request.url.scheme() != "https"
            || request.url.origin() != self.origin
            || !request.url.username().is_empty()
            || request.url.password().is_some()
            || request
                .headers
                .iter()
                .any(|(name, _)| name == http::header::HOST)
        {
            return Err(eyre!("request outside configured HTTPS origin"));
        }
        Ok(())
    }
}

impl HttpTransport for ScopedHttps {
    fn isolated_ballot_transport(&self) -> Option<Arc<dyn HttpTransport>> {
        Some(Arc::new(Self {
            origin: self.origin.clone(),
            root: self.root.clone(),
            blocking: OnceLock::new(),
            pools: ReqwestHttpTransport::default(),
        }))
    }

    fn send_blocking(&self, request: TransportRequest) -> Result<Response<Bytes>> {
        let started = std::time::Instant::now();
        self.check_origin(&request)?;
        let client = self
            .blocking
            .get_or_init(|| {
                base_blocking_http_client_builder()
                    .tls_backend_rustls()
                    .tls_certs_only([self.root.clone()])
                    .build()
            })
            .as_ref()
            .map_err(|error| crate::Error::TransportConstruction {
                details: error.to_string(),
            })?;
        dispatch_blocking(client, request, started)
    }

    fn send(&self, request: TransportRequest) -> TransportFuture<'_> {
        Box::pin(async move {
            self.check_origin(&request)?;
            self.pools
                .send_async_with(request, |_| {
                    base_async_http_client_builder()
                        .tls_backend_rustls()
                        .tls_certs_only([self.root.clone()])
                        .build()
                        .map_err(|error| crate::Error::TransportConstruction {
                            details: error.to_string(),
                        })
                })
                .await
        })
    }
}

#[cfg(test)]
mod tests;
