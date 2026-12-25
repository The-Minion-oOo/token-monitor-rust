use super::*;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::time::{Duration, Instant};

fn listener() -> (TcpListener, SocketAddr) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    (listener, address)
}

/// Accepts one request on whichever endpoint it reaches and returns its head.
fn receive(proxy: &TcpListener, target: &TcpListener) -> (&'static str, String) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        for (name, listener) in [("proxy", proxy), ("target", target)] {
            match listener.accept() {
                Ok((socket, _)) => return (name, reply(socket)),
                Err(error) => assert_eq!(error.kind(), ErrorKind::WouldBlock),
            }
        }
        assert!(Instant::now() < deadline, "No request arrived.");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn reply(mut socket: TcpStream) -> String {
    socket.set_nonblocking(false).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        socket.read_exact(&mut byte).unwrap();
        head.extend(byte);
    }
    let _ = socket.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n");
    String::from_utf8(head).unwrap().to_ascii_lowercase()
}

fn environment(values: &[(&str, &str)]) -> Policy {
    Policy::from_env(|name| {
        values
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| (*value).to_owned())
    })
}

fn describe(policy: &Policy, url: &str) -> String {
    match policy.route(&url.parse().unwrap()) {
        Route::Direct => "direct".into(),
        Route::System => "system".into(),
        Route::Blocked => "blocked".into(),
        Route::Proxy(url) => url.as_str().trim_end_matches('/').into(),
    }
}

/// Sends one request and reports which endpoint received it. Every named host
/// resolves to the target, so only the route decides.
fn send(
    builder: ClientBuilder,
    url: &str,
    proxy: &TcpListener,
    target: &TcpListener,
) -> (&'static str, String) {
    let address = target.local_addr().unwrap();
    let url: Url = url
        .replace("PORT", &address.port().to_string())
        .parse()
        .unwrap();
    let builder = builder
        .timeout(Duration::from_secs(5))
        .resolve(url.host_str().unwrap(), address);
    std::thread::scope(|scope| {
        let request = scope.spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    let _ = builder
                        .build()
                        .unwrap()
                        .get(url)
                        .header("Authorization", "Bearer fixture-secret")
                        .send()
                        .await;
                });
        });
        let received = receive(proxy, target);
        request.join().unwrap();
        received
    })
}

#[test]
fn local_and_bypassed_requests_reach_the_target_and_others_the_proxy() {
    let (proxy, address) = listener();
    let (target, _) = listener();
    let address = format!("http://{address}");
    let bypass = ["direct.test".to_owned()];
    for policy in [
        environment(&[("HTTP_PROXY", &address), ("NO_PROXY", "direct.test")]),
        Policy::fixed(&address, &bypass),
    ] {
        for (url, expected) in [
            ("http://provider.test:PORT/usage", "proxy"),
            ("http://direct.test:PORT/usage", "target"),
            ("http://api.direct.test:PORT/usage", "target"),
            ("http://127.0.0.1:PORT/usage", "target"),
            ("http://app.localhost:PORT/usage", "target"),
        ] {
            assert_eq!(
                send(policy.client(), url, &proxy, &target).0,
                expected,
                "{url}"
            );
        }
    }
}

#[test]
fn a_hub_secret_stays_direct_on_private_networks_and_out_of_the_proxy_request() {
    let (proxy, address) = listener();
    let (target, _) = listener();
    let policy = Policy::fixed(&format!("http://{address}"), &[]);
    for url in [
        "http://127.0.0.1:PORT/api/stats/stream",
        "http://desktop:PORT/api/stats/stream",
        "http://desktop.local:PORT/api/stats/stream",
        "http://desktop.fixture.ts.net:PORT/api/stats/stream",
        // Settings refuses this address. The client still keeps it off the proxy.
        "http://hub.example.test:PORT/api/stats/stream",
    ] {
        let hub: Url = url.replace("PORT", "1").parse().unwrap();
        let (endpoint, head) = send(policy.hub_client(&hub), url, &proxy, &target);
        assert_eq!(endpoint, "target", "{url}");
        assert!(head.contains("authorization: bearer fixture-secret"));
    }
    let url = "https://hub.example.test:PORT/api/stats/stream";
    let hub: Url = url.replace("PORT", "1").parse().unwrap();
    let (endpoint, head) = send(policy.hub_client(&hub), url, &proxy, &target);
    assert_eq!(endpoint, "proxy");
    assert!(head.starts_with("connect hub.example.test:"));
    assert!(!head.contains("fixture-secret") && !head.contains("/api/"));
}

#[test]
fn private_hub_addresses_match_the_reference() {
    for hub in [
        "https://10.1.2.3",
        "https://172.31.0.1",
        "https://192.168.1.5",
        "https://100.64.0.1",
        "https://100.127.255.254",
        "https://169.254.1.1",
        "https://[::1]",
        "https://[fd00::1]",
        "https://[fe80::1]",
        "https://[::ffff:192.168.1.5]",
        "https://nas",
        "https://NAS.LOCAL.",
        "https://desktop.fixture.ts.net",
    ] {
        assert!(is_private_hub(&hub.parse().unwrap()), "{hub}");
    }
    for hub in [
        "https://100.128.0.1",
        "https://172.32.0.1",
        "https://8.8.8.8",
        "https://[2001:db8::1]",
        "https://hub.example.test",
        "https://ts.net.example.test",
    ] {
        assert!(!is_private_hub(&hub.parse().unwrap()), "{hub}");
    }
}

