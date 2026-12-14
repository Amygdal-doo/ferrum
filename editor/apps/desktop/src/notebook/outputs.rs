//! A cell's outputs on screen: text with ANSI colours (streams, results,
//! tracebacks), PNG / JPEG / GIF / SVG images decoded once through the
//! image viewer's decoder, Markdown, and HTML shown as its text.

use std::sync::Arc;

use ferrum_ui::components::StyledTypography;
use ferrum_ui::prelude::*;
use ferrumci_core::ansi;
use ferrumeditor_core::images::{self, ImageFormat};
use ferrumeditor_core::markdown::{self, Block};
use ferrumeditor_notebook::{Output, OutputKind, Rich};
use gpui::{HighlightStyle, ObjectFit, StyledImage, StyledText, img};

/// Longer text outputs show their first lines and say how many are left.
const MAX_LINES: usize = 5_000;

/// One output, ready to draw.
#[derive(Clone)]
pub enum Shown {
    Text {
        text: String,
        error: bool,
    },
    Image {
        image: Arc<gpui::Image>,
        width: u32,
        height: u32,
    },
    Markdown(Vec<Block>),
    /// An output that could not be shown, and why.
    Note(String),
}

impl std::fmt::Debug for Shown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Text { text, error } => write!(f, "Text({text:?}, error: {error})"),
            Self::Image { width, height, .. } => write!(f, "Image({width}×{height})"),
            Self::Markdown(_) => write!(f, "Markdown"),
            Self::Note(note) => write!(f, "Note({note:?})"),
        }
    }
}

pub fn prepare(outputs: &[Output]) -> Vec<Shown> {
    outputs.iter().filter_map(prepare_one).collect()
}

fn prepare_one(output: &Output) -> Option<Shown> {
    let error = match &output.kind {
        OutputKind::Error { .. } => true,
        OutputKind::Stream { name, .. } => name == "stderr",
        _ => false,
    };
    Some(match output.render()? {
        Rich::Text(text) => Shown::Text { text, error },
        Rich::Markdown(text) => Shown::Markdown(markdown::parse(&text)),
        Rich::Svg(svg) => image(ImageFormat::Svg, svg.into_bytes()),
        Rich::Image { mime, bytes } => {
            let format = match mime.as_str() {
                "image/png" => ImageFormat::Png,
                "image/jpeg" => ImageFormat::Jpeg,
                "image/gif" => ImageFormat::Gif,
                other => return Some(Shown::Note(format!("{other} is not shown"))),
            };
            image(format, bytes)
        }
    })
}

fn image(format: ImageFormat, bytes: Vec<u8>) -> Shown {
    match images::decode(format, bytes) {
        Ok(decoded) => {
            let gpui_format = match decoded.bytes_format {
                ImageFormat::Jpeg => gpui::ImageFormat::Jpeg,
                ImageFormat::Gif => gpui::ImageFormat::Gif,
                _ => gpui::ImageFormat::Png,
            };
            Shown::Image {
                image: Arc::new(gpui::Image::from_bytes(gpui_format, decoded.bytes)),
                width: decoded.width,
                height: decoded.height,
            }
        }
        Err(error) => Shown::Note(format!("The image could not be shown: {error}")),
    }
}

/// The text, its colour runs from ANSI codes, and a note when cut short.
fn ansi_text(text: &str, cx: &App) -> (String, Vec<(std::ops::Range<usize>, HighlightStyle)>) {
    let colors = cx.theme().colors();
    let mut out = String::new();
    let mut runs = Vec::new();
    let mut lines = text.split('\n');
    for (i, line) in lines.by_ref().enumerate() {
        if i == MAX_LINES {
            break;
        }
        if i > 0 {
            out.push('\n');
        }
        for span in ansi::parse(line) {
            let start = out.len();
            out.push_str(&span.text);
            let mut style = HighlightStyle::default();
            if let Some(fg) = span.fg {
                style.color = Some(crate::ci::logview::ansi_color(fg, colors));
            }
            if span.bold {
                style.font_weight = Some(gpui::FontWeight::BOLD);
            }
            if style != HighlightStyle::default() && start < out.len() {
                runs.push((start..out.len(), style));
            }
        }
    }
    let rest = lines.count();
    if rest > 0 {
        out.push_str(&format!("\n… {rest} more lines"));
    }
    (out, runs)
}

/// The outputs under a cell, or `None` when it has none.
pub fn render(shown: &[Shown], key: u64, cx: &App) -> Option<AnyElement> {
    if shown.is_empty() {
        return None;
    }
    let colors = cx.theme().colors().clone();
    let items = shown.iter().enumerate().map(|(i, item)| match item {
        Shown::Text { text, error } => {
            let (text, runs) = ansi_text(text.trim_end_matches('\n'), cx);
            div()
                .w_full()
                .px_2()
                .py_1()
                .font_buffer(cx)
                .text_buffer(cx)
                .text_color(colors.text)
                .when(*error, |this| this.bg(colors.element_background))
                .child(StyledText::new(text).with_highlights(runs))
                .into_any_element()
        }
        Shown::Image {
            image,
            width,
            height,
        } => div()
            .px_2()
            .py_1()
            .child(
                img(image.clone())
                    .max_w_full()
                    .w(px(*width as f32))
                    .h(px(*height as f32))
                    .object_fit(ObjectFit::ScaleDown),
            )
            .into_any_element(),
        Shown::Markdown(blocks) => v_flex()
            .id(("notebook-output-md", key as usize * 1000 + i))
            .px_2()
            .py_1()
            .gap_2()
            .children(crate::markdown_preview::render_blocks(blocks, cx))
            .into_any_element(),
        Shown::Note(note) => div()
            .px_2()
            .py_1()
            .child(Label::new(note.clone()).color(Color::Muted))
            .into_any_element(),
    });
    Some(
        v_flex()
            .w_full()
            .debug_selector(move || format!("notebook-outputs-{key}"))
            .children(items)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrumeditor_jupyter::fake::PNG_BASE64;

    fn output(msg_type: &str, content: serde_json::Value) -> Output {
        Output::from_message(msg_type, &content).expect("an output")
    }

    #[test]
    fn prepares_text_images_and_errors() {
        let shown = prepare(&[
            output(
                "stream",
                serde_json::json!({"name": "stdout", "text": "hi\n"}),
            ),
            output(
                "display_data",
                serde_json::json!({"data": {"image/png": PNG_BASE64, "text/plain": "<Image>"}}),
            ),
            output(
                "display_data",
                serde_json::json!({"data": {"text/html": "<b>bold</b>", "text/plain": "x"}}),
            ),
            Output::error(
                "ValueError",
                "bad",
                vec!["\u{1b}[31mValueError\u{1b}[0m: bad".into()],
            ),
        ]);
        assert!(matches!(&shown[0], Shown::Text { text, error: false } if text == "hi\n"));
        assert!(matches!(
            &shown[1],
            Shown::Image {
                width: 1,
                height: 1,
                ..
            }
        ));
        assert!(matches!(&shown[2], Shown::Text { text, .. } if text.contains("bold")));
        assert!(matches!(&shown[3], Shown::Text { error: true, .. }));
    }

    #[test]
    fn svg_is_drawn_to_an_image() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="2"><rect width="4" height="2"/></svg>"#;
        let shown = prepare(&[output(
            "display_data",
            serde_json::json!({"data": {"image/svg+xml": svg}}),
        )]);
        assert!(matches!(
            &shown[0],
            Shown::Image {
                width: 4,
                height: 2,
                ..
            }
        ));
    }
}
