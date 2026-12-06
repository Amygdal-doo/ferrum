//! "What's new": after an update every Ferrum app shows, once, what changed
//! since the version the user last ran (highlights with an optional picture,
//! then what was fixed). The app lists its releases with
//! [`crate::AppInfo::releases`]; the version each app last showed is kept in
//! `~/.ferrum/whats-new.json`. The app menu reopens it.

use std::collections::BTreeMap;
use std::sync::Arc;

use gpui::{App, Image, ImageFormat, IntoElement, RenderImage, Window, div, img, prelude::*, px};
use serde::{Deserialize, Serialize};

use crate::components::{Color, Label, LabelCommon, LabelSize, h_flex, v_flex};
use crate::modal::Modal;
use crate::prefs;
use crate::settings::widgets::primary_button;
use crate::theme::ActiveTheme;

/// One release, newest first in the app's list.
#[derive(Debug, Clone, Copy)]
pub struct Release {
    /// `0.29.0` (pre-release suffixes of the running build are ignored).
    pub version: &'static str,
    /// Shown next to the version, e.g. `Dec 4`.
    pub date: &'static str,
    pub highlights: &'static [Highlight],
    /// One line each, under "Also fixed".
    pub fixed: &'static [&'static str],
}

/// A new feature: a title, a sentence or two and, optionally, a PNG
/// (`include_bytes!`), drawn above the text.
#[derive(Debug, Clone, Copy)]
pub struct Highlight {
    pub title: &'static str,
    pub body: &'static str,
    pub image: Option<&'static [u8]>,
}

impl Highlight {
    pub const fn new(title: &'static str, body: &'static str) -> Self {
        Self {
            title,
            body,
            image: None,
        }
    }

    pub const fn image(mut self, png: &'static [u8]) -> Self {
        self.image = Some(png);
        self
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct SeenState {
    /// Binary → the version whose notes it last showed.
    seen: BTreeMap<String, String>,
}

fn state_file() -> Option<std::path::PathBuf> {
    prefs::path("whats-new.json")
}

/// The release version of this build (`FERRUM_VERSION` when it was built),
/// `None` for development builds.
pub fn running_version() -> Option<&'static str> {
    option_env!("FERRUM_VERSION").filter(|v| !v.is_empty())
}

/// `0.29.0-alpha.1` → `[0, 29, 0]`.
fn numbers(version: &str) -> Vec<u64> {
    let core = version.trim_start_matches('v');
    let core = core.split(['-', '+']).next().unwrap_or_default();
    core.split('.').map(|n| n.parse().unwrap_or(0)).collect()
}

/// The releases to show when `current` runs and `seen` was shown last:
/// those after `seen` up to `current`. Never seen (the first update since
/// this existed): only `current`'s own notes.
pub fn to_show<'a>(releases: &'a [Release], current: &str, seen: Option<&str>) -> Vec<&'a Release> {
    let current = numbers(current);
    let seen = seen.map(numbers);
    if seen.as_ref() == Some(&current) {
        return Vec::new();
    }
    releases
        .iter()
        .filter(|r| {
            let v = numbers(r.version);
            match &seen {
                Some(seen) => v > *seen && v <= current,
                None => v == current,
            }
        })
        .collect()
}

/// What to show for `binary` now (and remembers it was shown). `onboarding`:
/// the walkthrough is about to run, so a new user gets no notes.
/// `FERRUM_WHATS_NEW=1` shows the newest release in any build.
pub(crate) fn take_pending(
    binary: &str,
    releases: &'static [Release],
    onboarding: bool,
) -> Vec<&'static Release> {
    if std::env::var_os("FERRUM_WHATS_NEW").is_some_and(|v| v == "1") {
        return releases.iter().take(1).collect();
    }
    let (Some(current), Some(file)) = (running_version(), state_file()) else {
        return Vec::new();
    };
    let mut state: SeenState = prefs::read(&file);
    let seen = state.seen.get(binary).map(String::as_str);
    let show = if onboarding {
        Vec::new()
    } else {
        to_show(releases, current, seen)
    };
    if seen != Some(current) {
        state.seen.insert(binary.to_owned(), current.to_owned());
        if let Err(error) = prefs::write(&file, &state) {
            eprintln!("ferrum: could not save {}: {error}", file.display());
        }
    }
    show
}

/// A decoded picture and its height / width.
type Picture = (Arc<RenderImage>, f32);

/// The releases being shown, with their pictures decoded once.
pub(crate) struct Shown {
    app: &'static str,
    /// Each release with its highlights' pictures.
    releases: Vec<(&'static Release, Vec<Option<Picture>>)>,
}

/// Width of the notes window, and of a picture in it (inside the padding).
const WIDTH: f32 = 680.;
const PICTURE_WIDTH: f32 = WIDTH - 34.;

/// Height / width of a PNG, from its header.
fn png_ratio(png: &[u8]) -> Option<f32> {
    let size = |at: usize| Some(u32::from_be_bytes(png.get(at..at + 4)?.try_into().ok()?) as f32);
    let (width, height) = (size(16)?, size(20)?);
    (width > 0.).then(|| height / width)
}

impl Shown {
    pub(crate) fn new(
        app: &'static str,
        releases: Vec<&'static Release>,
        cx: &App,
    ) -> Option<Self> {
        if releases.is_empty() {
            return None;
        }
        let releases = releases
            .into_iter()
            .map(|r| {
                let images = r
                    .highlights
                    .iter()
                    .map(|h| {
                        // Decoded here, once: drawn as it is, with no loading.
                        let png = h.image?;
                        let image = Image::from_bytes(ImageFormat::Png, png.to_vec())
                            .to_image_data(cx.svg_renderer())
                            .inspect_err(|error| eprintln!("ferrum: a What's new picture: {error}"))
                            .ok()?;
                        Some((image, png_ratio(png).unwrap_or(0.6)))
                    })
                    .collect();
                (r, images)
            })
            .collect();
        Some(Self { app, releases })
    }

