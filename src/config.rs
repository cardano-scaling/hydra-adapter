//! Validated service configuration shared by identity, signing and startup.
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Network {
    Mainnet,
    Preprod,
    Preview,
}

/// The externally reachable root of this adapter, not its upstream Hydra URL.
#[derive(Debug, Clone)]
pub struct ServiceEndpoint {
    url: Url,
    origin: String,
}

impl ServiceEndpoint {
    pub fn parse(value: &str) -> Result<Self, String> {
        let url = Url::parse(value).map_err(|_| "service endpoint must be an absolute URL")?;
        let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        if !matches!(url.scheme(), "http" | "https") {
            return Err("URL scheme must be HTTP/S".into());
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err("A2A URL must not contain credentials".into());
        }
        if url.host_str().is_none()
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err("A2A URL must point to the server root without a query or fragment".into());
        }
        if url.scheme() == "http" && !local {
            return Err("service endpoint requires HTTPS (HTTP allowed on loopback)".into());
        }
        let origin = url.origin().ascii_serialization();
        Ok(Self { url, origin })
    }

    pub fn as_url(&self) -> &Url {
        &self.url
    }

    pub fn base_url(&self) -> &str {
        self.url.as_str().trim_end_matches('/')
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }
}

#[cfg(test)]
mod tests {
    use super::ServiceEndpoint;

    #[test]
    fn service_endpoints_allow_https_and_local_http() {
        for value in [
            "https://adapter.example",
            "http://localhost:8080/",
            "http://127.0.0.1:8080/",
            "http://[::1]:8080/",
        ] {
            assert!(ServiceEndpoint::parse(value).is_ok(), "{value}");
        }
    }

    #[test]
    fn service_endpoints_reject_ambiguous_or_insecure_roots() {
        for value in [
            "http://adapter.example/",
            "https://user:password@adapter.example/",
            "https://adapter.example/prefix",
            "https://adapter.example/?query=1",
            "https://adapter.example/#fragment",
            "file:///tmp/adapter",
            "not a URL",
        ] {
            assert!(ServiceEndpoint::parse(value).is_err(), "{value}");
        }
    }

    #[test]
    fn origin_and_links_use_the_same_normalized_endpoint() {
        let endpoint = ServiceEndpoint::parse("https://ADAPTER.example:443/").unwrap();
        assert_eq!(endpoint.origin(), "https://adapter.example");
        assert_eq!(endpoint.base_url(), "https://adapter.example");
        assert_eq!(endpoint.as_url().as_str(), "https://adapter.example/");
    }
}