#[test]
fn environment_names_follow_the_reference_order() {
    let all = [
        ("https_proxy", " 'http://lower.test:1' "),
        ("HTTPS_PROXY", "http://upper.test:2"),
        ("HTTP_PROXY", "http://plain.test:3"),
        ("ALL_PROXY", "socks5://all.test:4"),
    ];
    let https = |values: &[(&str, &str)]| describe(&environment(values), "https://provider.test");
    assert_eq!(https(&all), "http://lower.test:1");
    assert_eq!(https(&all[1..]), "http://upper.test:2");
    assert_eq!(https(&all[2..]), "http://plain.test:3");
    assert_eq!(https(&all[3..]), "socks5h://all.test:4");
    assert_eq!(https(&[("NO_PROXY", "*")]), "system");
    assert_eq!(https(&[("HTTPS_PROXY", "  ")]), "system");
    let policy = environment(&all[..2]);
    assert_eq!(describe(&policy, "http://provider.test"), "direct");
    for unusable in [
        "ftp://proxy.test",
        "http://",
        "http://[bad",
        "socks4://proxy.test:1",
    ] {
        assert_eq!(https(&[("HTTPS_PROXY", unusable)]), "blocked", "{unusable}");
    }
}

#[test]
fn bypass_entries_match_hosts_subdomains_and_ports() {
    let policy = environment(&[
        ("HTTPS_PROXY", "http://proxy.test:1"),
        (
            "NO_PROXY",
            "example.test, *.wild.test 10.0.0.1:8443,2001:db8::1",
        ),
    ]);
    for (url, direct) in [
        ("https://example.test", true),
        ("https://API.example.test", true),
        ("https://notexample.test", false),
        ("https://wild.test", true),
        ("https://10.0.0.1:8443", true),
        ("https://10.0.0.1", false),
        ("https://[2001:db8::1]", true),
        ("https://[2001:db8::2]", false),
        ("https://localhost.", true),
        ("https://loopback", cfg!(windows)),
        ("https://[::ffff:127.0.0.1]", true),
    ] {
        assert_eq!(describe(&policy, url) == "direct", direct, "{url}");
    }
    assert_eq!(describe(&Policy::default(), "https://localhost"), "direct");
}

#[test]
fn an_unusable_proxy_never_falls_back_to_a_direct_request() {
    let (target, address) = listener();
    let client = Policy::blocked()
        .client()
        .timeout(Duration::from_secs(3))
        .resolve("provider.test", address)
        .build()
        .unwrap();
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            client
                .get(format!("http://provider.test:{}", address.port()))
                .send()
                .await
        });
    assert!(result.is_err());
    assert_eq!(target.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

#[cfg(windows)]
#[test]
fn reads_the_windows_manual_proxy_and_exceptions() {
    let route = |url: &str, listed: &str, bypass: &str| match system::manual(
        &url.parse().unwrap(),
        listed,
        bypass,
    ) {
        Route::Proxy(url) => url.as_str().trim_end_matches('/').to_owned(),
        Route::Direct => "direct".into(),
        _ => "other".into(),
    };
    let url = "https://status.example.test";
    assert_eq!(route(url, "proxy.test:80", ""), "http://proxy.test");
    let split = "http=one.test:1;https=two.test:2";
    assert_eq!(route(url, split, ""), "http://two.test:2");
    assert_eq!(route("http://example.test", split, ""), "http://one.test:1");
    assert_eq!(route(url, "http=one.test:1", ""), "direct");
    assert_eq!(route(url, "", ""), "direct");
    for bypass in [
        "*.example.test",
        "<local>;STATUS.*",
        "https://status.example.test",
        "*:443",
    ] {
        assert_eq!(route(url, "proxy.test:80", bypass), "direct", "{bypass}");
    }
    for bypass in [
        "example.test",
        "<local>",
        "http://status.example.test",
        "*:80",
    ] {
        assert_eq!(
            route(url, "proxy.test:80", bypass),
            "http://proxy.test",
            "{bypass}"
        );
    }
    assert_eq!(route("https://nas", "proxy.test:80", "<local>"), "direct");
}

#[cfg(windows)]
#[test]
fn windows_runs_a_proxy_setup_script() {
    let (server, address) = listener();
    server.set_nonblocking(false).unwrap();
    std::thread::spawn(move || {
        let script = "function FindProxyForURL(url, host) { \
            return host == \"direct.example.test\" ? \"DIRECT\" : \"PROXY proxy.test:8080\"; }";
        while let Ok((mut socket, _)) = server.accept() {
            let _ = socket.read(&mut [0; 2048]);
            let _ = write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Type: application/x-ns-proxy-autoconfig\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{script}",
                script.len()
            );
        }
    });
    let script = format!("http://{address}/fixture.pac");
    let route = |url: &str| system::automatic(&url.parse().unwrap(), false, Some(&script));
    let Some(Route::Proxy(proxy)) = route("https://status.example.test/") else {
        panic!("The setup script did not select a proxy.");
    };
    assert_eq!(proxy.as_str(), "http://proxy.test:8080/");
    assert!(matches!(
        route("https://direct.example.test/"),
        Some(Route::Direct)
    ));
}
