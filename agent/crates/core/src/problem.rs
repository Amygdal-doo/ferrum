//! A problem (a language server's diagnostic) handed to the agent from the
//! editor's code actions: "Fix with Agent" sends [`Problem::prompt`] in a
//! new thread; "Add to Chat" adds [`Problem::mention`] and
//! [`Problem::summary`] to the composer.

use crate::context::Mention;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// Relative to the project when inside it.
    pub path: String,
    /// "error", "warning"…
    pub severity: String,
    pub message: String,
    /// The server that reported it (`rustc`, `eslint`), when known.
    pub source: Option<String>,
    /// The problem's lines, 1-based.
    pub start_line: usize,
    pub end_line: usize,
    /// The code around it and its first line (1-based).
    pub code: String,
    pub code_start_line: usize,
}

impl Problem {
    fn origin(&self) -> String {
        match &self.source {
            Some(source) if !source.is_empty() => format!(" ({source})"),
            _ => String::new(),
        }
    }

    fn place(&self) -> String {
        if self.end_line > self.start_line {
            format!("{}:{}-{}", self.path, self.start_line, self.end_line)
        } else {
            format!("{}:{}", self.path, self.start_line)
        }
    }

    fn code_end_line(&self) -> usize {
        self.code_start_line + self.code.lines().count().max(1) - 1
    }

    /// One line for the composer.
    pub fn summary(&self) -> String {
        format!(
            "Fix this {}{} at {}: {}",
            self.severity,
            self.origin(),
            self.place(),
            self.message.lines().next().unwrap_or_default()
        )
    }

    /// The whole request: the problem, where it is, and the code around it.
    pub fn prompt(&self) -> String {
        format!(
            "Fix this {severity}{origin} in {place}:\n\n{message}\n\n\
             The code around it ({path} lines {first}-{last}):\n```\n{code}\n```\n\n\
             Make the smallest change that fixes it; read more of the file if you need to.",
            severity = self.severity,
            origin = self.origin(),
            place = self.place(),
            message = self.message.trim(),
            path = self.path,
            first = self.code_start_line,
            last = self.code_end_line(),
            code = self.code.trim_end_matches('\n'),
        )
    }

    /// The code around it as a context chip.
    pub fn mention(&self) -> Mention {
        Mention::Selection {
            path: self.path.clone(),
            start_line: self.code_start_line,
            end_line: self.code_end_line(),
            text: self.code.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_summary_and_chip() {
        let problem = Problem {
            path: "src/main.rs".into(),
            severity: "error".into(),
            message: "mismatched types\nexpected `u32`".into(),
            source: Some("rustc".into()),
            start_line: 4,
            end_line: 4,
            code: "fn main() {\n    let x: u32 = \"a\";\n}\n".into(),
            code_start_line: 3,
        };
        assert_eq!(
            problem.summary(),
            "Fix this error (rustc) at src/main.rs:4: mismatched types"
        );
        let prompt = problem.prompt();
        assert!(prompt.starts_with(
            "Fix this error (rustc) in src/main.rs:4:\n\nmismatched types\nexpected `u32`"
        ));
        assert!(
            prompt.contains(
                "(src/main.rs lines 3-5):\n```\nfn main() {\n    let x: u32 = \"a\";\n}\n```"
            ),
            "{prompt}"
        );
        assert_eq!(
            problem.mention(),
            Mention::Selection {
                path: "src/main.rs".into(),
                start_line: 3,
                end_line: 5,
                text: problem.code.clone(),
            }
        );
        let wide = Problem {
            source: None,
            end_line: 6,
            ..problem
        };
        assert!(
            wide.summary()
                .starts_with("Fix this error at src/main.rs:4-6:")
        );
    }
}
