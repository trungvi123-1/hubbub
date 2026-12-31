//! Connections to addresses that people enter (their own AI server, plugins that fetch pages).
//!
//! Someone could enter `http://169.254.169.254/` or `http://10.0.0.5/` and use our server to look around the
//! private network (SSRF). All such connections go through here and can only reach public addresses. The check sits
//! in name resolution itself, so a domain that changes its mind halfway gains nothing.

use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    time::Duration,
};

use anyhow::Result;
use reqwest::{
    Client,
    dns::{Addrs, Name, Resolve, Resolving},
    redirect::Policy,
};
use url::{Host, Url};

use crate::error::{ApiError, ApiResult};

pub struct Outbound {
    client: Client,
    allow_private: bool,
}

impl Outbound {
    pub fn new(allow_private: bool) -> Result<Self> {
        let mut builder = Client::builder()
            .user_agent(concat!("Hubbub/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(120))
            // Never follow redirects blindly: the new address could be private.
            .redirect(Policy::none())
            .no_proxy();
        if !allow_private {
            builder = builder.dns_resolver(PublicOnly);
        }
        Ok(Self { client: builder.build()?, allow_private })
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    /// Checks an address before it is used, to tell people right away what is wrong with it.
    pub fn check(&self, text: &str) -> ApiResult<Url> {
        let url = Url::parse(text.trim()).map_err(|_| ApiError::invalid(t!("This is not a valid address")))?;
        if !url.username().is_empty() || url.password().is_some() {
            return Err(ApiError::invalid(t!("The address cannot contain a name and password")));
        }
        let private = || ApiError::invalid(t!("This address is on a private network, so it cannot be used"));
        match url.host() {
            None => return Err(ApiError::invalid(t!("This is not a valid address"))),
            _ if self.allow_private && matches!(url.scheme(), "http" | "https") => return Ok(url),
            _ if url.scheme() != "https" => {
                return Err(ApiError::invalid(t!("The address must start with https://")));
            }
            Some(Host::Ipv4(ip)) if !is_public(ip.into()) => return Err(private()),
            Some(Host::Ipv6(ip)) if !is_public(ip.into()) => return Err(private()),
            Some(Host::Domain(name)) if name == "localhost" || name.ends_with(".localhost") => {
                return Err(private());
            }
            Some(_) => {}
        }
        Ok(url)
    }
}

/// Resolves names to public addresses only.
struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            let public: Vec<SocketAddr> = found.filter(|a| is_public(a.ip())).collect();
            if public.is_empty() {
                return Err("this domain points into a private network".into());
            }
            Ok(Box::new(public.into_iter()) as Addrs)
        })
    }
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => is_public_v6(ip),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_multicast()
        || a == 0
        || a >= 240
        // Carrier-grade NAT, benchmarking and special protocol ranges.
        || (a == 100 && (64..128).contains(&b))
        || (a == 198 && (b == 18 || b == 19))
        || (a == 192 && b == 0 && c == 0))
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    // IPv4 wrapped in IPv6: the inner address is what counts.
    let embedded = |hi: u16, lo: u16| {
        let ([a, b], [c, d]) = (hi.to_be_bytes(), lo.to_be_bytes());
        is_public_v4(Ipv4Addr::new(a, b, c, d))
    };
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_v4(v4);
    }
    match s {
        [0x64, 0xff9b, 0, 0, 0, 0, hi, lo] => embedded(hi, lo),
        [0x2002, hi, lo, ..] => embedded(hi, lo),
        [0x2001, 0xdb8, ..] | [0x2001, 0, ..] => false,
        // Only 2000::/3 is globally routable.
        [first, ..] => first & 0xe000 == 0x2000,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_addresses_are_blocked() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "224.0.0.1",
            "198.18.0.1",
            "::1",
            "::",
            "fe80::1",
            "fc00::1",
            "fd12::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "64:ff9b::a00:1",
            "2002:7f00:1::",
            "ff02::1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip} must be blocked");
        }
        for ip in ["1.1.1.1", "8.8.8.8", "172.32.0.1", "2606:4700::1111", "::ffff:8.8.8.8", "64:ff9b::808:808"] {
            assert!(is_public(ip.parse().unwrap()), "{ip} must be allowed");
        }
    }

    #[test]
    fn urls_are_checked_before_use() {
        let strict = Outbound::new(false).unwrap();
        for bad in [
            "http://api.example.com",
            "https://127.0.0.1/v1",
            "https://[::1]/v1",
            "https://localhost/v1",
            "https://a:b@example.com",
            "file:///etc/passwd",
            "https://2130706433/",
            "https://0x7f.1/",
            "abc",
        ] {
            assert!(strict.check(bad).is_err(), "{bad} must be refused");
        }
        assert!(strict.check("https://api.openai.com/v1").is_ok());

        let relaxed = Outbound::new(true).unwrap();
        assert!(relaxed.check("http://localhost:11434/v1").is_ok());
        assert!(relaxed.check("file:///etc/passwd").is_err());
    }

    #[tokio::test]
    async fn names_pointing_inside_are_blocked_at_connect_time() {
        let error = Outbound::new(false).unwrap().client().get("https://localhost:1/").send().await.unwrap_err();
        assert!(format!("{error:?}").contains("private network"), "{error:?}");
    }
}
