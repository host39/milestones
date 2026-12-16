//! AWS Lambda entrypoint. Warm invocations reuse the app and pool.

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, Request};
use axum::middleware::map_request;
use lambda_http::RequestExt;
use lambda_http::request::RequestContext;
use milestones_api::helpers::bootstrap::{ApiContext, Runtime};

#[tokio::main]
async fn main() -> Result<(), lambda_http::Error> {
    let context = ApiContext::create(Runtime::Lambda).await?;
    lambda_http::run(context.app.layer(map_request(peer_address))).await
}

/// API Gateway supplies the source IP separately from client-controlled forwarding headers.
async fn peer_address(mut request: Request) -> Request {
    let source = match request.request_context_ref() {
        Some(RequestContext::ApiGatewayV1(context)) => context.identity.source_ip.as_deref(),
        Some(RequestContext::ApiGatewayV2(context)) => context.http.source_ip.as_deref(),
        _ => None,
    };
    if let Some(ip) = source.and_then(|value| value.parse().ok()) {
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::new(ip, 0)));
    }
    request
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use lambda_http::aws_lambda_events::apigw::{
        ApiGatewayProxyRequestContext, ApiGatewayV2httpRequestContext,
    };

    use super::*;

    #[tokio::test]
    async fn uses_gateway_metadata_only() {
        let request = || {
            Request::builder()
                .header("x-forwarded-for", "192.0.2.1")
                .body(Body::empty())
                .expect("request")
        };
        let missing = peer_address(request()).await;
        assert!(
            missing
                .extensions()
                .get::<ConnectInfo<SocketAddr>>()
                .is_none()
        );

        let mut rest = ApiGatewayProxyRequestContext::default();
        rest.identity.source_ip = Some("192.0.2.2".to_owned());
        let mut http = ApiGatewayV2httpRequestContext::default();
        http.http.source_ip = Some("2001:db8::1".to_owned());
        for (context, expected) in [
            (RequestContext::ApiGatewayV1(rest), "192.0.2.2"),
            (RequestContext::ApiGatewayV2(http), "2001:db8::1"),
        ] {
            let request = peer_address(request().with_request_context(context)).await;
            let peer = request
                .extensions()
                .get::<ConnectInfo<SocketAddr>>()
                .expect("gateway IP");
            assert_eq!(peer.ip().to_string(), expected);
        }
    }
}
