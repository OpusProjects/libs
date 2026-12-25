use dashmap::DashMap;

use crate::port::{
    HttpSenderPort, OutboundRequest, OutboundResponse, Proxy, SendError, SendFuture, Transport,
};

// How much of an answer is kept: a page of a listing, a receiver's error
// message, a login's token; not whatever a misconfigured URL returns.
const KEPT_BODY_BYTES: usize = 1024 * 1024;

// HttpSenderPort over reqwest (rustls), the client secrets-rs already uses. One
// client per Transport, built on first use and kept: a client holds its
// connection pool, so building one per request would reconnect every time.
pub struct ReqwestSender {
    clients: DashMap<Transport, reqwest::Client>,
}

impl ReqwestSender {
    pub fn new() -> Self {
        Self {
            clients: DashMap::new(),
        }
    }

    fn client(&self, transport: &Transport) -> Result<reqwest::Client, SendError> {
        if let Some(client) = self.clients.get(transport) {
            return Ok(client.clone());
        }
        let refused = |what: &str, e: reqwest::Error| SendError {
            message: format!("{what}: {}", without_url(&e)),
            retryable: false,
        };
        let mut builder = reqwest::Client::builder().redirect(if transport.follow_redirects {
            reqwest::redirect::Policy::limited(10)
        } else {
            reqwest::redirect::Policy::none()
        });
        builder = match &transport.proxy {
            Proxy::Environment => builder,
            Proxy::None => builder.no_proxy(),
            Proxy::Url(url) => {
                builder.proxy(reqwest::Proxy::all(url.as_str()).map_err(|e| refused("proxy", e))?)
            }
        };
        if let Some(pem) = &transport.ca_pem {
            let certificates = reqwest::Certificate::from_pem_bundle(pem)
                .map_err(|e| refused("tls.ca_file", e))?;
            // Trusting an empty list would refuse every server, and say only
            // that the certificate was unknown.
            if certificates.is_empty() {
                return Err(SendError {
                    message: "tls.ca_file holds no PEM certificate".to_string(),
                    retryable: false,
                });
            }
            builder = builder.tls_built_in_root_certs(false);
            for certificate in certificates {
                builder = builder.add_root_certificate(certificate);
            }
        }
        if let Some(pem) = &transport.identity_pem {
            builder = builder.identity(
                reqwest::Identity::from_pem(pem)
                    .map_err(|e| refused("tls.client_credential", e))?,
            );
        }
        if transport.insecure_skip_verify {
            builder = builder.danger_accept_invalid_certs(true);
        }
        let client = builder.build().map_err(|e| refused("client", e))?;
        self.clients.insert(transport.clone(), client.clone());
        Ok(client)
    }
}

impl Default for ReqwestSender {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpSenderPort for ReqwestSender {
    fn send(&self, request: OutboundRequest) -> SendFuture<'_> {
        Box::pin(async move {
            let method =
                reqwest::Method::from_bytes(request.method.as_bytes()).map_err(|e| SendError {
                    message: format!("method {}: {e}", request.method),
                    retryable: false,
                })?;
            let mut builder = self
                .client(&request.transport)?
                .request(method, &request.url)
                .timeout(request.timeout)
                .body(request.body);
            for (name, value) in &request.headers {
                builder = builder.header(name, value);
            }
            // The error's text, never the request: its headers carry the credential.
            let response = builder.send().await.map_err(|e| SendError {
                message: without_url(&e),
                // Not buildable (a malformed URL or header): the same next time.
                retryable: !e.is_builder(),
            })?;
            let status = response.status().as_u16();
            let headers = response
                .headers()
                .iter()
                .filter_map(|(name, value)| {
                    Some((name.as_str().to_string(), value.to_str().ok()?.to_string()))
                })
                .collect();
            let bytes = response.bytes().await.unwrap_or_default();
            let kept = &bytes[..bytes.len().min(KEPT_BODY_BYTES)];
            Ok(OutboundResponse {
                status,
                body: String::from_utf8_lossy(kept).into_owned(),
                headers,
            })
        })
    }
}

