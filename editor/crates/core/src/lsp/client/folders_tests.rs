//! Workspace folders: `initialize` with several roots, the answer to
//! `workspace/workspaceFolders` and `didChangeWorkspaceFolders`.

use super::*;
use futures::channel::mpsc::unbounded;
use futures::executor::block_on;
use std::io::BufReader;

fn roots(names: &[&str]) -> Vec<PathBuf> {
    names
        .iter()
        .map(|n| PathBuf::from(format!("/tmp/{n}")))
        .collect()
}

#[test]
fn initialize_lists_every_root() {
    let params = initialize_params(&roots(&["api", "web", "docs"]), None);
    assert_eq!(params["rootUri"], "file:///tmp/api");
    assert_eq!(params["rootPath"], "/tmp/api");
    let folders = params["workspaceFolders"].as_array().expect("folders");
    assert_eq!(folders.len(), 3);
    assert_eq!(folders[1], json!({"uri": "file:///tmp/web", "name": "web"}));
    assert_eq!(folders[2]["name"], "docs");
    assert_eq!(
        params["capabilities"]["workspace"]["workspaceFolders"],
        true
    );
    // One root is what single-folder callers always sent.
    let one = initialize_params(&roots(&["p"]), None);
    assert_eq!(one["workspaceFolders"].as_array().map(Vec::len), Some(1));
}

#[test]
fn folder_support_reads_capabilities() {
    let none = FolderSupport::from_capabilities(&json!({}));
    assert_eq!(none, FolderSupport::default());
    let flag = FolderSupport::from_capabilities(&json!({"workspace": {"workspaceFolders":
        {"supported": true, "changeNotifications": true}}}));
    assert!(flag.supported && flag.change_notifications);
    // A registration id means it registers for the notifications.
    let id = FolderSupport::from_capabilities(&json!({"workspace": {"workspaceFolders":
        {"supported": true, "changeNotifications": "folders-id"}}}));
    assert!(id.change_notifications);
}

/// A server that supports folders: asks the client for them after
/// `initialized` and reports the answer, and reports every folder change
/// (as `folders` / `changed` notifications back to the client).
fn folder_server(
    change_notifications: bool,
) -> (
    Client,
    futures::channel::mpsc::UnboundedReceiver<ServerEvent>,
) {
    let (client_read, mut server_write) = std::io::pipe().expect("pipe");
    let (server_read, client_write) = std::io::pipe().expect("pipe");
    std::thread::spawn(move || {
        let mut input = BufReader::new(server_read);
        while let Ok(Some(message)) = read_message(&mut input) {
            let method = message["method"].as_str().unwrap_or_default().to_string();
            let reply = match method.as_str() {
                "initialize" => json!({"jsonrpc": "2.0", "id": 0, "result": {"capabilities": {
                    "workspace": {"workspaceFolders": {
                        "supported": true, "changeNotifications": change_notifications}}}}}),
                "initialized" => json!({"jsonrpc": "2.0", "id": "wf",
                    "method": "workspace/workspaceFolders"}),
                "" if message["id"] == "wf" => json!({"jsonrpc": "2.0", "method": "folders",
                    "params": message["result"]}),
                "workspace/didChangeWorkspaceFolders" => json!({"jsonrpc": "2.0",
                    "method": "changed", "params": message["params"]}),
                "exit" => break,
                _ => continue,
            };
            write_message(&mut server_write, &reply).expect("write");
        }
    });
    let (tx, rx) = unbounded();
    let client = Client::start_with_roots(
        "folders",
        client_read,
        client_write,
        &roots(&["api", "web"]),
        None,
        tx,
        None,
    );
    (client, rx)
}

fn next_notification(
    events: &mut futures::channel::mpsc::UnboundedReceiver<ServerEvent>,
    wanted: &str,
) -> Value {
    use futures::StreamExt;
    loop {
        match block_on(events.next()) {
            Some(ServerEvent::Notification { method, params }) if method == wanted => {
                return params;
            }
            Some(_) => {}
            None => panic!("events ended before {wanted}"),
        }
    }
}

#[test]
fn server_gets_the_folders_and_their_changes() {
    let (client, mut events) = folder_server(true);
    let folders = next_notification(&mut events, "folders");
    assert_eq!(
        folders,
        json!([
            {"uri": "file:///tmp/api", "name": "api"},
            {"uri": "file:///tmp/web", "name": "web"},
        ])
    );
    let support = client.folder_support();
    assert!(support.supported && support.change_notifications);

    let added = roots(&["docs"]);
    let removed = roots(&["api"]);
    assert!(client.did_change_workspace_folders(&added, &removed));
    let changed = next_notification(&mut events, "changed");
    assert_eq!(
        changed["event"]["added"],
        json!([{"uri": "file:///tmp/docs", "name": "docs"}])
    );
    assert_eq!(changed["event"]["removed"][0]["name"], "api");
    assert_eq!(client.workspace_folders(), roots(&["web", "docs"]));
    // Nothing new: nothing sent, still fine.
    assert!(client.did_change_workspace_folders(&roots(&["web"]), &roots(&["gone"])));
    client.notify("exit", Value::Null);
}

#[test]
fn servers_without_change_notifications_keep_their_folders() {
    let (client, mut events) = folder_server(false);
    next_notification(&mut events, "folders");
    assert!(!client.did_change_workspace_folders(&roots(&["docs"]), &[]));
    assert_eq!(client.workspace_folders(), roots(&["api", "web"]));
    client.notify("exit", Value::Null);
}
