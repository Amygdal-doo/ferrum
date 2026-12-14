//! Port forwarding through a `RemoteHost`: a local listener whose
//! connections are tunnels to a TCP port on the server's side (here an
//! echo server on this machine's loopback, the server in this process).

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

use ferrumeditor_host::HostId;
use ferrumeditor_remote::{Loopback, RemoteHost};

/// A line echo server on 127.0.0.1; its port.
fn echo_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut out = stream.try_clone().expect("clone");
                for line in BufReader::new(stream).lines() {
                    let Ok(line) = line else { break };
                    if writeln!(out, "echo:{line}").is_err() {
                        break;
                    }
                }
            });
        }
    });
    port
}

/// Reads one line; `None` when the connection closed first.
fn read_line(stream: TcpStream) -> Option<String> {
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("timeout");
    let mut line = String::new();
    match BufReader::new(stream).read_line(&mut line) {
        Ok(0) => None,
        Ok(_) => Some(line.trim_end().to_string()),
        Err(error) => panic!("read: {error}"),
    }
}

fn round_trip(port: u16, text: &str) -> Option<String> {
    let stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to the forward");
    let mut out = stream.try_clone().expect("clone");
    writeln!(out, "{text}").expect("write");
    read_line(stream)
}

#[test]
fn a_forwarded_port_reaches_the_remote_side_across_a_reconnect() {
    let echo = echo_server();
    let host = RemoteHost::connect(
        HostId::Container("c0ffee".into()),
        Loopback::in_process(|reader, writer| {
            ferrum_remote_server::serve(reader, writer).ok();
        }),
    )
    .expect("connect");
    let forward = host.forward_port(0, "127.0.0.1", echo).expect("forward");
    assert_eq!(forward.remote(), ("127.0.0.1", echo));
    let local = forward.local().port();
    assert_eq!(round_trip(local, "one").as_deref(), Some("echo:one"));
    assert_eq!(round_trip(local, "two").as_deref(), Some("echo:two"));

    // Down: connections are closed at once; back up: they work again.
    host.disconnect();
    let refused = TcpStream::connect(("127.0.0.1", local)).expect("still listening");
    assert_eq!(read_line(refused), None);
    host.reconnect().expect("reconnect");
    assert_eq!(round_trip(local, "three").as_deref(), Some("echo:three"));

    // Nothing listens on the remote port: the local connection closes.
    let unused = TcpListener::bind("127.0.0.1:0").expect("bind");
    let dead = unused.local_addr().expect("addr").port();
    drop(unused);
    let closed = host.forward_port(0, "127.0.0.1", dead).expect("forward");
    let stream = TcpStream::connect(closed.local()).expect("connect");
    assert_eq!(read_line(stream), None);

    // Dropped: it stops listening.
    drop(forward);
    std::thread::sleep(Duration::from_millis(100));
    assert!(TcpStream::connect(("127.0.0.1", local)).is_err());
}
