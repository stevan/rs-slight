//! Fetching over HTTP and HTTPS: the `fetch` I/O request behind
//! `net/fetch` (lib/Net.slight).
//!
//! A fetch is a whole exchange done on an I/O thread: connect, TLS, send,
//! follow redirects, read the body. The process that asked is parked
//! against its ticket meanwhile, as it would be for a file. `ureq` does the
//! protocol work.
//!
//! One agent serves every fetch, so connections to a host are reused. It
//! keeps at most ten idle ones, three to a host, for fifteen seconds
//! (ureq's defaults), so what it holds is bounded.

use std::sync::OnceLock;
use std::time::Duration;

use slight::io::{duration_ms, Done, Request};
use slight::{Vm, Word};
use ureq::http;
use ureq::tls::{RootCerts, TlsConfig};
use ureq::{Agent, AsSendBody, SendBody};

const LIBRARY: &str = include_str!("../lib/Net.slight");

/// Give a machine the `fetch` request and the library that uses it.
pub fn install(vm: &mut Vm) {
    vm.add_request("fetch", request);
    vm.eval_named("Net", LIBRARY).expect("the network library loads");
}

struct Fetch {
    method: String,
    url: String,
    headers: Vec<(String, String)>,
    body: Option<String>,
    timeout: Duration,
    /// The most bytes of body to accept, after decompression.
    limit: u64,
    redirects: u32,
}

/// (fetch method url headers body timeout-ms limit redirects), copied out
/// of the heap. lib/Net.slight fills in what the caller left out.
fn request(vm: &Vm, arguments: &[Word]) -> Option<Request> {
    let [method, url, headers, body, timeout, limit, redirects] = arguments else { return None };
    let text = |w: Word| vm.as_str(w).map(str::to_string);
    let count = |w: Word| vm.as_num(w).filter(|n| *n >= 0.0 && n.fract() == 0.0);
    let mut pairs = Vec::new();
    for header in vm.as_list(*headers)? {
        let [name, value] = vm.as_list(header)?[..] else { return None };
        pairs.push((text(name)?, text(value)?));
    }
    let fetch = Fetch {
        method: text(*method)?,
        url: text(*url)?,
        headers: pairs,
        body: if *body == Word::NIL { None } else { Some(text(*body)?) },
        timeout: duration_ms(vm.as_num(*timeout)?),
        limit: count(*limit)? as u64,
        redirects: count(*redirects)? as u32,
    };
    Some(Request::Host(Box::new(move || {
        let url = fetch.url.clone();
        perform(fetch).map_err(|message| format!("{url}: {message}"))
    })))
}

fn agent() -> &'static Agent {
    static AGENT: OnceLock<Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        Agent::config_builder()
            // The certificates this machine trusts, which is what curl and
            // a browser go by, and what works behind a company's proxy.
            .tls_config(TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build())
            // 404 is an answer, not a failure to get one.
            .http_status_as_error(false)
            .user_agent(concat!("slight/", env!("CARGO_PKG_VERSION")))
            .build()
            .new_agent()
    })
}

/// (status headers body) for a finished exchange, whatever the status.
fn perform(fetch: Fetch) -> Result<Done, String> {
    let mut request = http::Request::builder().method(fetch.method.as_str()).uri(fetch.url.as_str());
    for (name, value) in &fetch.headers {
        request = request.header(name, value);
    }
    let mut response = match &fetch.body {
        Some(body) => send(request.body(body.as_str()), &fetch),
        None => send(request.body(SendBody::none()), &fetch),
    }?;
    let status = response.status().as_u16();
    let headers = response
        .headers()
        .iter()
        .map(|(name, value)| {
            let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
            Done::List(vec![Done::Text(name.as_str().to_string()), Done::Text(value)])
        })
        .collect();
    let bytes = response.body_mut().with_config().limit(fetch.limit).read_to_vec().map_err(|e| e.to_string())?;
    // There is no type for bytes yet, so a body is text or nothing.
    let body = String::from_utf8(bytes).map_err(|e| format!("the body is not UTF-8 text ({} bytes)", e.as_bytes().len()))?;
    Ok(Done::List(vec![Done::Number(status as f64), Done::List(headers), Done::Text(body)]))
}

fn send<B: AsSendBody>(
    request: Result<http::Request<B>, http::Error>,
    fetch: &Fetch,
) -> Result<http::Response<ureq::Body>, String> {
    let request = request.map_err(|e| e.to_string())?;
    let request = agent()
        .configure_request(request)
        .timeout_global(Some(fetch.timeout))
        .max_redirects(fetch.redirects)
        // past the limit, the last redirect is the answer
        .max_redirects_will_error(false)
        .build();
    agent().run(request).map_err(|e| e.to_string())
}
