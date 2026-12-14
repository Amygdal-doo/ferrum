//! The host conformance suite against this machine.

use ferrumeditor_host::conformance::run_conformance;
use ferrumeditor_host::{Host, HostId, LocalHost, TerminalEndpoint};

#[test]
fn local_host_conforms() {
    let dir = tempfile::tempdir().expect("tempdir");
    run_conformance(&LocalHost, dir.path());
}

#[test]
fn local_host_identity() {
    assert_eq!(LocalHost.id(), HostId::Local);
    assert!(LocalHost.id().is_local());
    assert_eq!(LocalHost.terminal_endpoint(), TerminalEndpoint::Local);
    assert_eq!(HostId::Ssh("box".into()).to_string(), "ssh:box");
    assert_eq!(HostId::Container("c1".into()).to_string(), "container:c1");
}
