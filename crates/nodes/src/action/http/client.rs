//! The shared HTTP client and private network blocking.

use std::{
    fmt,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};

/// A host name that the blocking resolver always refuses. Blocked literal addresses are
/// sent to this fake proxy so the refusal happens before any connection is made.
const BLOCKED_PROXY_HOST: &str = "blocked.ironpipe.invalid";

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// Returns the error used when an address is refused by private network blocking.
#[derive(Debug)]
pub(super) struct BlockedAddress {
    host: String,
}

impl BlockedAddress {
    fn new(host: &str) -> Self {
        Self {
            host: host.to_owned(),
        }
    }
}

impl fmt::Display for BlockedAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} is on a private or reserved network, which this server does not allow",
            self.host
        )
    }
}

impl std::error::Error for BlockedAddress {}

/// Builds the shared HTTP client.
///
/// The client does not follow redirects itself: steps that follow redirects do it
/// themselves through this client, so they can honor a per-step redirect setting, drop
/// credentials when an origin changes, and check every hop.
///
/// When `block_private_networks` is true, system proxies are disabled so a proxy cannot
/// bypass the checks, and every request made with the client is refused
/// if it would reach a private, loopback, link-local, or otherwise reserved address. Host
/// names are filtered after DNS resolution, so a mix of public and private answers keeps
/// only the public ones. Literal addresses are refused before connecting by a proxy
/// matcher that sends them to a name the resolver always refuses. Because reqwest has no
/// connection hook for literal addresses, this proxy matcher is how blocking stays in
/// the client and covers every caller.
///
/// # Errors
///
/// Returns an error if the client cannot be built, for example when TLS setup fails.
pub fn build_client(block_private_networks: bool) -> Result<reqwest::Client, reqwest::Error> {
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("ironpipe/", env!("CARGO_PKG_VERSION")));
    if block_private_networks {
        builder = builder
            .no_proxy()
            .dns_resolver(BlockingResolver)
            .proxy(reqwest::Proxy::custom(|url| {
                blocked_literal(url).then(|| format!("http://{BLOCKED_PROXY_HOST}:9"))
            }));
    }
    builder.build()
}

/// The host of `url` as an address when it is written as a literal IP address.
fn blocked_literal(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => is_blocked_ip(IpAddr::V4(ip)),
        Some(url::Host::Ipv6(ip)) => is_blocked_ip(IpAddr::V6(ip)),
        _ => false,
    }
}

/// Whether a request failed because private network blocking refused its address.
pub(crate) fn is_blocked_error(error: &reqwest::Error) -> bool {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(current) = source {
        if current.downcast_ref::<BlockedAddress>().is_some() {
            return true;
        }
        source = current.source();
    }
    false
}

/// A resolver that drops private and reserved addresses from DNS answers.
#[derive(Debug, Clone, Copy)]
struct BlockingResolver;

impl Resolve for BlockingResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            if host.eq_ignore_ascii_case(BLOCKED_PROXY_HOST) {
                return Err(boxed(BlockedAddress::new(&host)));
            }
            let lookup = tokio::net::lookup_host((host.as_str(), 0))
                .await
                .map_err(boxed)?;
            let allowed = allowed_addresses(lookup).map_err(boxed)?;
            Ok(Box::new(allowed.into_iter()) as Addrs)
        })
    }
}

fn boxed(error: impl std::error::Error + Send + Sync + 'static) -> BoxError {
    Box::new(error)
}

/// Keeps the public addresses of a DNS answer, or fails when there are none.
pub(super) fn allowed_addresses<I>(addresses: I) -> Result<Vec<SocketAddr>, BlockedAddress>
where
    I: IntoIterator<Item = SocketAddr>,
{
    let allowed: Vec<SocketAddr> = addresses
        .into_iter()
        .filter(|addr| !is_blocked_ip(addr.ip()))
        .collect();
    if allowed.is_empty() {
        Err(BlockedAddress::new("the requested host"))
    } else {
        Ok(allowed)
    }
}

/// Whether an address is private, loopback, link-local, or otherwise not public.
pub(super) fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_blocked_v4(ip),
        IpAddr::V6(ip) => is_blocked_v6(ip),
    }
}

fn is_blocked_v6(ip: Ipv6Addr) -> bool {
    // IPv4-mapped (`::ffff:127.0.0.1`) and IPv4-compatible (`::127.0.0.1`) forms.
    if let Some(v4) = ip.to_ipv4() {
        return is_blocked_v4(v4);
    }
    let s = ip.segments();
    // NAT64 well-known prefix `64:ff9b::/96` embeds an IPv4 address.
    if s[0] == 0x0064 && s[1] == 0xff9b && s[2..6] == [0, 0, 0, 0] {
        let v4 = Ipv4Addr::new((s[6] >> 8) as u8, s[6] as u8, (s[7] >> 8) as u8, s[7] as u8);
        return is_blocked_v4(v4);
    }
    // Deprecated IPv4-translated `::ffff:0:0/96` (`::ffff:0:a.b.c.d`).
    if s[0] == 0 && s[1] == 0 && s[2] == 0 && s[3] == 0 && s[4] == 0xffff && s[5] == 0 {
        let v4 = Ipv4Addr::new((s[6] >> 8) as u8, s[6] as u8, (s[7] >> 8) as u8, s[7] as u8);
        return is_blocked_v4(v4);
    }
    // 6to4 `2002::/16` embeds an IPv4 address in the next two groups.
    if s[0] == 0x2002 {
        let v4 = Ipv4Addr::new((s[1] >> 8) as u8, s[1] as u8, (s[2] >> 8) as u8, s[2] as u8);
        if is_blocked_v4(v4) {
            return true;
        }
    }
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (s[0] & 0xfe00) == 0xfc00 // fc00::/7 unique local
        || (s[0] & 0xffc0) == 0xfe80 // fe80::/10 link local
        || (s[0] & 0xffc0) == 0xfec0 // fec0::/10 deprecated site local
        || (s[0] == 0x2001 && s[1] == 0x0db8) // 2001:db8::/32 documentation
        || (s[0] == 0x0100 && s[1] == 0 && s[2] == 0 && s[3] == 0) // 100::/64 discard
        || (s[0] == 0x2001 && s[1] == 0x0002 && s[2] == 0) // 2001:2::/48 benchmarking
}

fn is_blocked_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 0 // 0.0.0.0/8
        || o[0] == 10 // 10.0.0.0/8
        || (o[0] == 100 && (o[1] & 0xc0) == 64) // 100.64.0.0/10 shared
        || o[0] == 127 // 127.0.0.0/8 loopback
        || (o[0] == 169 && o[1] == 254) // 169.254.0.0/16 link local
        || (o[0] == 172 && (o[1] & 0xf0) == 16) // 172.16.0.0/12
        || (o[0] == 192 && o[1] == 0 && o[2] == 0) // 192.0.0.0/24
        || (o[0] == 192 && o[1] == 0 && o[2] == 2) // 192.0.2.0/24 documentation
        || (o[0] == 192 && o[1] == 88 && o[2] == 99) // 192.88.99.0/24 6to4 relay
        || (o[0] == 192 && o[1] == 168) // 192.168.0.0/16
        || (o[0] == 198 && (o[1] & 0xfe) == 18) // 198.18.0.0/15 benchmarking
        || (o[0] == 198 && o[1] == 51 && o[2] == 100) // 198.51.100.0/24 documentation
        || (o[0] == 203 && o[1] == 0 && o[2] == 113) // 203.0.113.0/24 documentation
        || o[0] >= 224 // multicast 224.0.0.0/4 and reserved 240.0.0.0/4
}
