//! A cell's outputs as they arrive from a kernel: stream text is joined
//! into the previous output of the same stream, `\r` and backspace are
//! applied the way Jupyter applies them, `clear_output(wait=True)` waits for
//! the next output, and `update_display_data` replaces outputs by display id.

use crate::json::Object;
use crate::output::{MimeBundle, Output, OutputKind};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct OutputArea {
    outputs: Vec<Output>,
    /// `clear_output(wait=True)` was received: clear before the next output.
    clear_pending: bool,
    /// Display id → index of each output that has one (kernel messages
    /// only; not saved in the notebook).
    display_ids: Vec<(String, usize)>,
}

impl OutputArea {
    pub fn new(outputs: Vec<Output>) -> Self {
        Self {
            outputs,
            ..Self::default()
        }
    }

    pub fn outputs(&self) -> &[Output] {
        &self.outputs
    }

    pub fn into_outputs(self) -> Vec<Output> {
        self.outputs
    }

    pub fn is_empty(&self) -> bool {
        self.outputs.is_empty()
    }

    /// Adds an output, joining stream text onto the last output when it is
    /// the same stream. `display_id` is the message's `transient.display_id`.
    pub fn push(&mut self, output: Output, display_id: Option<&str>) {
        if std::mem::take(&mut self.clear_pending) {
            self.clear_now();
        }
        if let OutputKind::Stream { name, text } = &output.kind {
            if let Some(OutputKind::Stream {
                name: last_name,
                text: last_text,
            }) = self.outputs.last_mut().map(|o| &mut o.kind)
                && last_name == name
            {
                let joined = fix_stream_text(&(last_text.text() + &text.text()));
                last_text.set_text(&joined);
                return;
            }
            let mut output = output;
            if let OutputKind::Stream { text, .. } = &mut output.kind {
                let fixed = fix_stream_text(&text.text());
                text.set_text(&fixed);
            }
            self.outputs.push(output);
            return;
        }
        if let Some(id) = display_id {
            self.display_ids.push((id.to_string(), self.outputs.len()));
        }
        self.outputs.push(output);
    }

    /// `clear_output`: now, or (with `wait`) when the next output arrives.
    pub fn clear(&mut self, wait: bool) {
        if wait {
            self.clear_pending = true;
        } else {
            self.clear_now();
        }
    }

    fn clear_now(&mut self) {
        self.outputs.clear();
        self.display_ids.clear();
        self.clear_pending = false;
    }

    /// `update_display_data`: replaces the data of every output shown with
    /// `display_id`. Returns whether any was found.
    pub fn update_display(&mut self, display_id: &str, data: MimeBundle, metadata: Object) -> bool {
        let mut found = false;
        for (id, index) in &self.display_ids {
            if id != display_id {
                continue;
            }
            if let Some(output) = self.outputs.get_mut(*index) {
                match &mut output.kind {
                    OutputKind::DisplayData {
                        data: d,
                        metadata: m,
                    }
                    | OutputKind::ExecuteResult {
                        data: d,
                        metadata: m,
                        ..
                    } => {
                        *d = data.clone();
                        *m = metadata.clone();
                        found = true;
                    }
                    _ => {}
                }
            }
        }
        found
    }
}

/// Applies carriage returns and backspaces as Jupyter does: `\r\n` is a
/// newline, text before a `\r` on the same line is overwritten, and `\b`
/// deletes the character before it. A `\r` at the very end is kept, since
/// the text that overwrites the line has not arrived yet.
pub fn fix_stream_text(text: &str) -> String {
    if !text.contains(['\r', '\u{8}']) {
        return text.to_string();
    }
    let text = collapse_crlf(text);
    let mut out = String::with_capacity(text.len());
    let mut lines = text.split('\n').peekable();
    while let Some(line) = lines.next() {
        let last = lines.peek().is_none();
        let line = match line.strip_suffix('\r') {
            Some(body) if last => {
                let body = body.rsplit('\r').next().unwrap_or(body);
                format!("{}\r", apply_backspaces(body))
            }
            _ => apply_backspaces(line.rsplit('\r').next().unwrap_or(line)),
        };
        out.push_str(&line);
        if !last {
            out.push('\n');
        }
    }
    out
}

/// `\r` runs before a `\n` are a plain newline.
fn collapse_crlf(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_cr = 0usize;
    for c in text.chars() {
        match c {
            '\r' => pending_cr += 1,
            '\n' => {
                pending_cr = 0;
                out.push('\n');
            }
            c => {
                out.extend(std::iter::repeat_n('\r', pending_cr));
                pending_cr = 0;
                out.push(c);
            }
        }
    }
    out.extend(std::iter::repeat_n('\r', pending_cr));
    out
}

fn apply_backspaces(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for c in line.chars() {
        if c == '\u{8}' {
            out.pop();
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::Json;

    #[test]
    fn carriage_returns_overwrite_the_line() {
        assert_eq!(fix_stream_text("10%\r20%\r30%\n"), "30%\n");
        assert_eq!(fix_stream_text("a\r\nb"), "a\nb");
        assert_eq!(fix_stream_text("keep\nx\ry"), "keep\ny");
        assert_eq!(fix_stream_text("pending\r"), "pending\r");
        assert_eq!(fix_stream_text("ab\u{8}c"), "ac");
        assert_eq!(fix_stream_text("plain\n"), "plain\n");
    }

    #[test]
    fn joins_stream_chunks_across_a_pending_carriage_return() {
        let mut area = OutputArea::default();
        area.push(Output::stream("stdout", "start\n"), None);
        area.push(Output::stream("stdout", " 10%\r"), None);
        area.push(Output::stream("stdout", " 20%\r"), None);
        area.push(Output::stream("stdout", "100%\n"), None);
        area.push(Output::stream("stderr", "warn\n"), None);
        area.push(Output::stream("stdout", "end\n"), None);
        let texts: Vec<_> = area
            .outputs()
            .iter()
            .filter_map(|o| o.stream_text().map(|(n, t)| format!("{n}:{t}")))
            .collect();
        assert_eq!(
            texts,
            ["stdout:start\n100%\n", "stderr:warn\n", "stdout:end\n"]
        );
    }

    #[test]
    fn clear_output_wait_clears_on_next_output() {
        let mut area = OutputArea::default();
        area.push(Output::stream("stdout", "old\n"), None);
        area.clear(true);
        assert_eq!(area.outputs().len(), 1);
        area.push(Output::stream("stdout", "new\n"), None);
        assert_eq!(area.outputs().len(), 1);
        assert_eq!(
            area.outputs()[0].stream_text().map(|t| t.1),
            Some("new\n".into())
        );
        area.clear(false);
        assert!(area.is_empty());
    }

    #[test]
    fn update_display_replaces_by_id() {
        let mut area = OutputArea::default();
        let content = serde_json::json!({"data": {"text/plain": "0%"}, "metadata": {}});
        let output = Output::from_message("display_data", &content).expect("display");
        area.push(output, Some("bar"));
        let data = MimeBundle(Object(vec![("text/plain".into(), Json::from("100%"))]));
        assert!(area.update_display("bar", data, Object::default()));
        assert!(!area.update_display("other", MimeBundle::default(), Object::default()));
        let OutputKind::DisplayData { data, .. } = &area.outputs()[0].kind else {
            panic!("display data");
        };
        assert_eq!(data.text("text/plain").as_deref(), Some("100%"));
    }
}
