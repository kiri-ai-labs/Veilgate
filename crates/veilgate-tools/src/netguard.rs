use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use url::{Host, Url};
use veilgate_config::Settings;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct BlockedDestination(pub String);

#[derive(Debug, Clone, PartialEq)]
pub struct ToolSettings {
    pub enabled: bool,
    pub allowed_hosts: Vec<String>,
    pub timeout: Duration,
    pub max_result_chars: usize,
    pub items_per_user: u64,
}

impl ToolSettings {
    pub fn from_settings(settings: &Settings) -> Self {
        Self {
            enabled: settings.tools_enabled,
            allowed_hosts: parse_allowed(&settings.tool_allowed_hosts),
            timeout: Duration::from_secs_f64(settings.tool_timeout_seconds.max(0.0)),
            max_result_chars: settings.tool_max_result_chars as usize,
            items_per_user: settings.tool_items_per_user,
        }
    }
}

pub fn parse_allowed(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|item| item.trim().to_lowercase())
        .filter(|item| !item.is_empty())
        .collect()
}

pub fn host_is_allowed(host: &str, allowed: &[String]) -> bool {
    let host = host.to_lowercase();
    let host = host.trim_end_matches('.');
    allowed.iter().any(|pattern| {
        pattern == host
            || pattern
                .strip_prefix('*')
                .is_some_and(|suffix| suffix.starts_with('.') && host.ends_with(suffix))
    })
}

fn private_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    if o == [192, 0, 0, 9] || o == [192, 0, 0, 10] {
        return false;
    }
    o[0] == 0
        || o[0] == 10
        || o[0] == 127
        || (o[0] == 169 && o[1] == 254)
        || (o[0] == 172 && (16..32).contains(&o[1]))
        || (o[0] == 192 && o[1] == 0 && o[2] == 0 && o[3] < 8)
        || (o[0] == 192 && o[1] == 0 && o[2] == 0 && (o[3] == 170 || o[3] == 171))
        || (o[0] == 192 && o[1] == 0 && o[2] == 2)
        || (o[0] == 192 && o[1] == 168)
        || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
        || (o[0] == 198 && o[1] == 51 && o[2] == 100)
        || (o[0] == 203 && o[1] == 0 && o[2] == 113)
        || o[0] >= 240
}

fn private_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    let global_exception =
        (s[0] == 0x2001 && s[1] == 1 && s[2..7] == [0; 5] && (s[7] == 1 || s[7] == 2))
            || (s[0] == 0x2001 && s[1] == 3)
            || (s[0] == 0x2001 && s[1] == 4 && s[2] == 0x112)
            || (s[0] == 0x2001 && (0x20..0x30).contains(&s[1]))
            || (s[0] == 0x2001 && (0x30..0x40).contains(&s[1]));
    if global_exception {
        return false;
    }
    ip == Ipv6Addr::LOCALHOST
        || ip == Ipv6Addr::UNSPECIFIED
        || (s[..6] == [0, 0, 0, 0, 0, 0xffff])
        || (s[0] == 0x64 && s[1] == 0xff9b && s[2] == 1)
        || (s[0] == 0x100 && s[1..4] == [0, 0, 0])
        || (s[0] == 0x2001 && s[1] < 0x200)
        || (s[0] == 0x2001 && s[1] == 0xdb8)
        || (s[0] == 0x3fff && s[1] < 0x1000)
        || s[0] == 0x2002
        || (s[0] & 0xfe00) == 0xfc00
        || (s[0] & 0xffc0) == 0xfe80
}

pub fn is_public(address: IpAddr) -> bool {
    let address = match address {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        other => other,
    };
    match address {
        IpAddr::V4(v4) => {
            let shared = v4.octets()[0] == 100 && (v4.octets()[1] & 0xc0) == 64;
            !(private_v4(v4) || shared || v4.is_multicast())
        }
        IpAddr::V6(v6) => !(private_v6(v6) || v6.is_multicast()),
    }
}

pub async fn resolve(
    host: &str,
    port: u16,
    allowed: &[String],
) -> Result<Vec<IpAddr>, BlockedDestination> {
    let cannot = || BlockedDestination(format!("Cannot resolve {host}"));
    let found = tokio::net::lookup_host((host, port))
        .await
        .map_err(|_| cannot())?;
    let mut addresses: Vec<IpAddr> = Vec::new();
    for socket in found {
        let ip = socket.ip();
        if !addresses.contains(&ip) {
            addresses.push(ip);
        }
    }
    if addresses.is_empty() {
        return Err(cannot());
    }
    if host_is_allowed(host, allowed) {
        return Ok(addresses);
    }
    if addresses.iter().any(|ip| !is_public(*ip)) {
        return Err(BlockedDestination(format!(
            "{host} is on a private or internal address; ask an administrator \
             to add it to TOOL_ALLOWED_HOSTS"
        )));
    }
    Ok(addresses)
}

pub async fn check_url(url: &str, settings: &ToolSettings) -> Result<(), BlockedDestination> {
    let only_http = || BlockedDestination("Only http:// and https:// addresses can be used".into());
    let parts = Url::parse(url).map_err(|_| only_http())?;
    if !matches!(parts.scheme(), "http" | "https") {
        return Err(only_http());
    }
    let host = match parts.host() {
        Some(Host::Domain(name)) => name.to_string(),
        Some(Host::Ipv4(ip)) => ip.to_string(),
        Some(Host::Ipv6(ip)) => ip.to_string(),
        None => return Err(only_http()),
    };
    if !parts.username().is_empty() || parts.password().is_some() {
        return Err(BlockedDestination(
            "Put credentials in headers, not in the address".into(),
        ));
    }
    let port = parts
        .port_or_known_default()
        .unwrap_or(if parts.scheme() == "https" { 443 } else { 80 });
    resolve(&host, port, &settings.allowed_hosts).await?;
    Ok(())
}

struct GuardedResolver {
    allowed: Vec<String>,
}

impl Resolve for GuardedResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let allowed = self.allowed.clone();
        Box::pin(async move {
            let host = name.as_str().to_string();
            let addresses = resolve(&host, 0, &allowed)
                .await
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?;
            let addrs: Addrs = Box::new(
                addresses
                    .into_iter()
                    .map(|ip| SocketAddr::new(ip, 0))
                    .collect::<Vec<_>>()
                    .into_iter(),
            );
            Ok(addrs)
        })
    }
}

pub fn guarded_client(
    settings: &ToolSettings,
    headers: reqwest::header::HeaderMap,
) -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .dns_resolver(Arc::new(GuardedResolver {
            allowed: settings.allowed_hosts.clone(),
        }))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(settings.timeout)
        .read_timeout(settings.timeout)
        .default_headers(headers)
        .build()
}

pub fn blocked_in(error: &reqwest::Error) -> Option<BlockedDestination> {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(current) = source {
        if let Some(blocked) = current.downcast_ref::<BlockedDestination>() {
            return Some(blocked.clone());
        }
        source = current.source();
    }
    None
}