// reqwest's error, without the URL it carries: a webhook URL can hold its
// secret in its path or query.
fn without_url(error: &reqwest::Error) -> String {
    let kind = if error.is_timeout() {
        "timed out"
    } else if error.is_connect() {
        "could not connect"
    } else {
        "request failed"
    };
    // An error holds the one that caused it, and that one its own: the last of
    // the chain says what happened ("connection refused").
    let cause = std::iter::successors(std::error::Error::source(error), |inner| inner.source())
        .last()
        .map(ToString::to_string);
    let said = [Some(kind.to_string()), cause];
    said.into_iter().flatten().collect::<Vec<_>>().join(": ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    // A local server: /go redirects to /here, which answers with a header.
    async fn server() -> String {
        let app = axum::Router::new()
            .route(
                "/go",
                axum::routing::get(|| async { axum::response::Redirect::temporary("/here") }),
            )
            .route(
                "/here",
                axum::routing::get(|| async { ([("x-answer", "yes")], "arrived") }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    fn get(url: String, transport: Transport) -> OutboundRequest {
        OutboundRequest {
            method: "GET".into(),
            url,
            headers: vec![("accept".into(), "*/*".into())],
            timeout: Duration::from_secs(5),
            transport,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn redirects_are_followed_only_when_asked() {
        let base = server().await;
        let sender = ReqwestSender::new();
        let stay = Transport {
            proxy: Proxy::None,
            ..Default::default()
        };
        let answer = sender.send(get(format!("{base}/go"), stay)).await.unwrap();
        assert_eq!(answer.status, 307);
        let follow = Transport {
            follow_redirects: true,
            proxy: Proxy::None,
            ..Default::default()
        };
        let answer = sender
            .send(get(format!("{base}/go"), follow.clone()))
            .await
            .unwrap();
        assert_eq!((answer.status, answer.body.as_str()), (200, "arrived"));
        assert_eq!(answer.header("X-Answer"), Some("yes"));
        // The client is kept for the next request with the same transport.
        sender
            .send(get(format!("{base}/here"), follow))
            .await
            .unwrap();
        assert_eq!(sender.clients.len(), 2);
    }

    // A port nothing listens on: refused at once.
    async fn closed() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        format!("http://{addr}/")
    }

    #[tokio::test]
    async fn a_transport_that_cannot_be_built_is_not_retried() {
        let sender = ReqwestSender::new();
        let nowhere = closed().await;
        for transport in [
            Transport {
                ca_pem: Some(b"not a certificate".to_vec()),
                ..Default::default()
            },
            Transport {
                ca_pem: Some(
                    b"-----BEGIN CERTIFICATE-----\n!\n-----END CERTIFICATE-----\n".to_vec(),
                ),
                ..Default::default()
            },
            // PEM, and base64, but no certificate inside.
            Transport {
                ca_pem: Some(
                    b"-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n".to_vec(),
                ),
                ..Default::default()
            },
            Transport {
                identity_pem: Some(b"not a key".to_vec()),
                ..Default::default()
            },
            // A certificate, with something that is no key beside it.
            Transport {
                identity_pem: Some(
                    [
                        include_bytes!("../tests/fixtures/test-ca.pem").as_slice(),
                        b"-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n",
                    ]
                    .concat(),
                ),
                ..Default::default()
            },
            Transport {
                proxy: Proxy::Url("::not a url::".into()),
                ..Default::default()
            },
        ] {
            let e = sender
                .send(get(nowhere.clone(), transport))
                .await
                .unwrap_err();
            assert!(!e.retryable, "{e:?}");
        }
        let lab = Transport {
            insecure_skip_verify: true,
            proxy: Proxy::Url(nowhere.trim_end_matches('/').to_string()),
            ..Default::default()
        };
        let e = sender.send(get(nowhere.clone(), lab)).await.unwrap_err();
        assert!(e.retryable, "{e:?}");
        let e = sender
            .send(OutboundRequest {
                method: "NOT A METHOD".into(),
                ..get(nowhere.clone(), Transport::default())
            })
            .await
            .unwrap_err();
        assert!(!e.retryable);
    }

    // A server that takes the request and never answers it.
    #[tokio::test]
    async fn a_receiver_that_never_answers_times_out() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/s3cret", listener.local_addr().unwrap());
        let transport = Transport {
            proxy: Proxy::None,
            // A bundle that holds a certificate is trusted in place of the
            // system's; over plain http nothing is checked against it.
            ca_pem: Some(include_bytes!("../tests/fixtures/test-ca.pem").to_vec()),
            ..Default::default()
        };
        let request = OutboundRequest {
            timeout: Duration::from_millis(200),
            ..get(url, transport)
        };
        let e = ReqwestSender::new().send(request).await.unwrap_err();
        assert!(e.retryable);
        assert!(e.message.starts_with("timed out"), "{e:?}");
        assert!(!e.message.contains("s3cret"), "{e:?}");
    }
}
