//! The client side of the handshake, against scripted servers.

use std::io;
use std::sync::Arc;

use ferrumeditor_host::HostId;
use ferrumeditor_remote::{Loopback, RemoteHost, version_mismatch};
use ferrumeditor_remote_proto::{
    CONTROL, ClientMsg, Hello, REVISION, ServerMsg, decode_control, encode_control, read_frame,
    write_frame,
};

/// Reads the client's hello and answers with `reply`.
fn scripted(reply: Option<ServerMsg>) -> Loopback {
    let reply = Arc::new(reply);
    Loopback::in_process(move |mut reader, mut writer| {
        let frame = read_frame(&mut reader).expect("read").expect("frame");
        let hello: ClientMsg = decode_control(&frame.body).expect("decode");
        assert!(matches!(hello, ClientMsg::Hello(h) if h.revision == REVISION));
        if let Some(reply) = reply.as_ref() {
            let body = encode_control(reply).expect("encode");
            write_frame(&mut writer, CONTROL, &body).expect("write");
        }
    })
}

fn connect(transport: Loopback) -> io::Result<RemoteHost> {
    RemoteHost::connect(HostId::Container("fake".into()), transport)
}

#[test]
fn another_server_revision_is_refused() {
    let error = connect(scripted(Some(ServerMsg::Hello(Hello {
        revision: REVISION + 1,
        version: "9.9.9".into(),
        ..Hello::current()
    }))))
    .err()
    .expect("refused");
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    let mismatch = version_mismatch(&error).expect("mismatch inside");
    assert_eq!(
        (
            mismatch.client,
            mismatch.server,
            mismatch.server_version.as_str()
        ),
        (REVISION, REVISION + 1, "9.9.9")
    );
    assert!(error.to_string().contains("revision"));
}

#[test]
fn a_server_that_hangs_up_or_does_not_say_hello_is_refused() {
    let error = connect(scripted(None)).err().expect("refused");
    assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    assert!(version_mismatch(&error).is_none());

    let error = connect(scripted(Some(ServerMsg::Changed {
        watch: 1,
        paths: Vec::new(),
    })))
    .err()
    .expect("refused");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
}

#[test]
fn a_missing_server_binary_fails_to_connect() {
    let error = connect(Loopback::binary("/nonexistent/ferrum-remote-server"))
        .err()
        .expect("no binary");
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
}