    pub(crate) fn render(
        &self,
        close: impl Fn(&mut Window, &mut App) + 'static,
        cx: &App,
    ) -> impl IntoElement {
        let close = std::rc::Rc::new(close);
        let colors = cx.theme().colors();
        let title = match self.releases.as_slice() {
            [(only, _)] => format!("What's new in {} {}", self.app, only.version),
            _ => format!("What's new in {}", self.app),
        };
        let card = |cx: &App| {
            v_flex()
                .flex_none()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().colors().border_variant)
                .overflow_hidden()
        };
        let mut modal = Modal::new(title)
            .width(px(WIDTH))
            .dismiss_on_backdrop(true)
            .on_dismiss({
                let close = close.clone();
                move |_, window, cx| close(window, cx)
            })
            .footer(primary_button(
                "whats-new-done",
                "Got it",
                None,
                move |_, window, cx| close(window, cx),
                cx,
            ));
        for (release, images) in &self.releases {
            modal = modal.child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .items_baseline()
                    .child(
                        Label::new(format!("{} {}", self.app, release.version))
                            .weight(gpui::FontWeight::SEMIBOLD),
                    )
                    .child(
                        Label::new(release.date)
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    ),
            );
            for (highlight, image) in release.highlights.iter().zip(images) {
                modal = modal.child(
                    card(cx)
                        .when_some(image.clone(), |card, (image, ratio)| {
                            card.child(
                                div()
                                    .w_full()
                                    .bg(colors.editor_background)
                                    .border_b_1()
                                    .border_color(colors.border_variant)
                                    .child(img(image).w_full().h(px(PICTURE_WIDTH * ratio))),
                            )
                        })
                        .child(
                            v_flex()
                                .gap_1()
                                .p_3()
                                .bg(colors.surface_background)
                                .child(
                                    Label::new(highlight.title).weight(gpui::FontWeight::SEMIBOLD),
                                )
                                .child(
                                    Label::new(highlight.body)
                                        .size(LabelSize::Small)
                                        .color(Color::Muted),
                                ),
                        ),
                );
            }
            if !release.fixed.is_empty() {
                modal = modal.child(
                    v_flex()
                        .flex_none()
                        .gap_1()
                        .pt_1()
                        .child(
                            Label::new("Also fixed")
                                .size(LabelSize::XSmall)
                                .color(Color::Muted),
                        )
                        .children(release.fixed.iter().map(|line| {
                            Label::new(format!("•  {line}"))
                                .size(LabelSize::Small)
                                .color(Color::Muted)
                        })),
                );
            }
        }
        modal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RELEASES: &[Release] = &[
        Release {
            version: "0.3.0",
            date: "",
            highlights: &[],
            fixed: &[],
        },
        Release {
            version: "0.2.0",
            date: "",
            highlights: &[],
            fixed: &[],
        },
        Release {
            version: "0.1.0",
            date: "",
            highlights: &[],
            fixed: &[],
        },
    ];

    fn versions(list: Vec<&Release>) -> Vec<&str> {
        list.into_iter().map(|r| r.version).collect()
    }

    #[test]
    fn shows_what_came_since_the_last_version_seen() {
        assert_eq!(
            versions(to_show(RELEASES, "0.3.0-alpha.1", Some("0.1.0-alpha.1"))),
            ["0.3.0", "0.2.0"]
        );
        assert_eq!(
            versions(to_show(RELEASES, "0.2.0", Some("0.1.0"))),
            ["0.2.0"]
        );
    }

    #[test]
    fn shows_nothing_twice_or_from_the_future() {
        assert!(to_show(RELEASES, "0.3.0-alpha.1", Some("0.3.0-alpha.1")).is_empty());
        assert!(to_show(RELEASES, "0.4.0", Some("0.3.0")).is_empty());
    }

    #[test]
    fn reads_a_png_size() {
        let mut png = vec![0u8; 24];
        png[16..20].copy_from_slice(&1200u32.to_be_bytes());
        png[20..24].copy_from_slice(&600u32.to_be_bytes());
        assert_eq!(png_ratio(&png), Some(0.5));
        assert_eq!(png_ratio(&[1, 2]), None);
    }

    #[test]
    fn first_update_shows_only_its_own_notes() {
        assert_eq!(
            versions(to_show(RELEASES, "0.2.0-alpha.1", None)),
            ["0.2.0"]
        );
        assert!(to_show(RELEASES, "0.9.0", None).is_empty());
    }
}
