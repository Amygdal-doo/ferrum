use super::report::{Period, Report, short};
use super::usage::*;

const CLAUDE: &str = r#"{"type":"assistant","timestamp":"2026-12-03T10:00:00Z","cwd":"/code/app","requestId":"r1","message":{"id":"m1","model":"claude-opus-5-5","usage":{"input_tokens":10,"output_tokens":20,"cache_read_input_tokens":300,"cache_creation_input_tokens":40}}}
{"type":"assistant","timestamp":"2026-12-03T10:00:01Z","cwd":"/code/app","requestId":"r1","message":{"id":"m1","model":"claude-opus-5-5","usage":{"input_tokens":10,"output_tokens":20,"cache_read_input_tokens":300,"cache_creation_input_tokens":40}}}
{"type":"assistant","timestamp":"2026-12-03T11:00:00Z","cwd":"/code/app","message":{"id":"m2","model":"<synthetic>","usage":{"input_tokens":1,"output_tokens":1}}}
{"type":"user","timestamp":"2026-12-03T11:00:00Z","message":{"content":"usage"}}"#;

#[test]
fn claude_counts_each_answer_once() {
    let records = parse_claude(CLAUDE);
    assert_eq!(records.len(), 1);
    let r = &records[0];
    assert_eq!(
        (r.tool, &*r.model, &*r.project),
        (Tool::Claude, "claude-opus-5-5", "/code/app")
    );
    assert_eq!(
        r.tokens,
        Tokens {
            input: 10,
            output: 20,
            cache_read: 300,
            cache_write: 40
        }
    );
}

const CODEX: &str = r#"{"timestamp":"2026-12-03T10:00:00Z","type":"session_meta","payload":{"cwd":"/code/api"}}
{"timestamp":"2026-12-03T10:00:00Z","type":"turn_context","payload":{"model":"gpt-5.5-codex"}}
{"timestamp":"2026-12-03T10:00:05Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":120},"last_token_usage":{"input_tokens":100,"cached_input_tokens":60,"output_tokens":20}},"rate_limits":{"primary":{"used_percent":12.0,"window_minutes":300,"resets_at":1794863705}}}}
{"timestamp":"2026-12-03T10:00:06Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":120},"last_token_usage":{"input_tokens":100,"cached_input_tokens":60,"output_tokens":20}},"rate_limits":{"primary":{"used_percent":14.0,"window_minutes":300,"resets_at":1794863705}}}}"#;

#[test]
fn codex_counts_turns_and_keeps_the_last_limits() {
    let (records, limits) = parse_codex(CODEX);
    assert_eq!(records.len(), 1);
    assert_eq!(&*records[0].model, "gpt-5.5-codex");
    assert_eq!(&*records[0].project, "/code/api");
    assert_eq!(
        records[0].tokens,
        Tokens {
            input: 40,
            output: 20,
            cache_read: 60,
            cache_write: 0
        }
    );
    let primary = limits.and_then(|l| l.primary).map(|l| l.used_percent);
    assert_eq!(primary, Some(14.0));
}

#[test]
fn gemini_keeps_the_last_write_of_a_message() {
    let chat = r#"{"id":"a","timestamp":"2026-12-03T10:00:00Z","model":"gemini-3-pro","tokens":{"input":100,"output":5,"cached":40,"thoughts":5}}
{"id":"a","timestamp":"2026-12-03T10:00:00Z","model":"gemini-3-pro","tokens":{"input":100,"output":10,"cached":40,"thoughts":5}}"#;
    let records = parse_gemini(chat, "website");
    assert_eq!(records.len(), 1);
    assert_eq!(
        records[0].tokens,
        Tokens {
            input: 60,
            output: 15,
            cache_read: 40,
            cache_write: 0
        }
    );
    assert_eq!(&*records[0].project, "website");
}

#[test]
fn opencode_reads_assistant_messages() {
    let rows = r#"{"role":"user","time":{"created":1796292000000}}
{"role":"assistant","modelID":"kimi-k3","path":{"cwd":"/code/web"},"time":{"created":1796292000000},"tokens":{"input":7,"output":3,"reasoning":1,"cache":{"read":2,"write":0}}}
{"role":"assistant","modelID":"x","time":{"created":1796292000000},"tokens":{"input":0,"output":0,"reasoning":0,"cache":{"read":0,"write":0}}}"#;
    let records = parse_opencode(rows);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].tokens.total(), 13);
}

#[test]
fn report_adds_up_a_period() {
    let mut records = parse_claude(CLAUDE);
    records.extend(parse_codex(CODEX).0);
    let today = records[0].day;
    let report = Report::new(&records, Period::Week, today);
    assert_eq!(report.days.len(), 7);
    assert_eq!(
        report.days.last().map(|d| d.1.values().sum::<u64>()),
        Some(370 + 120)
    );
    assert_eq!(report.models[0].1, "claude-opus-5-5");
    assert_eq!(report.projects[0].0, "/code/app");
    assert_eq!(
        report.tools[&Tool::Codex].top_model.as_deref(),
        Some("gpt-5.5-codex")
    );
    let yesterday = Report::new(&records, Period::Today, today + chrono::Days::new(1));
    assert_eq!(yesterday.total.total(), 0);
}

#[test]
fn short_numbers() {
    assert_eq!(short(950), "950");
    assert_eq!(short(1_250), "1.2K");
    assert_eq!(short(3_400_000), "3.4M");
}

/// Reads this machine's real logs: `cargo test -p ferrumterm-ui --lib
/// real_logs -- --ignored --nocapture`.
#[test]
#[ignore]
fn real_logs() {
    let home = std::path::PathBuf::from(std::env::var_os("HOME").expect("HOME"));
    let mut scanner = Scanner::default();
    let start = std::time::Instant::now();
    let scan = scanner.scan(&home);
    let first = start.elapsed();
    let start = std::time::Instant::now();
    scanner.scan(&home);
    println!(
        "records {} first {first:?} again {:?}",
        scan.records.len(),
        start.elapsed()
    );
    let today = chrono::Local::now().date_naive();
    for period in Period::ALL {
        let report = Report::new(&scan.records, period, today);
        for (tool, total) in &report.tools {
            println!(
                "{:?} {tool:?} {} answers {} {:?}",
                period,
                short(total.tokens.total()),
                total.messages,
                total.top_model
            );
        }
    }
    println!("{:?}", scan.codex_limits);
}
