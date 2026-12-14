//! FerrumTerm: a GPUI terminal window on top of the persistent FerrumTerm
//! server. Tabs are the session's windows, splits are its blocks. Close the
//! window any time — agents keep running; reopen (or `fterm attach` from
//! anywhere, even over SSH) to pick up where you left off.
//!
//! The window's content is `ferrumterm_ui::TermView`, the same view
//! FerrumIDE and FerrumEngineer embed as a pane.
//!
//! `ferrumterm [folder | script | ssh://host]…` and `ferrumterm -e
//! <command>…` (xdg-terminal-exec); Finder's Open With and `ssh://` links
//! arrive the same way (see `ferrum_defaults::open::term_action`).

use ferrum_defaults::open::{Opened, TermAction, is_executable, shell_quote, term_action};
use ferrum_ui::AppConfig;
use ferrum_ui::gpui::App;
use ferrum_ui::open::ViewSlot;
// The view posts agent notifications itself (toast, system, sound;
// clicking the toast shows the terminal), see `TermViewOptions::standalone`.
use ferrumterm_ui::{TermView, TermViewOptions};

fn main() {
    // Git asks for credentials by running this executable as its askpass
    // helper (the FerrumGIT pane).
    if let Some(code) = ferrumgit_ui::askpass_main() {
        std::process::exit(code);
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()),
        )
        .init();

    let exec = exec_argument(std::env::args().skip(1));
    let view = ViewSlot::<TermView>::default();
    let handler_view = view.clone();
    let mut config = AppConfig::new("FerrumTerm")
        .unified_titlebar()
        .size(1100., 700.)
        .min_size(420., 260.)
        .app(ferrumterm_ui::app_info())
        .on_open(move |items, cx| open(&handler_view, items, cx));
    if exec.is_none() {
        config = config.open_args();
    }
    ferrum_ui::run(config, move |window, cx| {
        ferrum_account_ui::init(ferrum_account_ui::AccountApp::Term, cx);
        ferrumterm_ui::init(cx);
        ferrumterm_ui::bind_search_keys(cx);
        ferrumagent_ui::init(cx);
        ferrumgit_ui::init(cx);
        let term = TermView::new(TermViewOptions::standalone(), window, cx);
        if let Some(command) = exec {
            term.update(cx, |term, cx| {
                term.run_command(&command, std::env::current_dir().ok(), cx);
            });
        }
        view.set(&term, window);
        term
    });
}

/// `-e <command> [args…]`: the command line to run (xdg-terminal-exec).
fn exec_argument(mut args: impl Iterator<Item = String>) -> Option<String> {
    args.by_ref().find(|a| a == "-e")?;
    let words: Vec<String> = args.map(|a| shell_quote(&a)).collect();
    (!words.is_empty()).then(|| words.join(" "))
}

fn open(view: &ViewSlot<TermView>, items: Vec<Opened>, cx: &mut App) {
    for item in items {
        let Some(action) = term_action(&item, is_executable) else {
            eprintln!("ferrumterm: can't open {item:?}");
            continue;
        };
        view.update(cx, |term, _, cx| match action {
            TermAction::NewTab(dir) => term.new_tab(Some(dir), cx),
            TermAction::Run { command, cwd } => {
                let cwd = (!cwd.as_os_str().is_empty()).then_some(cwd);
                term.run_command(&command, cwd, cx);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dash_e_runs_the_rest_as_one_command() {
        let args = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(exec_argument(args(&[]).into_iter()), None);
        assert_eq!(exec_argument(args(&["-e"]).into_iter()), None);
        assert_eq!(
            exec_argument(args(&["-e", "htop", "-d", "10"]).into_iter()).as_deref(),
            Some("htop -d 10")
        );
        assert_eq!(
            exec_argument(args(&["-e", "less", "my file"]).into_iter()).as_deref(),
            Some("less 'my file'")
        );
    }
}
